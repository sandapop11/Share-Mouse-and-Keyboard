//! Copying files between computers, on the bulk port (15100).
//!
//! The computer where files were copied only announces them. When the user pastes on
//! another computer, that computer connects back, asks for the list of files and reads
//! their contents piece by piece. This is ShareMouse's own protocol, not the original's.
//!
//! Every connection gets fresh ChaCha20-Poly1305 keys made from the shared security key
//! and a random number from each side, so neither end can read or write anything without
//! the security key. The reader can only ask for files the other user copied: it names
//! them by position in the list, never by path.

use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::ChaCha20Poly1305;
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha2::Sha256;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HELLO: &[u8; 8] = b"SMFILE1\0";
/// Most file data sent in one reply.
pub const CHUNK: usize = 1 << 20;
const MAX_REQUEST: usize = 256;
const MAX_LIST: usize = 256 << 20;
/// Longest path inside a paste that Windows accepts (UTF-16 units, without the final zero).
const MAX_REL: usize = 259;
/// How many copies stay available, so a paste that is still running survives a new copy.
const KEEP: usize = 16;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Listing a very large folder can take a while.
const LIST_TIMEOUT: Duration = Duration::from_secs(180);
/// The serving side drops a connection nobody has used for this long.
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
/// A file list is asked for again once it hasn't been used for this long.
const LIST_FRESH: Duration = Duration::from_secs(3);

const OP_LIST: u8 = 1;
const OP_READ: u8 = 2;

#[derive(Debug)]
pub enum Fail {
    /// The connection could not be made or broke.
    Network(io::Error),
    /// The other computer answered, but could not deliver.
    Refused(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Network(e) => write!(f, "connection problem: {e}"),
            Fail::Refused(m) => f.write_str(m),
        }
    }
}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Fail::Network(e)
    }
}

// ----- encrypted channel -----

struct Channel {
    stream: TcpStream,
    tx: ChaCha20Poly1305,
    rx: ChaCha20Poly1305,
    sent: u64,
    received: u64,
}

fn direction_key(key: &[u8; 32], label: &[u8], client: &[u8; 32], server: &[u8; 32]) -> ChaCha20Poly1305 {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac key");
    m.update(b"ShareMouse files v1 ");
    m.update(label);
    m.update(client);
    m.update(server);
    ChaCha20Poly1305::new(&m.finalize().into_bytes())
}

fn nonce(n: u64) -> [u8; 12] {
    let mut b = [0u8; 12];
    b[..8].copy_from_slice(&n.to_le_bytes());
    b
}

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

impl Channel {
    fn prepare(stream: &TcpStream) -> io::Result<[u8; 32]> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let mut r = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut r);
        Ok(r)
    }

    fn connect(addr: SocketAddr, key: &[u8; 32]) -> io::Result<Self> {
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
        let client = Self::prepare(&stream)?;
        stream.write_all(&[&HELLO[..], &client[..]].concat())?;
        let mut server = [0u8; 32];
        stream.read_exact(&mut server)?;
        Ok(Self {
            tx: direction_key(key, b"ask", &client, &server),
            rx: direction_key(key, b"answer", &client, &server),
            stream,
            sent: 0,
            received: 0,
        })
    }

    fn accept(mut stream: TcpStream, key: &[u8; 32]) -> io::Result<Self> {
        let server = Self::prepare(&stream)?;
        let mut hello = [0u8; 40];
        stream.read_exact(&mut hello)?;
        if hello[..8] != HELLO[..] {
            return Err(bad("not a ShareMouse file connection"));
        }
        let client: [u8; 32] = hello[8..].try_into().unwrap();
        stream.write_all(&server)?;
        Ok(Self {
            tx: direction_key(key, b"answer", &client, &server),
            rx: direction_key(key, b"ask", &client, &server),
            stream,
            sent: 0,
            received: 0,
        })
    }

    fn send(&mut self, body: &[u8]) -> io::Result<()> {
        let sealed = self.tx.encrypt(&nonce(self.sent).into(), body).map_err(|_| bad("encryption failed"))?;
        self.sent += 1;
        let mut out = Vec::with_capacity(4 + sealed.len());
        out.extend_from_slice(&(sealed.len() as u32).to_le_bytes());
        out.extend_from_slice(&sealed);
        self.stream.write_all(&out)
    }

    fn recv(&mut self, max: usize) -> io::Result<Vec<u8>> {
        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if len > max + 16 {
            return Err(bad("message too long"));
        }
        // Grows as data arrives; the length is not trusted until the message is verified.
        let mut sealed = Vec::with_capacity(len.min(CHUNK + 64));
        (&mut self.stream).take(len as u64).read_to_end(&mut sealed)?;
        if sealed.len() != len {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let body = self
            .rx
            .decrypt(&nonce(self.received).into(), sealed.as_slice())
            .map_err(|_| bad("wrong security key or damaged data"))?;
        self.received += 1;
        Ok(body)
    }
}

