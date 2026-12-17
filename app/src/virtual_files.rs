//! Puts files that still live on another computer on the Windows clipboard.
//!
//! The clipboard holds a COM data object instead of real paths. When the user pastes,
//! Explorer asks it for the list of files and then reads each one through an IStream,
//! showing its own progress window. Nothing crosses the network before that.

use crate::transfer::{Fail, List, Remote, CHUNK};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{OleInitialize, OleSetClipboard, DROPEFFECT_COPY};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, PeekMessageW, PostThreadMessageW, TranslateMessage, MSG, PM_NOREMOVE, WM_APP,
};
use windows_core::{implement, Error, Ref, Result, BOOL, HRESULT};

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

/// Handle to the thread that owns the clipboard object.
pub struct Clipboard {
    tx: Sender<Arc<Remote>>,
    thread: u32,
}

impl Clipboard {
    pub fn start(log: Log) -> Option<Self> {
        let (tx, rx) = channel();
        let (ready_tx, ready) = channel();
        std::thread::spawn(move || unsafe { run(rx, ready_tx, log) });
        ready.recv().ok().map(|thread| Self { tx, thread })
    }

    /// Replace the clipboard contents with these files.
    pub fn set(&self, r: Arc<Remote>) {
        if self.tx.send(r).is_ok() {
            unsafe {
                let _ = PostThreadMessageW(self.thread, WM_APP, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// COM needs a thread that keeps handling messages for as long as the files can be pasted.
unsafe fn run(rx: Receiver<Arc<Remote>>, ready: Sender<u32>, log: Log) {
    if let Err(e) = OleInitialize(None) {
        log(&format!("File paste is not available: {e}"));
        return;
    }
    let mut m = MSG::default();
    // Creates the message queue, so a post right after `start` isn't lost.
    let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
    let _ = ready.send(GetCurrentThreadId());
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        if m.hwnd.is_invalid() && m.message == WM_APP {
            if let Some(r) = rx.try_iter().last() {
                put(r, &log);
            }
            continue;
        }
        let _ = TranslateMessage(&m);
        DispatchMessageW(&m);
    }
}

unsafe fn put(r: Arc<Remote>, log: &Log) {
    let obj: IDataObject = Files::new(r, log.clone()).into();
    // Another program may have the clipboard open for a moment.
    for _ in 0..20 {
        if OleSetClipboard(&obj).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    log("The clipboard is in use by another program; copied files can't be pasted.");
}

fn report(f: &Fail, from: &str, log: &Log) -> HRESULT {
    log(&format!("Pasting files from {from} failed: {f}"));
    match f {
        Fail::Network(_) => ERROR_NETNAME_DELETED.to_hresult(),
        Fail::Refused(_) => ERROR_READ_FAULT.to_hresult(),
    }
}

// ----- data object -----

#[implement(IDataObject, IDataObjectAsyncCapability, Agile = false)]
struct Files {
    remote: Arc<Remote>,
    log: Log,
    descriptor: u16,
    contents: u16,
    effect: u16,
    busy: Cell<bool>,
}

impl Files {
    fn new(remote: Arc<Remote>, log: Log) -> Self {
        let format = |name| unsafe { RegisterClipboardFormatW(name) as u16 };
        Self {
            remote,
            log,
            descriptor: format(CFSTR_FILEDESCRIPTORW),
            contents: format(CFSTR_FILECONTENTS),
            effect: format(CFSTR_PREFERREDDROPEFFECT),
            busy: Cell::new(false),
        }
    }

    fn formats(&self) -> [FORMATETC; 3] {
        [
            (self.descriptor, TYMED_HGLOBAL),
            (self.contents, TYMED_ISTREAM),
            (self.effect, TYMED_HGLOBAL),
        ]
        .map(|(cf, tymed)| FORMATETC {
            cfFormat: cf,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: tymed.0 as u32,
        })
    }

    fn supports(&self, f: &FORMATETC) -> bool {
        self.formats()
            .iter()
            .any(|s| s.cfFormat == f.cfFormat && s.tymed & f.tymed != 0 && f.dwAspect == s.dwAspect)
    }

    fn list(&self) -> Result<Arc<List>> {
        let (l, new) = self.remote.list().map_err(|e| report(&e, &self.remote.from, &self.log))?;
        if new {
            (self.log)(&format!(
                "Pasting {} file(s), {:.1} MB, from {}.",
                l.files(),
                l.bytes() as f64 / 1e6,
                self.remote.from
            ));
            if l.skipped > 0 {
                (self.log)(&format!(
                    "{} item(s) will be left out: folder links, unreadable items or paths that are too long.",
                    l.skipped
                ));
            }
        }
        Ok(l)
    }
}

fn filetime(t: u64) -> FILETIME {
    FILETIME { dwLowDateTime: t as u32, dwHighDateTime: (t >> 32) as u32 }
}

/// FILEGROUPDESCRIPTORW: a count, then one packed record per item.
fn describe(l: &List) -> Vec<u8> {
    let mut b = (l.entries.len() as u32).to_le_bytes().to_vec();
    for e in &l.entries {
        let mut name = [0u16; 260];
        for (d, s) in name[..259].iter_mut().zip(e.rel.encode_utf16()) {
            *d = s;
        }
        let d = FILEDESCRIPTORW {
            dwFlags: (FD_ATTRIBUTES.0 | FD_FILESIZE.0 | FD_WRITESTIME.0 | FD_PROGRESSUI.0 | FD_UNICODE.0) as u32,
            dwFileAttributes: if e.dir { FILE_ATTRIBUTE_DIRECTORY.0 } else { FILE_ATTRIBUTE_NORMAL.0 },
            ftLastWriteTime: filetime(e.mtime),
            nFileSizeHigh: (e.size >> 32) as u32,
            nFileSizeLow: e.size as u32,
            cFileName: name,
            ..Default::default()
        };
        let p = &d as *const FILEDESCRIPTORW as *const u8;
        // Plain packed record without padding, so every byte is initialised.
        b.extend_from_slice(unsafe { std::slice::from_raw_parts(p, size_of::<FILEDESCRIPTORW>()) });
    }
    b
}

fn global(data: &[u8]) -> Result<STGMEDIUM> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, data.len())?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            return Err(E_OUTOFMEMORY.into());
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        let _ = GlobalUnlock(h);
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: h },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }
}

impl IDataObject_Impl for Files_Impl {
    fn GetData(&self, f: *const FORMATETC) -> Result<STGMEDIUM> {
        let f = unsafe { f.as_ref() }.ok_or(E_POINTER)?;
        if !self.supports(f) {
            return Err(DV_E_FORMATETC.into());
        }
        if f.cfFormat == self.effect {
            return global(&DROPEFFECT_COPY.0.to_le_bytes());
        }
        if f.cfFormat == self.descriptor {
            return global(&describe(&*self.list()?));
        }
        let list = match self.remote.current() {
            Some(l) => l,
            None => self.list()?,
        };
        // Some programs ask for -1 when there is only one file.
        let index = f.lindex.max(0) as usize;
        if !list.entries.get(index).is_some_and(|e| !e.dir) {
            return Err(DV_E_LINDEX.into());
        }
        let s: IStream = RemoteStream::new(self.remote.clone(), list, index as u32, 0, self.log.clone()).into();
        Ok(STGMEDIUM {
            tymed: TYMED_ISTREAM.0 as u32,
            u: STGMEDIUM_0 { pstm: ManuallyDrop::new(Some(s)) },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(DV_E_FORMATETC.into())
    }

    fn QueryGetData(&self, f: *const FORMATETC) -> HRESULT {
        match unsafe { f.as_ref() } {
            Some(f) if self.supports(f) => S_OK,
            Some(_) => DV_E_FORMATETC,
            None => E_POINTER,
        }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if let Some(o) = unsafe { out.as_mut() } {
            o.ptd = std::ptr::null_mut();
        }
        E_NOTIMPL
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        if direction != DATADIR_GET.0 as u32 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&self.formats()) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Tells Explorer it may copy in the background, so its window stays usable.
impl IDataObjectAsyncCapability_Impl for Files_Impl {
    fn SetAsyncMode(&self, _: BOOL) -> Result<()> {
        Ok(())
    }

    fn GetAsyncMode(&self) -> Result<BOOL> {
        Ok(TRUE)
    }

    fn StartOperation(&self, _: Ref<IBindCtx>) -> Result<()> {
        self.busy.set(true);
        Ok(())
    }

    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.busy.get().into())
    }

    fn EndOperation(&self, result: HRESULT, _: Ref<IBindCtx>, _: u32) -> Result<()> {
        self.busy.set(false);
        if result.is_ok() {
            (self.log)(&format!("Finished pasting files from {}.", self.remote.from));
        }
        Ok(())
    }
}

// ----- one file -----

#[implement(IStream, Agile = false)]
struct RemoteStream {
    remote: Arc<Remote>,
    list: Arc<List>,
    index: u32,
    size: u64,
    pos: Cell<u64>,
    /// Last piece fetched and where it starts.
    piece: RefCell<(u64, Vec<u8>)>,
    log: Log,
}

impl RemoteStream {
    fn new(remote: Arc<Remote>, list: Arc<List>, index: u32, pos: u64, log: Log) -> Self {
        let size = list.entries[index as usize].size;
        Self { remote, list, index, size, pos: Cell::new(pos), piece: RefCell::new((0, Vec::new())), log }
    }

