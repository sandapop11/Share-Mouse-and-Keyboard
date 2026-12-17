//! Connections between computers: listener, outgoing connects, handshake, encrypted
//! packet stream, heartbeats, layout sync and clipboard. Rules: MECHANICS.md.

use crate::crypto::{self, CbcStream};
use crate::input;
use crate::protocol::{self, ty, Packet, BIG, ID_ALL, SMALL};
use crate::settings::{self, Settings};
use crate::switching::{self, Dir};
use crate::transfer;
#[cfg(windows)]
use crate::virtual_files;
use rand::RngCore;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const HANDSHAKE_REPEAT: usize = 10;
pub const UNTRUSTED_LIMIT: u32 = 10;
pub const CONNECT_RETRY: Duration = Duration::from_secs(1);
pub const CONNECT_GIVE_UP: Duration = Duration::from_millis(30_000);
/// Pause before trying a computer again after a failed round (estimated).
pub const RECONNECT_PAUSE: Duration = Duration::from_secs(10);
pub const SEND_TIMEOUT: Duration = Duration::from_millis(500);
pub const HEARTBEAT_AWAKE: Duration = Duration::from_secs(60);
pub const HEARTBEAT_IDLE: Duration = Duration::from_secs(300);
/// Clipboard poll interval (estimated; the original reacts to clipboard-change messages).
pub const CLIP_POLL: Duration = Duration::from_millis(500);

#[derive(Clone, Debug)]
pub struct MachineState {
    pub name: String,
    pub id: u32,
    pub connected: bool,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Local,
    Remote(u32),
}

struct Keys {
    aes: [u8; 32],
    magic: u32,
}

struct Writer {
    stream: TcpStream,
    enc: CbcStream,
    sent_random: bool,
}

struct Conn {
    serial: u64,
    writer: Mutex<Writer>,
    reader: Mutex<Option<TcpStream>>,
    trusted: AtomicBool,
    /// The other side is ShareMouse, not the original app.
    sharemouse: AtomicBool,
    alive: AtomicBool,
    machine_id: AtomicU32,
    name: Mutex<String>,
    /// Name we dialled, for outgoing connections.
    dialled: Option<String>,
    peer: SocketAddr,
}

impl Conn {
    fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Ok(w) = self.writer.lock() {
            let _ = w.stream.shutdown(Shutdown::Both);
        }
    }
}

impl ClipState {
    /// The clipboard now holds files, so any text or picture copied next is new, even if
    /// it is the same as the one before the files.
    fn files_replace_the_rest(&mut self) {
        self.last_text = Some(String::new());
        self.last_image_hash = Some(0);
    }
}

#[derive(Default)]
struct ClipState {
    last_text: Option<String>,
    last_image_hash: Option<u64>,
    /// Clipboard state in which copied files were last looked for.
    files_mark: Option<u64>,
    /// Last file offer received; it arrives once per connection.
    last_offer: Option<(u32, u32)>,
    incoming: HashMap<u32, (u8, Vec<u8>)>,
}

pub struct Engine {
    settings: RwLock<Settings>,
    keys: RwLock<Option<Arc<Keys>>>,
    pub my_id: u32,
    pub my_name: String,
    conns: Mutex<Vec<Arc<Conn>>>,
    serial: AtomicU64,
    desktop: AtomicU32,
    controller: AtomicU32,
    package_id: AtomicU32,
    recent_ids: Mutex<VecDeque<u32>>,
    log: Mutex<VecDeque<String>>,
    out_tx: Mutex<Sender<(Packet, Option<u64>)>>,
    running: AtomicBool,
    exit: AtomicBool,
    show_settings: AtomicBool,
    pending_settings: Mutex<Option<Settings>>,
    clip: Mutex<ClipState>,
    share: transfer::Share,
    #[cfg(windows)]
    file_clip: std::sync::OnceLock<Option<virtual_files::Clipboard>>,
    dialing: Mutex<HashMap<String, Instant>>,
    last_jump: Mutex<Instant>,
    ctx: egui::Context,
    live: bool,
}

impl Engine {
    /// `live` = false starts nothing (used by the screenshot check).
    pub fn start(s: Settings, live: bool, ctx: egui::Context) -> Arc<Self> {
        let (tx, rx) = channel();
        let my_id = s.machine_id;
        let e = Arc::new(Engine {
            settings: RwLock::new(s),
            keys: RwLock::new(None),
            my_id,
            my_name: settings::local_machine_name(),
            conns: Mutex::new(Vec::new()),
            serial: AtomicU64::new(1),
            desktop: AtomicU32::new(my_id),
            controller: AtomicU32::new(0),
            package_id: AtomicU32::new(rand::random::<u16>() as u32),
            recent_ids: Mutex::new(VecDeque::new()),
            log: Mutex::new(VecDeque::new()),
            out_tx: Mutex::new(tx),
            running: AtomicBool::new(live),
            exit: AtomicBool::new(false),
            show_settings: AtomicBool::new(false),
            pending_settings: Mutex::new(None),
            clip: Mutex::new(ClipState::default()),
            share: transfer::Share::default(),
            #[cfg(windows)]
            file_clip: std::sync::OnceLock::new(),
            dialing: Mutex::new(HashMap::new()),
            last_jump: Mutex::new(Instant::now() - Duration::from_secs(1)),
            ctx,
            live,
        });
        e.log(&format!("This computer: {} (id {})", e.my_name, e.my_id));
        if !live {
            return e;
        }
        e.derive_keys();
        {
            let e2 = e.clone();
            thread::spawn(move || e2.sender_loop(rx));
        }
        {
            let e2 = e.clone();
            let port = e.settings().tcp_port.wrapping_add(1);
            thread::spawn(move || e2.listener_loop(port, |e, s| e.run_conn(s, None)));
        }
        {
            let e2 = e.clone();
            let port = e.settings().tcp_port;
            thread::spawn(move || e2.listener_loop(port, |e, s| e.serve_files(s)));
        }
        {
            let e2 = e.clone();
            thread::spawn(move || e2.manager_loop());
        }
        {
            let e2 = e.clone();
            thread::spawn(move || e2.clipboard_loop());
        }
        input::start(e.clone());
        e
    }