/// Reads numbers and text out of a message.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        if n > self.0.len() {
            return Err(bad("message too short"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
}

// ----- file list -----

/// One file or folder in a paste. Folders come before what is inside them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Path below the paste folder, with `\` between parts.
    pub rel: String,
    pub dir: bool,
    pub size: u64,
    /// Windows FILETIME: 100 ns steps since 1601.
    pub mtime: u64,
}

#[derive(Debug)]
pub struct List {
    id: u64,
    pub entries: Vec<Entry>,
    /// Items left out: links to folders, unreadable items, paths too long to paste.
    pub skipped: u32,
}

impl List {
    pub fn files(&self) -> usize {
        self.entries.iter().filter(|e| !e.dir).count()
    }
    pub fn bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.size).sum()
    }
}

impl Entry {
    #[cfg_attr(all(windows, not(test)), allow(dead_code))]
    pub fn modified(&self) -> SystemTime {
        let t = Duration::from_nanos(self.mtime.saturating_sub(TO_1970).saturating_mul(100));
        UNIX_EPOCH + t
    }
}

struct Source {
    path: PathBuf,
    entry: Entry,
}

/// 1970 as a FILETIME.
const TO_1970: u64 = 11_644_473_600 * 10_000_000;

fn filetime(t: SystemTime) -> u64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => TO_1970 + (d.as_nanos() / 100) as u64,
        Err(e) => TO_1970.saturating_sub((e.duration().as_nanos() / 100) as u64),
    }
}

/// A path is only pasted if it stays below the paste folder and Windows can hold it.
fn safe_rel(rel: &str) -> bool {
    rel.encode_utf16().count() <= MAX_REL
        && rel.split('\\').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.chars().any(|c| c < ' ' || "/:*?\"<>|".contains(c))
        })
}

/// A Mac often gives "ü" as "u" plus a separate accent. To Windows that is a different
/// name, so names are sent in the usual form.
#[cfg(target_os = "macos")]
pub fn composed(name: &str) -> String {
    objc2_foundation::NSString::from_str(name).precomposedStringWithCanonicalMapping().to_string()
}

#[cfg(not(target_os = "macos"))]
pub fn composed(name: &str) -> String {
    name.to_string()
}

fn scan(roots: &[PathBuf]) -> (Vec<Source>, u32) {
    let (mut out, mut skipped) = (Vec::new(), 0);
    for r in roots {
        let name = match r.file_name() {
            Some(n) => composed(&n.to_string_lossy()).replace('\\', "_"),
            // A whole drive: name the folder after its letter.
            None => r.to_string_lossy().chars().filter(|c| c.is_alphanumeric()).collect(),
        };
        scan_one(r, name, &mut out, &mut skipped);
    }
    (out, skipped)
}

fn scan_one(path: &Path, rel: String, out: &mut Vec<Source>, skipped: &mut u32) {
    let meta = match (fs::symlink_metadata(path), fs::metadata(path)) {
        // Links to folders can loop, so they are not followed.
        (Ok(link), Ok(m)) if !(link.file_type().is_symlink() && m.is_dir()) && safe_rel(&rel) => m,
        _ => {
            *skipped += 1;
            return;
        }
    };
    let dir = meta.is_dir();
    out.push(Source {
        path: path.to_path_buf(),
        entry: Entry {
            rel: rel.clone(),
            dir,
            size: if dir { 0 } else { meta.len() },
            mtime: meta.modified().map(filetime).unwrap_or(0),
        },
    });
    if dir {
        let Ok(children) = fs::read_dir(path) else {
            *skipped += 1;
            return;
        };
        for c in children {
            match c {
                // Allowed in Mac and Linux names, but it separates folders here.
                Ok(c) if c.file_name().to_string_lossy().contains('\\') => *skipped += 1,
                Ok(c) => {
                    let name = composed(&c.file_name().to_string_lossy());
                    scan_one(&c.path(), format!("{rel}\\{name}"), out, skipped)
                }
                Err(_) => *skipped += 1,
            }
        }
    }
}

// ----- computer the files were copied on -----

/// Files copied on this computer that others may fetch.
#[derive(Default)]
pub struct Share {
    offers: Mutex<VecDeque<(u32, Vec<PathBuf>)>>,
    lists: Mutex<VecDeque<(u64, Arc<Vec<Source>>)>>,
}