    /// Fill as much of `out` as the file has left; returns the number of bytes.
    fn fill(&self, out: &mut [u8]) -> Result<usize> {
        let mut done = 0;
        let mut piece = self.piece.borrow_mut();
        while done < out.len() && self.pos.get() < self.size {
            let pos = self.pos.get();
            if pos < piece.0 || pos >= piece.0 + piece.1.len() as u64 {
                let data = self
                    .remote
                    .read(&self.list, self.index, pos, CHUNK)
                    .and_then(|d| if d.is_empty() { Err(Fail::Refused("file ended early".into())) } else { Ok(d) })
                    .map_err(|e| report(&e, &self.remote.from, &self.log))?;
                *piece = (pos, data);
            }
            let from = &piece.1[(pos - piece.0) as usize..];
            let n = from.len().min(out.len() - done);
            out[done..done + n].copy_from_slice(&from[..n]);
            done += n;
            self.pos.set(pos + n as u64);
        }
        Ok(done)
    }
}

impl ISequentialStream_Impl for RemoteStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, read: *mut u32) -> HRESULT {
        if pv.is_null() {
            return STG_E_INVALIDPOINTER;
        }
        // The caller's buffer may be uninitialised, so it is zeroed before it becomes a slice.
        let out = unsafe {
            std::ptr::write_bytes(pv as *mut u8, 0, cb as usize);
            std::slice::from_raw_parts_mut(pv as *mut u8, cb as usize)
        };
        let (n, hr) = match self.fill(out) {
            Ok(n) if n == out.len() => (n, S_OK),
            Ok(n) => (n, S_FALSE),
            Err(e) => (0, e.code()),
        };
        if let Some(r) = unsafe { read.as_mut() } {
            *r = n as u32;
        }
        hr
    }

