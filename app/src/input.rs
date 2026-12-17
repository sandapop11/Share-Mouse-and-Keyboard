//! Local mouse/keyboard capture (low-level hooks), edge switching and hotkeys on the
//! controlling computer; replaying received input on the controlled one (SendInput).
//! Windows only; other systems get stubs so the window still runs.

use crate::net::Engine;
use crate::switching::Rect;
use std::sync::Arc;

#[cfg(windows)]
pub use win::*;

#[cfg(not(windows))]
mod stub {
    use super::*;
    pub fn start(_e: Arc<Engine>) {}
    pub fn stop() {}
    pub fn go_local(_pos: Option<(i32, i32)>) {}
    pub fn go_remote(_id: u32, _universal: Option<(i32, i32)>) {}
    pub fn inject_mouse_absolute(_x: i32, _y: i32, _d: i32, _f: i32) {}
    pub fn inject_mouse_relative(_x: i32, _y: i32, _d: i32, _f: i32) {}
    pub fn inject_key(_vk: i32, _flags: i32, _broadcast: bool) {}
    pub fn cursor_pos() -> Option<(i32, i32)> {
        None
    }
    pub fn desktop_bounds() -> Rect {
        Rect { left: 0, top: 0, right: 1920, bottom: 1080 }
    }
    pub fn keep_awake() {}
    pub fn take_real_input_count() -> u32 {
        0
    }
}
#[cfg(not(windows))]
pub use stub::*;

#[cfg(windows)]
mod win {
    use super::*;
    use crate::net::Target;
    use crate::protocol::{wm, Packet, ID_ALL, KEY_UP_FLAG};
    use crate::switching::{self, Dir, EasyMouse};
    use std::collections::{HashSet, VecDeque};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    use windows_sys::Win32::System::Shutdown::LockWorkStation;
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();
    static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
    static STATE: Mutex<Option<HookState>> = Mutex::new(None);

    struct HookState {
        /// Virtual cursor while controlling a remote (primary-screen pixels).
        virt: (i32, i32),
        /// Where the real cursor is held while controlling a remote.
        park: (i32, i32),
        ctrl_l: bool,
        ctrl_r: bool,
        alt: bool,
        shift: bool,
        win: bool,
        ctrl_taps: VecDeque<Instant>,
        last_other_key: Instant,
        last_lock_press: Option<Instant>,
        /// Keys currently held down on the remote, released when control leaves it.
        remote_down: HashSet<i32>,
    }

    impl HookState {
        fn new() -> Self {
            let old = Instant::now() - std::time::Duration::from_secs(10);
            Self {
                virt: (0, 0),
                park: (0, 0),
                ctrl_l: false,
                ctrl_r: false,
                alt: false,
                shift: false,
                win: false,
                ctrl_taps: VecDeque::new(),
                last_other_key: old,
                last_lock_press: None,
                remote_down: HashSet::new(),
            }
        }
        fn ctrl(&self) -> bool {
            self.ctrl_l || self.ctrl_r
        }
    }