fn keep<T>(q: &Mutex<VecDeque<T>>, item: T) {
    let mut q = q.lock().unwrap();
    q.push_back(item);
    while q.len() > KEEP {
        q.pop_front();
    }
}

impl Share {
    /// Make copied files available; returns the number others ask for them by.
    pub fn offer(&self, roots: Vec<PathBuf>) -> u32 {
        let id = rand::random();
        keep(&self.offers, (id, roots));
        id
    }

    /// Answer one connection until it closes. `allowed` is asked before every answer.
    pub fn serve(&self, stream: TcpStream, key: &[u8; 32], allowed: impl Fn() -> bool) -> io::Result<()> {
        let mut ch = Channel::accept(stream, key)?;
        ch.stream.set_read_timeout(Some(IDLE_TIMEOUT))?;
        let mut open: Option<(u64, u32, File)> = None;
        loop {
            let req = ch.recv(MAX_REQUEST)?;
            let answer = if allowed() {
                self.answer(&req, &mut open)
            } else {
                Err("file transfer is turned off on the other computer".into())
            };
            let body = answer.unwrap_or_else(|m| [&[1u8][..], m.as_bytes()].concat());
            ch.send(&body)?;
        }
    }

    fn answer(&self, req: &[u8], open: &mut Option<(u64, u32, File)>) -> Result<Vec<u8>, String> {
        let mut f = Fields(req);
        let malformed = |_| "request not understood".to_string();
        match f.u8().map_err(malformed)? {
            OP_LIST => self.list(f.u32().map_err(malformed)?),
            OP_READ => {
                let list = f.u64().map_err(malformed)?;
                let index = f.u32().map_err(malformed)?;
                let offset = f.u64().map_err(malformed)?;
                let len = f.u32().map_err(malformed)?;
                self.read(list, index, offset, len, open)
            }
            _ => Err("request not understood".into()),
        }
    }

    fn list(&self, offer: u32) -> Result<Vec<u8>, String> {
        let roots = self.offers.lock().unwrap().iter().find(|o| o.0 == offer).map(|o| o.1.clone());
        let roots = roots.ok_or("these files are no longer offered; copy them again")?;
        let (sources, skipped) = scan(&roots);
        if sources.is_empty() {
            return Err("the copied files can't be read any more".into());
        }
        let id: u64 = rand::random();
        let mut b = vec![0u8];
        b.extend_from_slice(&id.to_le_bytes());
        b.extend_from_slice(&skipped.to_le_bytes());
        b.extend_from_slice(&(sources.len() as u32).to_le_bytes());
        for s in &sources {
            let e = &s.entry;
            b.push(e.dir as u8);
            b.extend_from_slice(&e.size.to_le_bytes());
            b.extend_from_slice(&e.mtime.to_le_bytes());
            b.extend_from_slice(&(e.rel.len() as u32).to_le_bytes());
            b.extend_from_slice(e.rel.as_bytes());
        }
        if b.len() > MAX_LIST {
            return Err("too many files in one copy".into());
        }
        keep(&self.lists, (id, Arc::new(sources)));
        Ok(b)
    }

    fn read(
        &self,
        list: u64,
        index: u32,
        offset: u64,
        len: u32,
        open: &mut Option<(u64, u32, File)>,
    ) -> Result<Vec<u8>, String> {
        let sources = self.lists.lock().unwrap().iter().find(|l| l.0 == list).map(|l| l.1.clone());
        let sources = sources.ok_or("this copy has expired; copy the files again")?;
        let s = sources.get(index as usize).filter(|s| !s.entry.dir).ok_or("no such file")?;
        let name = &s.entry.rel;
        let fail = |e: io::Error| format!("can't read {name}: {e}");
        if !matches!(open, Some((l, i, _)) if *l == list && *i == index) {
            *open = Some((list, index, File::open(&s.path).map_err(fail)?));
        }
        let file = &mut open.as_mut().unwrap().2;
        let meta = file.metadata().map_err(fail)?;
        if meta.len() != s.entry.size || meta.modified().map(filetime).unwrap_or(0) != s.entry.mtime {
            return Err(format!("{name} was changed while it was being copied"));
        }
        let len = (len as u64).min(CHUNK as u64).min(s.entry.size.saturating_sub(offset)) as usize;
        let mut b = vec![0u8; 1 + len];
        file.seek(SeekFrom::Start(offset)).map_err(fail)?;
        file.read_exact(&mut b[1..]).map_err(fail)?;
        Ok(b)
    }
}

// ----- computer the files are pasted on -----