    fn Write(&self, _: *const c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for RemoteStream_Impl {
    fn Seek(&self, by: i64, origin: STREAM_SEEK, new: *mut u64) -> Result<()> {
        let base = match origin {
            STREAM_SEEK_SET => 0,
            STREAM_SEEK_CUR => self.pos.get(),
            STREAM_SEEK_END => self.size,
            _ => return Err(STG_E_INVALIDFUNCTION.into()),
        };
        let to = base.checked_add_signed(by).ok_or(STG_E_INVALIDFUNCTION)?;
        self.pos.set(to);
        if let Some(n) = unsafe { new.as_mut() } {
            *n = to;
        }
        Ok(())
    }

    fn CopyTo(&self, to: Ref<IStream>, cb: u64, read: *mut u64, written: *mut u64) -> Result<()> {
        let to = to.ok()?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        while total < cb {
            let want = (cb - total).min(buf.len() as u64) as usize;
            let n = self.fill(&mut buf[..want])?;
            if n == 0 {
                break;
            }
            let mut put = 0;
            while put < n {
                let mut w = 0u32;
                unsafe { to.Write(buf[put..].as_ptr() as _, (n - put) as u32, Some(&mut w)).ok()? };
                if w == 0 {
                    return Err(STG_E_MEDIUMFULL.into());
                }
                put += w as usize;
            }
            total += n as u64;
        }
        for p in [read, written] {
            if let Some(p) = unsafe { p.as_mut() } {
                *p = total;
            }
        }
        Ok(())
    }

    fn Stat(&self, s: *mut STATSTG, flag: &STATFLAG) -> Result<()> {
        let s = unsafe { s.as_mut() }.ok_or(STG_E_INVALIDPOINTER)?;
        let e = &self.list.entries[self.index as usize];
        *s = STATSTG { r#type: STGTY_STREAM.0 as u32, cbSize: self.size, mtime: filetime(e.mtime), ..Default::default() };
        if *flag != STATFLAG_NONAME {
            let name: Vec<u16> = e.rel.rsplit('\\').next().unwrap_or("").encode_utf16().chain([0]).collect();
            unsafe {
                // The caller frees the name.
                let p = CoTaskMemAlloc(name.len() * 2) as *mut u16;
                if p.is_null() {
                    return Err(E_OUTOFMEMORY.into());
                }
                std::ptr::copy_nonoverlapping(name.as_ptr(), p, name.len());
                s.pwcsName = windows_core::PWSTR(p);
            }
        }
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        let pos = self.pos.get();
        Ok(RemoteStream::new(self.remote.clone(), self.list.clone(), self.index, pos, self.log.clone()).into())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }
    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }
    fn Revert(&self) -> Result<()> {
        Ok(())
    }
    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(Error::from(STG_E_INVALIDFUNCTION))
    }
    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(Error::from(STG_E_INVALIDFUNCTION))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transfer::{tests as t, Share};
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    use windows::Win32::System::Com::Marshal::{CoMarshalInterThreadInterfaceInStream, CoUnmarshalInterface};
    use windows::Win32::System::Ole::IDropTarget;
    use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
    use windows::Win32::UI::WindowsAndMessaging::PM_REMOVE;
    use windows_core::Interface;

    fn object(roots: Vec<std::path::PathBuf>) -> IDataObject {
        let share = Arc::new(Share::default());
        let id = share.offer(roots);
        let addr = t::serve(share, Arc::new(AtomicBool::new(true)));
        Files::new(Arc::new(Remote::new("PC".into(), addr, t::KEY, id)), Arc::new(|_: &str| {})).into()
    }

    /// Reads everything the way a pasting program does, without touching the real clipboard.
    #[test]
    fn data_object_delivers_names_and_contents() {
        let d = t::TempDir::new();
        let obj = object(t::sample(&d.0));
        let ask = |name, index, tymed: TYMED| unsafe {
            obj.GetData(&FORMATETC {
                cfFormat: RegisterClipboardFormatW(name) as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: index,
                tymed: tymed.0 as u32,
            })
        };
        let m = ask(CFSTR_FILEDESCRIPTORW, -1, TYMED_HGLOBAL).unwrap();
        let items: Vec<FILEDESCRIPTORW> = unsafe {
            let p = GlobalLock(m.u.hGlobal) as *const u8;
            let n = (p as *const u32).read_unaligned() as usize;
            (0..n).map(|i| (p.add(4) as *const FILEDESCRIPTORW).add(i).read_unaligned()).collect()
        };
        assert_eq!(items.len(), 8);
        for (i, f) in items.iter().enumerate() {
            let name = f.cFileName;
            let end = name.iter().position(|&c| c == 0).unwrap();
            let path = d.0.join(String::from_utf16(&name[..end]).unwrap());
            if f.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                assert!(path.is_dir());
                assert!(ask(CFSTR_FILECONTENTS, i as i32, TYMED_ISTREAM).is_err());
                continue;
            }
            let m = ask(CFSTR_FILECONTENTS, i as i32, TYMED_ISTREAM).unwrap();
            let s = unsafe { (*m.u.pstm).clone().unwrap() };
            let mut got = Vec::new();
            loop {
                let mut buf = vec![0u8; 70_001];
                let mut n = 0;
                let hr = unsafe { s.Read(buf.as_mut_ptr() as _, buf.len() as u32, Some(&mut n)) };
                assert!(hr.is_ok());
                got.extend_from_slice(&buf[..n as usize]);
                if n == 0 {
                    break;
                }
            }
            assert!(got == std::fs::read(&path).unwrap(), "{path:?}");
        }
    }