    // ----- state the window reads -----

    pub fn log(&self, msg: &str) {
        let t = chrono_like_now();
        if let Ok(mut l) = self.log.lock() {
            l.push_back(format!("{t} {msg}"));
            while l.len() > 300 {
                l.pop_front();
            }
        }
        self.ctx.request_repaint();
    }

    pub fn log_lines(&self) -> Vec<String> {
        self.log.lock().map(|l| l.iter().cloned().collect()).unwrap_or_default()
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn should_exit(&self) -> bool {
        self.exit.load(Ordering::SeqCst)
    }

    pub fn request_exit(&self) {
        self.exit.store(true, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    pub fn request_show_settings(&self) {
        self.show_settings.store(true, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    pub fn take_show_settings(&self) -> bool {
        self.show_settings.swap(false, Ordering::SeqCst)
    }

    pub fn take_settings_update(&self) -> Option<Settings> {
        self.pending_settings.lock().ok()?.take()
    }

    pub fn settings(&self) -> std::sync::RwLockReadGuard<'_, Settings> {
        self.settings.read().unwrap()
    }

    pub fn desktop(&self) -> u32 {
        self.desktop.load(Ordering::SeqCst)
    }

    pub fn set_desktop(&self, id: u32) {
        self.desktop.store(id, Ordering::SeqCst);
        self.ctx.request_repaint();
    }

    pub fn active_name(&self) -> String {
        let d = self.desktop();
        if d == self.my_id {
            self.my_name.clone()
        } else if d == ID_ALL {
            "ALL COMPUTERS".into()
        } else {
            self.name_of(d).unwrap_or_else(|| format!("#{d}"))
        }
    }

    fn trusted(&self) -> Vec<Arc<Conn>> {
        self.conns
            .lock()
            .map(|c| {
                c.iter()
                    .filter(|c| c.alive.load(Ordering::SeqCst) && c.trusted.load(Ordering::SeqCst))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn name_of(&self, id: u32) -> Option<String> {
        self.trusted()
            .into_iter()
            .find(|c| c.machine_id.load(Ordering::SeqCst) == id)
            .map(|c| c.name.lock().unwrap().clone())
    }

    pub fn id_of(&self, name: &str) -> Option<u32> {
        if name.eq_ignore_ascii_case(&self.my_name) {
            return Some(self.my_id);
        }
        self.trusted()
            .into_iter()
            .find(|c| c.name.lock().unwrap().eq_ignore_ascii_case(name))
            .map(|c| c.machine_id.load(Ordering::SeqCst))
    }

    pub fn states(&self) -> Vec<MachineState> {
        let matrix = self.settings().machine_matrix.clone();
        let desk = self.desktop();
        matrix
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| {
                let id = self.id_of(n);
                MachineState {
                    name: n.clone(),
                    id: id.unwrap_or(0),
                    connected: id.is_some(),
                    active: id.map(|i| i == desk || desk == ID_ALL).unwrap_or(false),
                }
            })
            .collect()
    }

    // ----- settings -----

    pub fn apply(&self, s: Settings) {
        let key_changed = s.key() != self.settings().key();
        *self.settings.write().unwrap() = s;
        if !self.live {
            return;
        }
        if key_changed {
            self.derive_keys();
            self.reconnect();
        }
        self.send_matrix();
    }

    fn derive_keys(&self) {
        let key = settings::strip_key(&self.settings().key());
        *self.keys.write().unwrap() = Some(Arc::new(Keys {
            aes: crypto::derive_key(&key),
            magic: crypto::magic(&key),
        }));
    }

    fn keys(&self) -> Option<Arc<Keys>> {
        self.keys.read().unwrap().clone()
    }

    pub fn toggle_easy_mouse(&self) {
        let mut s = self.settings.write().unwrap();
        s.easy_mouse = if s.easy_mouse == 0 { 1 } else { 0 };
        s.save();
        let label = if s.easy_mouse == 0 { "Disable" } else { "Enable" };
        *self.pending_settings.lock().unwrap() = Some(s.clone());
        drop(s);
        self.log(&format!("Easy Mouse has been toggled to [{label}] by a hotkey."));
    }

    pub fn reconnect(&self) {
        self.log("Reconnecting...");
        if let Ok(c) = self.conns.lock() {
            for c in c.iter() {
                c.close();
            }
        }
        self.dialing.lock().unwrap().clear();
    }

    pub fn shutdown(&self) {
        if !self.live {
            return;
        }
        let mut bye = Packet::new(ty::BYEBYE);
        bye.set_des(ID_ALL);
        self.send_now(bye);
        input::stop();
        self.running.store(false, Ordering::SeqCst);
        if let Ok(c) = self.conns.lock() {
            for c in c.iter() {
                c.close();
            }
        }
    }

    // ----- switching -----

    pub fn can_jump(&self) -> bool {
        let mut j = self.last_jump.lock().unwrap();
        if j.elapsed().as_millis() < switching::SWITCH_MIN_MS {
            return false;
        }
        *j = Instant::now();
        true
    }

    fn valid_slot(&self, name: &str) -> bool {
        !name.is_empty() && self.id_of(name).is_some()
    }

    pub fn slot_of(&self, id: u32) -> Option<usize> {
        let name = if id == self.my_id { self.my_name.clone() } else { self.name_of(id)? };
        self.settings().machine_matrix.iter().position(|n| n.eq_ignore_ascii_case(&name))
    }

    pub fn slot_target(&self, slot: usize) -> Option<Target> {
        let name = self.settings().machine_matrix.get(slot)?.clone();
        let id = self.id_of(&name)?;
        Some(if id == self.my_id { Target::Local } else { Target::Remote(id) })
    }

    /// Neighbour of machine `from` in direction `dir`, per the layout rules.
    pub fn neighbour_of(&self, from: u32, dir: Dir) -> Option<Target> {
        let cur = self.slot_of(from)?;
        let (layout, circle, matrix) = {
            let s = self.settings();
            (s.layout(), s.matrix_circle, s.machine_matrix.clone())
        };
        let n = switching::neighbour(cur, dir, layout, circle, |i| self.valid_slot(&matrix[i]))?;
        self.slot_target(n)
    }

    pub fn switch_to_name(&self, name: &str) {
        if let Some(slot) = self.settings().machine_matrix.iter().position(|n| n == name) {
            self.switch_to_slot(slot);
        }
    }

    pub fn switch_to_slot(&self, slot: usize) {
        match self.slot_target(slot) {
            Some(Target::Local) => input::go_local(None),
            Some(Target::Remote(id)) => input::go_remote(id, None),
            None => {}
        }
    }

    /// Called when control moves to a remote machine.
    pub fn announce_switch(&self, id: u32) {
        let mut p = Packet::new(ty::MACHINE_SWITCHED);
        p.set_des(id);
        self.queue(p);
        self.log(&format!("Control switched to {}", self.name_of(id).unwrap_or_default()));
    }

    // ----- sending -----

    pub fn queue(&self, p: Packet) {
        let _ = self.out_tx.lock().unwrap().send((p, None));
    }

    fn queue_to_conn(&self, p: Packet, serial: u64) {
        let _ = self.out_tx.lock().unwrap().send((p, Some(serial)));
    }

    fn sender_loop(self: Arc<Self>, rx: Receiver<(Packet, Option<u64>)>) {
        while let Ok((p, conn)) = rx.recv() {
            match conn {
                Some(serial) => {
                    let c = self.conns.lock().unwrap().iter().find(|c| c.serial == serial).cloned();
                    if let Some(c) = c {
                        self.write_packet(&c, p);
                    }
                }
                None => self.send_now(p),
            }
            if !self.running.load(Ordering::SeqCst) {
                break;
            }
        }
    }

    /// Stamp, seal and route one packet: to every machine for ID_ALL, else to `des`.
    fn send_now(&self, mut p: Packet) {
        if p.src() == 0 {
            p.set_src(self.my_id);
        }
        let t = p.ty();
        if t != ty::HANDSHAKE && t != ty::HANDSHAKE_ACK {
            p.set_id(self.package_id.fetch_add(1, Ordering::SeqCst).wrapping_add(1));
        }
        let des = p.des();
        let mut seen = Vec::new();
        for c in self.trusted() {
            let mid = c.machine_id.load(Ordering::SeqCst);
            if seen.contains(&mid) {
                continue;
            }
            if des == ID_ALL || des == mid {
                seen.push(mid);
                self.write_packet(&c, p);
            }
        }
    }

    fn write_packet(&self, c: &Conn, mut p: Packet) {
        let Some(keys) = self.keys() else { return };
        if p.src() == 0 {
            p.set_src(self.my_id);
        }
        p.seal(keys.magic);
        let n = p.size();
        let mut w = c.writer.lock().unwrap();
        let mut buf = Vec::with_capacity(16 + n);
        if !w.sent_random {
            let mut r = [0u8; 16];
            rand::thread_rng().fill_bytes(&mut r);
            buf.extend_from_slice(&r);
            w.sent_random = true;
        }
        buf.extend_from_slice(&p.0[..n]);
        w.enc.encrypt(&mut buf);
        if w.stream.write_all(&buf).is_err() {
            drop(w);
            c.close();
        }
    }

    // ----- connections -----

    fn listener_loop(self: Arc<Self>, port: u16, handle: fn(Arc<Self>, TcpStream)) {
        let listener = loop {
            match TcpListener::bind(("0.0.0.0", port)) {
                Ok(l) => break l,
                Err(e) => {
                    self.log(&format!(
                        "Can't listen on port {port} ({e}). Is another copy running? Retrying."
                    ));
                    thread::sleep(Duration::from_secs(10));
                    if !self.running.load(Ordering::SeqCst) {
                        return;
                    }
                }
            }
        };
        self.log(&format!("Listening on port {port}"));
        for s in listener.incoming() {
            if !self.running.load(Ordering::SeqCst) {
                break;
            }
            if let Ok(s) = s {
                let e = self.clone();
                thread::spawn(move || handle(e, s));
            }
        }
    }

    fn manager_loop(self: Arc<Self>) {
        let mut last_beat = Instant::now();
        let mut first = true;
        while self.running.load(Ordering::SeqCst) {
            // prune dead connections
            if let Ok(mut c) = self.conns.lock() {
                c.retain(|c| c.alive.load(Ordering::SeqCst));
            }
            let (matrix, name2ip, block) = {
                let s = self.settings();
                (s.machine_matrix.clone(), s.name_to_ip(), s.block_screen_saver)
            };
            for name in matrix.iter().filter(|n| !n.is_empty()) {
                if name.eq_ignore_ascii_case(&self.my_name) {
                    continue;
                }
                let have = self.conns.lock().unwrap().iter().any(|c| {
                    c.alive.load(Ordering::SeqCst)
                        && (c.dialled.as_deref() == Some(name.as_str())
                            || c.name.lock().unwrap().eq_ignore_ascii_case(name))
                });
                if have {
                    continue;
                }
                {
                    let mut d = self.dialing.lock().unwrap();
                    if let Some(t) = d.get(name) {
                        if t.elapsed() < CONNECT_GIVE_UP + RECONNECT_PAUSE {
                            continue;
                        }
                    }
                    d.insert(name.clone(), Instant::now());
                }
                let ip = name2ip.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, ip)| ip.clone());
                let e = self.clone();
                let name = name.clone();
                thread::spawn(move || e.dial(name, ip));
            }
            let every = if block { HEARTBEAT_AWAKE } else { HEARTBEAT_IDLE };
            if first || last_beat.elapsed() >= every {
                first = false;
                last_beat = Instant::now();
                // Common::SendAwakeBeat: awake (21) only when blocking the screen saver and
                // the person really used mouse/keyboard since the last beat; else heartbeat (20).
                let used = input::take_real_input_count() > 0;
                let t = if block && used { ty::AWAKE } else { ty::HEARTBEAT };
                let mut p = Packet::new(t);
                p.set_des(ID_ALL);
                p.set_name(&self.my_name);
                self.queue(p);
            }
            thread::sleep(CONNECT_RETRY);
        }
    }

    fn dial(self: Arc<Self>, name: String, ip: Option<String>) {
        let port = self.settings().tcp_port.wrapping_add(1);
        let host = ip.unwrap_or_else(|| name.clone());
        let started = Instant::now();
        while started.elapsed() < CONNECT_GIVE_UP && self.running.load(Ordering::SeqCst) {
            let addrs: Vec<SocketAddr> = (host.as_str(), port)
                .to_socket_addrs()
                .map(|a| a.filter(|a| a.is_ipv4()).collect())
                .unwrap_or_default();
            for a in &addrs {
                if let Ok(s) = TcpStream::connect_timeout(a, CONNECT_RETRY) {
                    self.log(&format!("Connected to {name} ({a})"));
                    self.clone().run_conn(s, Some(name.clone()));
                    self.dialing.lock().unwrap().remove(&name);
                    return;
                }
            }
            thread::sleep(CONNECT_RETRY);
        }
        self.log(&format!("Could not reach {name}; will try again."));
    }

    /// Owns one socket: handshake, then read packets until it closes.
    fn run_conn(self: Arc<Self>, s: TcpStream, dialled: Option<String>) {
        let Some(keys) = self.keys() else { return };
        let _ = s.set_nodelay(true);
        let _ = s.set_write_timeout(Some(SEND_TIMEOUT));
        let peer = s.peer_addr().unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        let Ok(rs) = s.try_clone() else { return };
        let conn = Arc::new(Conn {
            serial: self.serial.fetch_add(1, Ordering::SeqCst),
            writer: Mutex::new(Writer { stream: s, enc: CbcStream::new(&keys.aes), sent_random: false }),
            reader: Mutex::new(None),
            trusted: AtomicBool::new(false),
            sharemouse: AtomicBool::new(false),
            alive: AtomicBool::new(true),
            machine_id: AtomicU32::new(0),
            name: Mutex::new(dialled.clone().unwrap_or_default()),
            dialled,
            peer,
        });
        self.conns.lock().unwrap().push(conn.clone());

        // Handshake: one random 64-byte packet, type 126 + our name, sent 10 times.
        let mut hs = Packet::default();
        rand::thread_rng().fill_bytes(&mut hs.0);
        hs.0[0] = ty::HANDSHAKE;
        hs.set_name(&self.my_name);
        let expected: [i32; 4] = std::array::from_fn(|i| !hs.word(i));
        for _ in 0..HANDSHAKE_REPEAT {
            self.write_packet(&conn, hs);
        }

        let mut dec = CbcStream::new(&keys.aes);
        let mut rs = rs;
        let _ = rs.set_read_timeout(Some(Duration::from_secs(1)));
        *conn.reader.lock().unwrap() = rs.try_clone().ok();
        let mut first = [0u8; 16];
        if read_full(&mut rs, &mut first, &conn).is_err() {
            conn.close();
            return;
        }
        dec.decrypt(&mut first);
        let mut strikes = 0u32;
        loop {
            let mut p = Packet::default();
            if read_full(&mut rs, &mut p.0[..SMALL], &conn).is_err() {
                break;
            }
            dec.decrypt(&mut p.0[..SMALL]);
            p.verify(keys.magic);
            if protocol::is_big(p.ty()) && p.ty() != ty::INVALID {
                if read_full(&mut rs, &mut p.0[SMALL..BIG], &conn).is_err() {
                    break;
                }
                dec.decrypt(&mut p.0[SMALL..BIG]);
            }
            if !conn.trusted.load(Ordering::SeqCst) {
                match p.ty() {
                    ty::HANDSHAKE => {
                        if p.name().eq_ignore_ascii_case(&self.my_name) {
                            self.log("Connected to myself; closing.");
                            break;
                        }
                        self.send_ack(&conn, &p);
                    }
                    ty::HANDSHAKE_ACK => {
                        let ok = (0..4).all(|i| p.word(i) == expected[i]);
                        if !ok {
                            self.log(&format!("Invalid ACK from {}", conn.peer));
                            break;
                        }
                        let name = p.name();
                        conn.machine_id.store(p.src(), Ordering::SeqCst);
                        *conn.name.lock().unwrap() = name.clone();
                        conn.trusted.store(true, Ordering::SeqCst);
                        self.log(&format!("Trusted {name} (id {})", p.src()));
                        let mut hb = Packet::new(ty::HEARTBEAT);
                        hb.set_des(ID_ALL);
                        hb.set_name(&self.my_name);
                        self.queue(hb);
                        self.send_matrix();
                        self.ctx.request_repaint();
                    }
                    t => {
                        strikes += 1;
                        if t == ty::INVALID && strikes == 1 {
                            self.log(&format!(
                                "{} sent data we can't read: check that both use the same security key.",
                                conn.peer
                            ));
                        }
                        if strikes >= UNTRUSTED_LIMIT {
                            break;
                        }
                    }
                }
                continue;
            }
            match p.ty() {
                ty::HANDSHAKE => self.send_ack(&conn, &p),
                ty::HANDSHAKE_ACK | ty::INVALID => {}
                ty::ERROR => break,
                ty::BYEBYE => break,
                _ => self.process(&conn, p),
            }
        }
        conn.close();
        let name = conn.name.lock().unwrap().clone();
        if conn.trusted.load(Ordering::SeqCst) {
            self.log(&format!("Disconnected from {name}"));
            let id = conn.machine_id.load(Ordering::SeqCst);
            if self.desktop() == id && self.name_of(id).is_none() {
                input::go_local(None);
            }
        }
        self.ctx.request_repaint();
    }

    fn send_ack(&self, conn: &Conn, p: &Packet) {
        let mut a = Packet::new(ty::HANDSHAKE_ACK);
        a.set_name(&self.my_name);
        for i in 0..4 {
            a.set_word(i, !p.word(i));
        }
        self.write_packet(conn, a);
    }

    fn is_duplicate(&self, p: &Packet) -> bool {
        if (124..=127).contains(&p.ty()) {
            return false;
        }
        let mut r = self.recent_ids.lock().unwrap();
        if r.contains(&p.id()) {
            return true;
        }
        r.push_back(p.id());
        while r.len() > protocol::DEDUP_WINDOW {
            r.pop_front();
        }
        false
    }

    fn process(self: &Arc<Self>, conn: &Arc<Conn>, p: Packet) {
        if self.is_duplicate(&p) {
            return;
        }
        let des = p.des();
        let t = p.ty();
        if t & 0x80 != 0 && !(124..=127).contains(&t) {
            if is_sharemouse_matrix(&p) {
                conn.sharemouse.store(true, Ordering::SeqCst);
            }
            self.receive_matrix(&p);
            return;
        }
        let for_me = des == self.my_id || des == ID_ALL;
        match t {
            ty::HELLO => {
                let mut hb = Packet::new(ty::HEARTBEAT);
                hb.set_des(p.src());
                hb.set_name(&self.my_name);
                self.queue_to_conn(hb, conn.serial);
            }
            ty::HEARTBEAT | ty::HEARTBEAT_EX | ty::HEARTBEAT_EX_L2 | ty::HEARTBEAT_EX_L3 => {}
            ty::AWAKE => input::keep_awake(),
            ty::MOUSE if for_me => self.on_mouse(&p),
            ty::KEYBD if for_me => self.on_key(&p),
            ty::MACHINE_SWITCHED if for_me => {
                self.controller.store(p.src(), Ordering::SeqCst);
                self.log(&format!("Now controlled by {}", conn.name.lock().unwrap()));
            }
            ty::FILE_OFFER if for_me => self.on_file_offer(conn, &p),
            ty::NEXT_MACHINE if for_me => self.on_next_machine(&p),
            ty::CLIPBOARD_TEXT | ty::CLIPBOARD_IMAGE => {
                let mut c = self.clip.lock().unwrap();
                let e = c.incoming.entry(p.src()).or_insert((t, Vec::new()));
                if e.0 != t {
                    *e = (t, Vec::new());
                }
                if e.1.len() < protocol::CLIP_INBAND_MAX + protocol::CLIP_CHUNK {
                    e.1.extend_from_slice(&p.0[16..64]);
                }
            }
            ty::CLIPBOARD_DATA_END => {
                let data = self.clip.lock().unwrap().incoming.remove(&p.src());
                if let Some((kind, bytes)) = data {
                    self.on_clipboard(kind, bytes);
                }
            }
            ty::CLIPBOARD => self.log("The other computer copied data too big for this version (over 1 MB)."),
            _ => {}
        }
    }

    fn receive_matrix(&self, p: &Packet) {
        let slot = p.src() as usize;
        if !(1..=4).contains(&slot) {
            return;
        }
        let mut s = self.settings.write().unwrap();
        if !merge_matrix(&mut s, p) {
            return;
        }
        if slot == 4 {
            s.save();
            *self.pending_settings.lock().unwrap() = Some(s.clone());
            drop(s);
            self.log("Computer layout updated by another computer.");
        }
    }

    pub fn send_matrix(&self) {
        let s = self.settings().clone();
        for p in matrix_packets(&s) {
            self.queue(p);
        }
    }

    fn on_mouse(&self, p: &Packet) {
        let (x, y, delta, flags) = (p.word(0), p.word(1), p.word(2), p.word(3));
        if switching::is_relative(x, y) {
            input::inject_mouse_relative(switching::decode_relative(x), switching::decode_relative(y), delta, flags);
            if flags == protocol::wm::MOVE {
                self.relative_edge_check(p.src());
            }
        } else {
            input::inject_mouse_absolute(x, y, delta, flags);
        }
    }

    /// Relative mode: this (controlled) machine watches its own edges and tells the
    /// controller where to go next with nextMachine (121).
    fn relative_edge_check(&self, controller: u32) {
        let Some((x, y)) = input::cursor_pos() else { return };
        let b = input::desktop_bounds();
        let Some(dir) = switching::edge_hit(x, y, &b, self.settings().layout()) else { return };
        if !self.can_jump() {
            return;
        }
        let Some(target) = self.neighbour_of(self.my_id, dir) else { return };
        let tid = match target {
            Target::Local => return,
            Target::Remote(id) => id,
        };
        let (lx, ly) = switching::landing_point(x, y, dir, &b);
        let mut n = Packet::new(ty::NEXT_MACHINE);
        n.set_des(controller);
        n.set_word(0, switching::to_universal(lx, b.left, b.right));
        n.set_word(1, switching::to_universal(ly, b.top, b.bottom));
        n.set_word(2, tid as i32);
        self.queue(n);
    }

    fn on_next_machine(&self, p: &Packet) {
        if p.src() != self.desktop() {
            return;
        }
        let target = p.word(2) as u32;
        let (ux, uy) = (p.word(0), p.word(1));
        if target == self.my_id {
            let b = input::desktop_bounds();
            input::go_local(Some((
                switching::from_universal(ux, b.left, b.right),
                switching::from_universal(uy, b.top, b.bottom),
            )));
        } else if self.name_of(target).is_some() {
            input::go_remote(target, Some((ux, uy)));
        }
    }

    fn on_key(&self, p: &Packet) {
        let (vk, flags) = (p.word(2), p.word(3));
        input::inject_key(vk, flags, p.des() == ID_ALL);
    }

    // ----- clipboard -----

    fn on_clipboard(&self, kind: u8, bytes: Vec<u8>) {
        if !self.settings().share_clipboard {
            return;
        }
        let Ok(mut cb) = arboard::Clipboard::new() else { return };
        if kind == ty::CLIPBOARD_TEXT {
            if let Some(text) = protocol::decode_clip_text(&bytes) {
                self.clip.lock().unwrap().last_text = Some(text.clone());
                let _ = cb.set_text(text);
                if self.settings().show_clip_net_status {
                    self.log("Clipboard text received.");
                }
            }
        } else if let Ok(img) = image::load_from_memory(&bytes) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            let raw = rgba.into_raw();
            self.clip.lock().unwrap().last_image_hash = Some(hash(&raw));
            let _ = cb.set_image(arboard::ImageData {
                width: w as usize,
                height: h as usize,
                bytes: raw.into(),
            });
            self.log("Clipboard picture received.");
        }
    }

    // ----- copied files -----

    fn files_allowed(&self) -> bool {
        let s = self.settings();
        s.share_clipboard && s.transfer_file
    }

    /// Announce files copied since the last look. True when the clipboard holds files.
    fn check_copied_files(&self, cb: &mut arboard::Clipboard) -> bool {
        let before = clipboard_sequence();
        let files = match cb.get().file_list() {
            Ok(f) => f,
            // Try again next time instead of missing the copy.
            Err(arboard::Error::ClipboardOccupied) => return false,
            Err(_) => Vec::new(),
        };
        let mark = before.unwrap_or_else(|| hash(format!("{files:?}").as_bytes()));
        {
            let mut st = self.clip.lock().unwrap();
            let last = st.files_mark.replace(mark);
            if files.is_empty() {
                return false;
            }
            // First look: remember what's there, don't send it.
            if last.is_none() || last == Some(mark) {
                return true;
            }
            st.files_replace_the_rest();
        }
        if self.files_allowed() {
            self.offer_files(files);
        }
        true
    }

    fn offer_files(&self, files: Vec<std::path::PathBuf>) {
        let mut ids: Vec<u32> = self
            .trusted()
            .iter()
            .filter(|c| c.sharemouse.load(Ordering::SeqCst))
            .map(|c| c.machine_id.load(Ordering::SeqCst))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            self.log("Files copied, but no other computer runs ShareMouse; not offered.");
            return;
        }
        let count = files.len();
        let offer = self.share.offer(files);
        for id in ids {
            let mut p = Packet::new(ty::FILE_OFFER);
            p.set_des(id);
            p.set_word(0, offer as i32);
            p.set_word(1, count as i32);
            self.queue(p);
        }
        self.log(&format!("{count} copied item(s) can be pasted on the other computers."));
    }

    fn serve_files(self: Arc<Self>, s: TcpStream) {
        let Some(keys) = self.keys() else { return };
        let peer = s.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
        if let Err(e) = self.share.serve(s, &keys.aes, || self.is_running() && self.files_allowed()) {
            if e.kind() == std::io::ErrorKind::InvalidData {
                self.log(&format!("Refused a file connection from {peer}: {e}"));
            }
        }
    }

    fn on_file_offer(self: &Arc<Self>, conn: &Conn, p: &Packet) {
        let offer = p.word(0) as u32;
        if !self.files_allowed() {
            return;
        }
        {
            let mut st = self.clip.lock().unwrap();
            if st.last_offer.replace((p.src(), offer)) == Some((p.src(), offer)) {
                return;
            }
            st.files_replace_the_rest();
        }
        let Some(keys) = self.keys() else { return };
        let name = conn.name.lock().unwrap().clone();
        let addr = SocketAddr::new(conn.peer.ip(), self.settings().tcp_port);
        let remote = transfer::Remote::new(name.clone(), addr, keys.aes, offer);
        #[cfg(windows)]
        {
            let e = Arc::downgrade(self);
            let clip = self.file_clip.get_or_init(|| {
                virtual_files::Clipboard::start(Arc::new(move |m: &str| {
                    if let Some(e) = e.upgrade() {
                        e.log(m);
                    }
                }))
            });
            if let Some(c) = clip {
                c.set(Arc::new(remote));
                self.log(&format!("{} item(s) copied on {name}: paste to bring them here.", p.word(1)));
            }
        }
        #[cfg(not(windows))]
        {
            let _ = remote;
            self.log(&format!("Files were copied on {name}, but pasting them only works on Windows."));
        }
    }

    fn clipboard_loop(self: Arc<Self>) {
        let mut cb = None;
        while self.running.load(Ordering::SeqCst) {
            thread::sleep(CLIP_POLL);
            if !self.settings().share_clipboard || self.trusted().is_empty() {
                continue;
            }
            if cb.is_none() {
                cb = arboard::Clipboard::new().ok();
            }
            let Some(c) = cb.as_mut() else { continue };
            if self.check_copied_files(c) {
                continue;
            }
            if let Ok(text) = c.get_text() {
                let changed = {
                    let mut st = self.clip.lock().unwrap();
                    match &st.last_text {
                        None => {
                            // First look: remember what's there, don't send it.
                            st.last_text = Some(text.clone());
                            false
                        }
                        Some(t) if *t == text => false,
                        _ => {
                            st.last_text = Some(text.clone());
                            true
                        }
                    }
                };
                if changed && !text.is_empty() {
                    let body = protocol::encode_clip_text(&text);
                    self.send_clip(ty::CLIPBOARD_TEXT, &body);
                }
                continue;
            }
            if let Ok(img) = c.get_image() {
                let h = hash(&img.bytes);
                let changed = {
                    let mut st = self.clip.lock().unwrap();
                    let first = st.last_image_hash.is_none();
                    let ch = st.last_image_hash != Some(h);
                    st.last_image_hash = Some(h);
                    ch && !first
                };
                if changed {
                    if let Some(buf) = image::RgbaImage::from_raw(img.width as u32, img.height as u32, img.bytes.to_vec()) {
                        let mut png = Vec::new();
                        if image::DynamicImage::ImageRgba8(buf)
                            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                            .is_ok()
                        {
                            self.send_clip(ty::CLIPBOARD_IMAGE, &png);
                        }
                    }
                }
            }
        }
    }

    fn send_clip(&self, kind: u8, body: &[u8]) {
        if body.len() > protocol::CLIP_INBAND_MAX {
            self.log("Copied data is over 1 MB; not sent (large transfers aren't built yet).");
            return;
        }
        for chunk in body.chunks(protocol::CLIP_CHUNK) {
            let mut p = Packet::new(kind);
            p.set_des(ID_ALL);
            p.0[16..16 + chunk.len()].copy_from_slice(chunk);
            self.queue(p);
        }
        let mut end = Packet::new(ty::CLIPBOARD_DATA_END);
        end.set_des(ID_ALL);
        self.queue(end);
        if self.settings().show_clip_net_status {
            self.log("Clipboard sent to other computers.");
        }
    }
}

fn read_full(s: &mut TcpStream, buf: &mut [u8], conn: &Conn) -> std::io::Result<()> {
    let mut got = 0;
    while got < buf.len() {
        if !conn.alive.load(Ordering::SeqCst) {
            return Err(std::io::ErrorKind::ConnectionAborted.into());
        }
        match s.read(&mut buf[got..]) {
            Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => got += n,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Windows counts every clipboard change, so copying the same files again is noticed.
fn clipboard_sequence() -> Option<u64> {
    #[cfg(windows)]
    return Some(unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() } as u64);
    #[cfg(not(windows))]
    None
}

fn hash(b: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

fn chrono_like_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

/// Word 0 of a layout packet from this app; the low bit is set for a vertical layout and
/// word 1 holds the edit stamp. The original app leaves these words unused.
const MATRIX_EXT: i32 = 0x534D_4C00;

/// One packet per slot: type 128 | flags, src = slot 1..4, des = ALL, name = slot name.
fn matrix_packets(s: &Settings) -> Vec<Packet> {
    let mut t = ty::MATRIX;
    if s.matrix_circle {
        t |= ty::MATRIX_SWAP_FLAG;
    }
    if !s.matrix_one_row {
        t |= ty::MATRIX_TWO_ROW_FLAG;
    }
    s.machine_matrix
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut p = Packet::new(t);
            p.set_src(i as u32 + 1);
            p.set_des(ID_ALL);
            p.set_word(0, MATRIX_EXT | s.matrix_vertical as i32);
            p.set_word(1, s.matrix_stamp as i32);
            p.set_name(n);
            p
        })
        .collect()
}

fn is_sharemouse_matrix(p: &Packet) -> bool {
    p.word(0) & !1 == MATRIX_EXT
}

/// Take over one slot of another computer's layout. False when ours is newer.
/// The original app can't express "vertical", so its one-row layouts keep our direction.
fn merge_matrix(s: &mut Settings, p: &Packet) -> bool {
    let ext = p.word(0);
    if is_sharemouse_matrix(p) {
        let stamp = p.word(1) as u32;
        if stamp < s.matrix_stamp {
            return false;
        }
        s.matrix_stamp = stamp;
        s.matrix_vertical = ext & 1 != 0;
    } else {
        s.touch_matrix();
    }
    s.machine_matrix[p.src() as usize - 1] = p.name().to_uppercase();
    s.matrix_circle = p.ty() & ty::MATRIX_SWAP_FLAG != 0;
    s.matrix_one_row = p.ty() & ty::MATRIX_TWO_ROW_FLAG == 0;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::switching::Layout;

    fn layout(names: [&str; 4], l: Layout, stamp: u32) -> Settings {
        let mut s = Settings { machine_matrix: names.map(String::from), matrix_stamp: stamp, ..Default::default() };
        s.set_layout(l);
        s
    }

    fn receive(to: &mut Settings, from: &Settings) {
        for p in matrix_packets(from) {
            merge_matrix(to, &p);
        }
    }

    #[test]
    fn every_layout_reaches_the_other_computer() {
        for l in [Layout::Horizontal, Layout::Vertical, Layout::TwoRows] {
            for before in [Layout::Horizontal, Layout::Vertical, Layout::TwoRows] {
                let a = layout(["A", "B", "", ""], l, 20);
                let mut b = layout(["B", "A", "", ""], before, 10);
                receive(&mut b, &a);
                assert!(b.same_matrix(&a), "{before:?} to {l:?}");
            }
        }
    }

    /// On linking, both sides send at once: both must end up with the newer layout.
    #[test]
    fn newest_layout_wins_when_both_send() {
        let a = layout(["A", "B", "", ""], Layout::Vertical, 20);
        let b = layout(["B", "A", "", ""], Layout::Horizontal, 10);
        let (mut a2, mut b2) = (a.clone(), b.clone());
        receive(&mut a2, &b);
        receive(&mut b2, &a);
        assert!(a2.same_matrix(&a) && b2.same_matrix(&a));
    }

    #[test]
    fn original_app_one_row_keeps_vertical() {
        let from = layout(["B", "A", "", ""], Layout::Horizontal, 0);
        let mut s = layout(["A", "B", "", ""], Layout::Vertical, 20);
        for mut p in matrix_packets(&from) {
            p.set_word(0, 0);
            p.set_word(1, 0);
            assert!(merge_matrix(&mut s, &p));
        }
        assert_eq!(s.layout(), Layout::Vertical);
        assert_eq!(s.machine_matrix, from.machine_matrix);
        assert!(s.matrix_stamp > 20);
    }
}