/// Files another computer has announced.
pub struct Remote {
    pub from: String,
    addr: SocketAddr,
    key: [u8; 32],
    offer: u32,
    channel: Mutex<Option<Channel>>,
    list: Mutex<Option<(Arc<List>, Instant)>>,
}

impl Remote {
    pub fn new(from: String, addr: SocketAddr, key: [u8; 32], offer: u32) -> Self {
        Self { from, addr, key, offer, channel: Mutex::new(None), list: Mutex::new(None) }
    }

    fn ask(&self, req: &[u8], max: usize, timeout: Duration) -> Result<Vec<u8>, Fail> {
        let mut slot = self.channel.lock().unwrap();
        loop {
            let reused = slot.is_some();
            let mut ch = match slot.take() {
                Some(c) => c,
                None => Channel::connect(self.addr, &self.key)?,
            };
            let answer = ch
                .stream
                .set_read_timeout(Some(timeout))
                .and_then(|_| ch.send(req))
                .and_then(|_| ch.recv(max));
            match answer {
                Ok(mut body) => {
                    *slot = Some(ch);
                    if body.is_empty() {
                        return Err(Fail::Network(bad("empty answer")));
                    }
                    return match body.remove(0) {
                        0 => Ok(body),
                        _ => Err(Fail::Refused(String::from_utf8_lossy(&body).into_owned())),
                    };
                }
                // The other side may have dropped an idle connection: try once more.
                Err(_) if reused => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn touch(&self) {
        if let Some(l) = self.list.lock().unwrap().as_mut() {
            l.1 = Instant::now();
        }
    }

    /// The list last fetched, which file positions refer to.
    pub fn current(&self) -> Option<Arc<List>> {
        self.touch();
        self.list.lock().unwrap().as_ref().map(|l| l.0.clone())
    }

    /// What is being pasted. Asked for again when a new paste starts, so changes made
    /// since the last one are seen. The flag says whether the list is new.
    pub fn list(&self) -> Result<(Arc<List>, bool), Fail> {
        if let Some((l, used)) = self.list.lock().unwrap().as_mut() {
            if used.elapsed() < LIST_FRESH {
                *used = Instant::now();
                return Ok((l.clone(), false));
            }
        }
        let mut req = vec![OP_LIST];
        req.extend_from_slice(&self.offer.to_le_bytes());
        let body = self.ask(&req, MAX_LIST, LIST_TIMEOUT)?;
        let l = Arc::new(parse_list(&body)?);
        *self.list.lock().unwrap() = Some((l.clone(), Instant::now()));
        Ok((l, true))
    }

    pub fn read(&self, list: &List, index: u32, offset: u64, len: usize) -> Result<Vec<u8>, Fail> {
        self.touch();
        let mut req = vec![OP_READ];
        req.extend_from_slice(&list.id.to_le_bytes());
        req.extend_from_slice(&index.to_le_bytes());
        req.extend_from_slice(&offset.to_le_bytes());
        req.extend_from_slice(&(len.min(CHUNK) as u32).to_le_bytes());
        let body = self.ask(&req, CHUNK + 1, IO_TIMEOUT);
        self.touch();
        body
    }
}

fn parse_list(body: &[u8]) -> io::Result<List> {
    let mut f = Fields(body);
    let id = f.u64()?;
    let skipped = f.u32()?;
    let count = f.u32()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let dir = f.u8()? != 0;
        let (size, mtime) = (f.u64()?, f.u64()?);
        let len = f.u32()? as usize;
        let rel = std::str::from_utf8(f.take(len)?).map_err(|_| bad("bad file name"))?.to_string();
        if !safe_rel(&rel) {
            return Err(bad("the other computer sent an unsafe file name"));
        }
        entries.push(Entry { rel, dir, size, mtime });
    }
    Ok(List { id, entries, skipped })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub const KEY: [u8; 32] = [9; 32];

    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new() -> Self {
            let p = std::env::temp_dir().join(format!("sharemouse-test-{:016x}", rand::random::<u64>()));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn serve(share: Arc<Share>, allowed: Arc<AtomicBool>) -> SocketAddr {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let (share, allowed) = (share.clone(), allowed.clone());
                std::thread::spawn(move || share.serve(s, &KEY, || allowed.load(Ordering::SeqCst)));
            }
        });
        addr
    }