    fn pump() {
        unsafe {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    /// All items below `dir` with contents and modification time.
    fn snapshot(dir: &Path) -> BTreeMap<String, Option<(Vec<u8>, u64)>> {
        let mut out = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                if p.is_dir() {
                    out.insert(rel, None);
                    todo.push(p);
                } else {
                    let secs = std::fs::metadata(&p).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH);
                    out.insert(rel, std::fs::read(&p).ok().map(|b| (b, secs.unwrap().as_secs())));
                }
            }
        }
        out
    }

    /// Windows' own file copy engine writes the files, called from another COM apartment
    /// like a real paste. Only the clipboard itself is left out.
    /// SM_TEST_MB adds a file of that size and prints the speed.
    #[test]
    fn explorer_copies_everything() {
        let (src, dst) = (t::TempDir::new(), t::TempDir::new());
        let roots = t::sample(&src.0);
        let mb: usize = std::env::var("SM_TEST_MB").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        if mb > 0 {
            std::fs::write(roots[0].join("huge.bin"), t::bytes(mb << 20)).unwrap();
        }
        for i in 0..50 {
            std::fs::write(roots[0].join(format!("small {i}.txt")), i.to_string()).unwrap();
        }
        let old = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
        std::fs::File::options().write(true).open(&roots[1]).unwrap().set_modified(old).unwrap();
        let want = snapshot(&src.0);

        let done = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel::<usize>();
        let (done2, log) = (done.clone(), Arc::new(std::sync::Mutex::new(Vec::<String>::new())));
        let log2 = log.clone();
        let owner = std::thread::spawn(move || unsafe {
            OleInitialize(None).unwrap();
            let share = Arc::new(Share::default());
            let id = share.offer(roots);
            let addr = t::serve(share, Arc::new(AtomicBool::new(true)));
            let log: Log = Arc::new(move |m: &str| log2.lock().unwrap().push(m.into()));
            let obj: IDataObject = Files::new(Arc::new(Remote::new("PC".into(), addr, t::KEY, id)), log).into();
            let s = CoMarshalInterThreadInterfaceInStream(&IDataObject::IID, &obj).unwrap();
            tx.send(s.into_raw() as usize).unwrap();
            while !done2.load(Ordering::SeqCst) {
                pump();
            }
        });
        let started = Instant::now();
        unsafe {
            OleInitialize(None).unwrap();
            let s = IStream::from_raw(rx.recv().unwrap() as _);
            let obj: IDataObject = CoUnmarshalInterface(&s).unwrap();
            let path = windows_core::HSTRING::from(dst.0.as_os_str());
            let folder: IShellItem = SHCreateItemFromParsingName(&path, None).unwrap();
            let target: IDropTarget = folder.BindToHandler(None, &BHID_SFUIObject).unwrap();
            let mut effect = DROPEFFECT_COPY;
            target.DragEnter(&obj, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect).unwrap();
            assert_eq!(effect, DROPEFFECT_COPY);
            target.Drop(&obj, MODIFIERKEYS_FLAGS(0), POINTL::default(), &mut effect).unwrap();
        }
        let finished = || log.lock().unwrap().iter().any(|l| l.starts_with("Finished") || l.contains("failed"));
        while !finished() && started.elapsed() < Duration::from_secs(120) {
            pump();
        }
        let took = started.elapsed().as_secs_f64();
        done.store(true, Ordering::SeqCst);
        owner.join().unwrap();
        println!("{:?}\n{mb} MB in {took:.1} s", log.lock().unwrap());
        let got = snapshot(&dst.0);
        assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>());
        for (k, v) in &want {
            assert!(got[k] == *v, "{k} differs");
        }
    }
}