    fn engine() -> Option<&'static Arc<Engine>> {
        ENGINE.get()
    }

    fn with_state<R>(f: impl FnOnce(&mut HookState) -> R) -> R {
        let mut g = STATE.lock().unwrap();
        f(g.get_or_insert_with(HookState::new))
    }

    pub fn start(e: Arc<Engine>) {
        if ENGINE.set(e).is_err() {
            return;
        }
        std::thread::spawn(|| unsafe {
            HOOK_THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let hmod = GetModuleHandleW(std::ptr::null());
            let mh = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0);
            let kh = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), hmod, 0);
            if let Some(e) = engine() {
                if mh.is_null() || kh.is_null() {
                    e.log("Could not install the input hook; switching won't work.");
                } else {
                    e.log("Input hook installed.");
                }
            }
            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            UnhookWindowsHookEx(mh);
            UnhookWindowsHookEx(kh);
        });
    }

    pub fn stop() {
        let t = HOOK_THREAD.load(Ordering::SeqCst);
        if t != 0 {
            unsafe {
                PostThreadMessageW(t, WM_QUIT, 0, 0);
            }
        }
    }

    // ----- screens -----

    pub fn desktop_bounds() -> Rect {
        unsafe {
            let l = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let t = GetSystemMetrics(SM_YVIRTUALSCREEN);
            Rect {
                left: l,
                top: t,
                right: l + GetSystemMetrics(SM_CXVIRTUALSCREEN),
                bottom: t + GetSystemMetrics(SM_CYVIRTUALSCREEN),
            }
        }
    }

    pub fn primary_bounds() -> Rect {
        unsafe {
            Rect { left: 0, top: 0, right: GetSystemMetrics(SM_CXSCREEN), bottom: GetSystemMetrics(SM_CYSCREEN) }
        }
    }

    unsafe extern "system" fn monitor_cb(_m: HMONITOR, _dc: HDC, r: *mut RECT, data: LPARAM) -> i32 {
        let v = &mut *(data as *mut Vec<Rect>);
        let r = &*r;
        v.push(Rect { left: r.left, top: r.top, right: r.right, bottom: r.bottom });
        1
    }

    pub fn monitors() -> Vec<Rect> {
        let mut v: Vec<Rect> = Vec::new();
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(monitor_cb),
                &mut v as *mut Vec<Rect> as LPARAM,
            );
        }
        v
    }

    pub fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        unsafe { (GetCursorPos(&mut p) != 0).then_some((p.x, p.y)) }
    }

    fn set_cursor(x: i32, y: i32) {
        unsafe {
            SetCursorPos(x, y);
        }
    }

    /// Physical (not injected) input events since the last call.
    static REAL_INPUT: AtomicU32 = AtomicU32::new(0);

    pub fn take_real_input_count() -> u32 {
        REAL_INPUT.swap(0, Ordering::SeqCst)
    }

    pub fn keep_awake() {
        unsafe {
            SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
    }

    // ----- switching -----

    fn universal(p: (i32, i32), b: &Rect) -> (i32, i32) {
        (switching::to_universal(p.0, b.left, b.right), switching::to_universal(p.1, b.top, b.bottom))
    }

    /// Hand control to remote machine `id`. `universal` = landing point in 0..65535.
    pub fn go_remote(id: u32, universal_pt: Option<(i32, i32)>) {
        let Some(e) = engine() else { return };
        let prev = e.desktop();
        let pb = primary_bounds();
        let virt = match universal_pt {
            Some((ux, uy)) => (
                switching::from_universal(ux, pb.left, pb.right),
                switching::from_universal(uy, pb.top, pb.bottom),
            ),
            None => pb.center(),
        };
        if prev != e.my_id && prev != ID_ALL && prev != id {
            release_remote_keys(prev);
        }
        let park = pb.center();
        with_state(|s| {
            s.virt = virt;
            s.park = park;
        });
        e.set_desktop(id);
        set_cursor(park.0, park.1);
        e.announce_switch(id);
        let (ux, uy) = universal(virt, &pb);
        let mut p = Packet::mouse(ux, uy, 0, wm::MOVE);
        p.set_des(id);
        e.queue(p);
    }

    /// Take control back to this computer; `pos` = where the cursor appears.
    pub fn go_local(pos: Option<(i32, i32)>) {
        let Some(e) = engine() else { return };
        let prev = e.desktop();
        if prev != e.my_id && prev != ID_ALL {
            release_remote_keys(prev);
        }
        e.set_desktop(e.my_id);
        if let Some((x, y)) = pos {
            set_cursor(x, y);
        }
        e.log("Control is back on this computer.");
    }

    fn release_remote_keys(id: u32) {
        let Some(e) = engine() else { return };
        let keys: Vec<i32> = with_state(|s| s.remote_down.drain().collect());
        for vk in keys {
            let mut p = Packet::key(vk, KEY_UP_FLAG);
            p.set_des(id);
            e.queue(p);
        }
    }

    fn toggle_all() {
        let Some(e) = engine() else { return };
        if e.desktop() == ID_ALL {
            e.set_desktop(e.my_id);
            e.log("Switched back from ALL mode.");
        } else {
            let prev = e.desktop();
            if prev != e.my_id {
                release_remote_keys(prev);
                let pb = primary_bounds();
                let v = with_state(|s| s.virt);
                set_cursor(v.0.clamp(pb.left, pb.right - 1), v.1.clamp(pb.top, pb.bottom - 1));
            }
            e.set_desktop(ID_ALL);
            e.log("ALL mode: input goes to every computer.");
        }
    }

    fn easy_mouse_allows(e: &Engine) -> bool {
        let mode = EasyMouse::from_i32(e.settings().easy_mouse);
        with_state(|s| mode.allows(s.ctrl(), s.shift))
    }

    /// Edge test + neighbour lookup. Returns the target and landing point in `to_bounds`
    /// coordinates computed from `from_bounds`.
    fn try_jump(e: &Engine, from_id: u32, pt: (i32, i32), b: &Rect) -> Option<(Target, Dir)> {
        let dir = switching::edge_hit(pt.0, pt.1, b, e.settings().layout())?;
        if !easy_mouse_allows(e) {
            return None;
        }
        if e.settings().block_mouse_at_corners && switching::near_corner(pt.0, pt.1, &monitors()) {
            return None;
        }
        let target = e.neighbour_of(from_id, dir)?;
        if !e.can_jump() {
            return None;
        }
        Some((target, dir))
    }

    /// Returns true to swallow the event.
    fn on_mouse(msg: u32, pt: (i32, i32), data: u32) -> bool {
        let Some(e) = engine() else { return false };
        let desk = e.desktop();
        let wheel = ((data >> 16) as u16 as i16) as i32;
        let code = msg as i32;
        if desk == e.my_id {
            if code == wm::MOVE {
                let db = desktop_bounds();
                if let Some((Target::Remote(id), dir)) = try_jump(e, e.my_id, pt, &db) {
                    // Common::MoveRight etc.: leaving this computer, the landing point is
                    // taken on the whole desktop and converted against it.
                    let land = switching::landing_point(pt.0, pt.1, dir, &db);
                    go_remote(id, Some(universal(land, &db)));
                    return true;
                }
            }
            return false;
        }
        let pb = primary_bounds();
        if desk == ID_ALL {
            let (ux, uy) = universal(pt, &pb);
            let mut p = Packet::mouse(ux, uy, wheel, code);
            p.set_des(ID_ALL);
            e.queue(p);
            return false;
        }
        // Controlling a remote machine.
        let relative = e.settings().move_mouse_relatively;
        let park = with_state(|s| s.park);
        if code == wm::MOVE {
            let (dx, dy) = (pt.0 - park.0, pt.1 - park.1);
            if dx == 0 && dy == 0 {
                return true;
            }
            if relative {
                let mut p = Packet::mouse(switching::encode_relative(dx), switching::encode_relative(dy), 0, code);
                p.set_des(desk);
                e.queue(p);
                return true;
            }
            let virt = with_state(|s| {
                s.virt.0 = (s.virt.0 + dx).clamp(pb.left - 1, pb.right);
                s.virt.1 = (s.virt.1 + dy).clamp(pb.top - 1, pb.bottom);
                s.virt
            });
            if let Some((target, dir)) = try_jump(e, desk, virt, &pb) {
                match target {
                    Target::Local => {
                        // Coming back to this computer: landing on the primary screen.
                        let (lx, ly) = switching::landing_point(virt.0, virt.1, dir, &pb);
                        go_local(Some((lx.clamp(pb.left, pb.right - 1), ly.clamp(pb.top, pb.bottom - 1))));
                    }
                    Target::Remote(id) => {
                        let land = switching::landing_point(virt.0, virt.1, dir, &pb);
                        go_remote(id, Some(universal(land, &pb)));
                    }
                }
                return true;
            }
            let (ux, uy) = universal(virt, &pb);
            let mut p = Packet::mouse(ux, uy, 0, code);
            p.set_des(desk);
            e.queue(p);
            return true;
        }
        let virt = with_state(|s| s.virt);
        let (ux, uy) = if relative {
            (switching::encode_relative(0), switching::encode_relative(0))
        } else {
            universal(virt, &pb)
        };
        let mut p = Packet::mouse(ux, uy, wheel, code);
        p.set_des(desk);
        e.queue(p);
        true
    }

    /// Returns true to swallow the key.
    fn on_key(vk: u32, flags: u32) -> bool {
        let Some(e) = engine() else { return false };
        let up = flags & LLKHF_UP != 0;
        let down = !up;
        let vk_i = vk as i32;
        let now = Instant::now();
        let is_ctrl = matches!(vk, 0xA2 | 0xA3 | 0x11);
        let (ctrl, alt, shift, win, tapped_three) = with_state(|s| {
            match vk {
                0xA2 | 0x11 => s.ctrl_l = down,
                0xA3 => s.ctrl_r = down,
                0xA4 | 0xA5 | 0x12 => s.alt = down,
                0xA0 | 0xA1 | 0x10 => s.shift = down,
                0x5B | 0x5C => s.win = down,
                _ => {
                    if down {
                        s.last_other_key = now;
                    }
                }
            }
            let mut three = false;
            if is_ctrl {
                s.ctrl_taps.push_back(now);
                while s.ctrl_taps.len() > 4 {
                    s.ctrl_taps.pop_front();
                }
                if s.ctrl_taps.len() == 4
                    && now.duration_since(s.ctrl_taps[0]).as_millis() <= switching::CTRL_TAP_WINDOW_MS
                    && now.duration_since(s.last_other_key).as_millis() > 1000
                {
                    three = true;
                    s.ctrl_taps.clear();
                }
            }
            (s.ctrl(), s.alt, s.shift, s.win, three)
        });

        let (hk_switch, hk_set, hk_lock, hk_rec, hk_exit, hk_easy, hk_all) = {
            let s = e.settings();
            (
                s.hotkey_switch_machine,
                s.hotkey_show_settings,
                s.hotkey_lock,
                s.hotkey_reconnect,
                s.hotkey_exit,
                s.hotkey_toggle_easy_mouse,
                s.hotkey_switch_all,
            )
        };

        if tapped_three && hk_all == 1 {
            toggle_all();
        }

        if down && ctrl && alt {
            if hk_switch != 0 && vk >= hk_switch && vk < hk_switch + 4 {
                let slot = (vk - hk_switch) as usize;
                e.switch_to_slot(slot);
                let key = if hk_switch == 112 { format!("F{}", slot + 1) } else { format!("{}", slot + 1) };
                e.log(&format!("Control has been switched to slot {} by the hotkey Ctrl+Alt+{key}", slot + 1));
                return true;
            }
            if shift && hk_exit != 0 && vk == hk_exit {
                e.request_exit();
                return true;
            }
            if !shift && hk_set != 0 && vk == hk_set {
                e.request_show_settings();
                return true;
            }
            if hk_rec != 0 && vk == hk_rec {
                e.reconnect();
                return true;
            }
            if hk_easy != 0 && vk == hk_easy {
                e.toggle_easy_mouse();
                return true;
            }
            if hk_all > 1 && vk == hk_all {
                toggle_all();
                return true;
            }
            if hk_lock != 0 && vk == hk_lock {
                let double = with_state(|s| {
                    let d = s
                        .last_lock_press
                        .map(|t| now.duration_since(t).as_millis() <= switching::LOCK_DOUBLE_PRESS_MS)
                        .unwrap_or(false);
                    s.last_lock_press = if d { None } else { Some(now) };
                    d
                });
                if double {
                    lock_all(e, vk_i);
                    return true;
                }
            }
        }
        if down && win && vk == b'L' as u32 && e.desktop() != e.my_id {
            go_local(None);
            return false;
        }

        let desk = e.desktop();
        if desk == e.my_id {
            return false;
        }
        let wire_flags = flags as i32 & (KEY_UP_FLAG | LLKHF_EXTENDED as i32);
        let mut p = Packet::key(vk_i, wire_flags);
        p.set_des(desk);
        e.queue(p);
        if desk == ID_ALL {
            return false;
        }
        with_state(|s| {
            if down {
                s.remote_down.insert(vk_i);
            } else {
                s.remote_down.remove(&vk_i);
            }
        });
        true
    }

    /// Ctrl+Alt+L twice: everyone gets Ctrl+Alt+L addressed to ALL, then we lock.
    fn lock_all(e: &Engine, l_vk: i32) {
        e.log("Locking all computers.");
        if e.desktop() != e.my_id {
            go_local(None);
        }
        for (vk, f) in [(0xA2, 0), (0xA4, 0), (l_vk, 0), (l_vk, KEY_UP_FLAG), (0xA4, KEY_UP_FLAG), (0xA2, KEY_UP_FLAG)] {
            let mut p = Packet::key(vk, f);
            p.set_des(ID_ALL);
            e.queue(p);
        }
        unsafe {
            LockWorkStation();
        }
    }

    unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(l as *const MSLLHOOKSTRUCT);
            if info.flags & LLMHF_INJECTED == 0 {
                REAL_INPUT.fetch_add(1, Ordering::Relaxed);
            }
            if info.flags & LLMHF_INJECTED == 0 && on_mouse(w as u32, (info.pt.x, info.pt.y), info.mouseData) {
                return 1;
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(l as *const KBDLLHOOKSTRUCT);
            if info.flags & LLKHF_INJECTED == 0 {
                REAL_INPUT.fetch_add(1, Ordering::Relaxed);
            }
            if info.flags & LLKHF_INJECTED == 0 && on_key(info.vkCode, info.flags) {
                return 1;
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, w, l)
    }

    // ----- replay on the controlled machine -----

    fn send_mouse(dx: i32, dy: i32, data: i32, flags: u32) {
        let inp = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 },
            },
        };
        unsafe {
            SendInput(1, &inp, std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn button_flags(code: i32, data: i32) -> (u32, i32) {
        match code {
            wm::LDOWN => (MOUSEEVENTF_LEFTDOWN, 0),
            wm::LUP => (MOUSEEVENTF_LEFTUP, 0),
            wm::RDOWN => (MOUSEEVENTF_RIGHTDOWN, 0),
            wm::RUP => (MOUSEEVENTF_RIGHTUP, 0),
            wm::MDOWN => (MOUSEEVENTF_MIDDLEDOWN, 0),
            wm::MUP => (MOUSEEVENTF_MIDDLEUP, 0),
            wm::WHEEL => (MOUSEEVENTF_WHEEL, data),
            wm::HWHEEL => (MOUSEEVENTF_HWHEEL, data),
            wm::XDOWN => (MOUSEEVENTF_XDOWN, data),
            wm::XUP => (MOUSEEVENTF_XUP, data),
            _ => (0, 0),
        }
    }

    /// x, y in 0..65535 over the primary screen.
    pub fn inject_mouse_absolute(x: i32, y: i32, delta: i32, code: i32) {
        let (extra, data) = button_flags(code, delta);
        send_mouse(x.clamp(0, 65535), y.clamp(0, 65535), data, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | extra);
    }

    pub fn inject_mouse_relative(dx: i32, dy: i32, delta: i32, code: i32) {
        let (extra, data) = button_flags(code, delta);
        let mv = if code == wm::MOVE { MOUSEEVENTF_MOVE } else { 0 };
        send_mouse(if mv != 0 { dx } else { 0 }, if mv != 0 { dy } else { 0 }, data, mv | extra);
    }

    pub fn inject_key(vk: i32, flags: i32, broadcast: bool) {
        let up = flags & KEY_UP_FLAG != 0;
        // A lock request arrives as Ctrl+Alt+L addressed to everyone.
        if broadcast && !up && vk == b'L' as i32 {
            let held = unsafe {
                (GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0
                    && (GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0
            };
            if held {
                for k in [VK_LMENU, VK_LCONTROL] {
                    send_key(k as i32, true, false);
                }
                unsafe {
                    LockWorkStation();
                }
                return;
            }
        }
        send_key(vk, up, flags & LLKHF_EXTENDED as i32 != 0);
    }

    fn send_key(vk: i32, up: bool, ext: bool) {
        let mut f = 0;
        if up {
            f |= KEYEVENTF_KEYUP;
        }
        if ext {
            f |= KEYEVENTF_EXTENDEDKEY;
        }
        let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
        let inp = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk as u16, wScan: scan, dwFlags: f, time: 0, dwExtraInfo: 0 },
            },
        };
        unsafe {
            SendInput(1, &inp, std::mem::size_of::<INPUT>() as i32);
        }
    }
}