    pub fn bytes(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i.wrapping_mul(31) >> 3) as u8 ^ (i >> 11) as u8).collect()
    }

    /// A folder with a big file, an empty file, a nested file and an empty folder.
    pub fn sample(dir: &Path) -> Vec<PathBuf> {
        let top = dir.join("Project ü");
        fs::create_dir_all(top.join("sub\\deeper".replace('\\', std::path::MAIN_SEPARATOR_STR))).unwrap();
        fs::create_dir_all(top.join("nothing here")).unwrap();
        fs::write(top.join("big.bin"), bytes(CHUNK * 2 + 12_345)).unwrap();
        fs::write(top.join("empty.txt"), b"").unwrap();
        fs::write(top.join("sub").join("deeper").join("note.txt"), b"hello").unwrap();
        let single = dir.join("single.txt");
        fs::write(&single, b"one file").unwrap();
        vec![top, single]
    }

    fn fetch(r: &Remote, l: &List, i: usize) -> Result<Vec<u8>, Fail> {
        let mut out = Vec::new();
        while (out.len() as u64) < l.entries[i].size {
            out.extend(r.read(l, i as u32, out.len() as u64, CHUNK)?);
        }
        Ok(out)
    }

    fn setup() -> (TempDir, Vec<PathBuf>, Arc<Share>, Arc<AtomicBool>, SocketAddr) {
        let d = TempDir::new();
        let roots = sample(&d.0);
        let share = Arc::new(Share::default());
        let on = Arc::new(AtomicBool::new(true));
        let addr = serve(share.clone(), on.clone());
        (d, roots, share, on, addr)
    }

    #[test]
    fn files_and_folders_arrive_unchanged() {
        let (d, roots, share, _on, addr) = setup();
        let r = Remote::new("PC".into(), addr, KEY, share.offer(roots));
        let (l, _) = r.list().unwrap();
        assert_eq!((l.entries.len(), l.files(), l.skipped), (8, 4, 0));
        for (i, e) in l.entries.iter().enumerate() {
            let local = d.0.join(e.rel.replace('\\', std::path::MAIN_SEPARATOR_STR));
            assert_eq!(local.is_dir(), e.dir, "{}", e.rel);
            if !e.dir {
                assert!(fetch(&r, &l, i).unwrap() == fs::read(local).unwrap(), "{}", e.rel);
            }
            // A folder is listed before its contents.
            if let Some((parent, _)) = e.rel.rsplit_once('\\') {
                assert!(l.entries[..i].iter().any(|p| p.dir && p.rel == parent));
            }
        }
    }

    #[test]
    fn wrong_key_gets_nothing() {
        let (_d, roots, share, _on, addr) = setup();
        let r = Remote::new("PC".into(), addr, [1; 32], share.offer(roots));
        assert!(matches!(r.list(), Err(Fail::Network(_))));
    }

    #[test]
    fn only_offered_files_and_only_when_allowed() {
        let (_d, roots, share, on, addr) = setup();
        let id = share.offer(roots);
        assert!(matches!(Remote::new("PC".into(), addr, KEY, id ^ 1).list(), Err(Fail::Refused(_))));
        let r = Remote::new("PC".into(), addr, KEY, id);
        let (l, _) = r.list().unwrap();
        assert!(matches!(r.read(&l, 0, 0, 10), Err(Fail::Refused(_))), "folder has no contents");
        assert!(matches!(r.read(&l, 99, 0, 10), Err(Fail::Refused(_))));
        on.store(false, Ordering::SeqCst);
        let file = l.entries.iter().position(|e| e.size > 0).unwrap() as u32;
        assert!(matches!(r.read(&l, file, 0, 10), Err(Fail::Refused(_))));
    }

    #[test]
    fn changed_file_is_an_error_not_a_mix() {
        let (_d, roots, share, _on, addr) = setup();
        let file = roots[1].clone();
        let r = Remote::new("PC".into(), addr, KEY, share.offer(vec![file.clone()]));
        let (l, _) = r.list().unwrap();
        fs::write(&file, b"longer than it was").unwrap();
        assert!(matches!(r.read(&l, 0, 0, 10), Err(Fail::Refused(_))));
    }

    #[test]
    fn dropped_connection_is_reopened() {
        let (_d, roots, share, _on, addr) = setup();
        let r = Remote::new("PC".into(), addr, KEY, share.offer(vec![roots[1].clone()]));
        let (l, _) = r.list().unwrap();
        r.channel.lock().unwrap().as_ref().unwrap().stream.shutdown(std::net::Shutdown::Both).unwrap();
        assert_eq!(r.read(&l, 0, 0, 100).unwrap(), b"one file");
    }

    #[test]
    fn unsafe_names_are_refused() {
        for bad in ["..\\x", "a\\..\\x", "C:\\x", "\\x", "a\\\\b", "", "a/b", "x:y"] {
            assert!(!safe_rel(bad), "{bad}");
        }
        assert!(safe_rel("a b\\ü..txt"));
        assert!(!safe_rel(&"x".repeat(260)));
    }
}
