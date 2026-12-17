//! Edge switching, hotkeys and forwarding of local mouse/keyboard input. The same on
//! every system; capturing and replaying input is done by the module for each one.

use crate::net::{Engine, Target};
use crate::protocol::{wm, Packet, ID_ALL, KEY_UP_FLAG};
use crate::switching::{self, Dir, EasyMouse, Rect};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

#[cfg(target_os = "macos")]
#[path = "input/mac.rs"]
mod sys;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "input/other.rs"]
mod sys;
#[cfg(windows)]
#[path = "input/win.rs"]
mod sys;

#[cfg(target_os = "macos")]
pub use sys::{needs_permission, open_permission_settings};
pub use sys::{
    cursor_pos, desktop_bounds, inject_mouse_absolute, inject_mouse_relative, keep_awake, stop, take_real_input_count,
};

/// Set in key flags for keys Windows calls "extended" (arrows, right Ctrl, ...).
pub const KEY_EXTENDED_FLAG: i32 = 1;

static ENGINE: OnceLock<Arc<Engine>> = OnceLock::new();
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
    /// Keys pressed while this computer had control. Their release must reach it too,
    /// or they stay stuck here after a hotkey switch.
    local_down: HashSet<u32>,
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
            local_down: HashSet::new(),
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
    if ENGINE.set(e).is_ok() {
        sys::start();
    }
}

/// Give input to computer `id`. While that is another computer, the local pointer is held.
fn set_desktop(e: &Engine, id: u32) {
    let remote = id != e.my_id && id != ID_ALL;
    if remote {
        sys::hold_pointer(true);
    }
    e.set_desktop(id);
    if !remote {
        sys::hold_pointer(false);
    }
}

/// Where the local pointer is held while another computer is being controlled.
#[cfg(target_os = "macos")]
fn held_at() -> Option<(i32, i32)> {
    let e = engine()?;
    let d = e.desktop();
    (d != e.my_id && d != ID_ALL).then(|| with_state(|s| s.park))
}

fn universal(p: (i32, i32), b: &Rect) -> (i32, i32) {
    (switching::to_universal(p.0, b.left, b.right), switching::to_universal(p.1, b.top, b.bottom))
}

/// Hand control to remote machine `id`. `universal` = landing point in 0..65535.
pub fn go_remote(id: u32, universal_pt: Option<(i32, i32)>) {
    let Some(e) = engine() else { return };
    let prev = e.desktop();
    let pb = sys::primary_bounds();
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
    set_desktop(e, id);
    sys::set_cursor(park.0, park.1);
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
        sys::set_cursor(x, y);
    }
    sys::hold_pointer(false);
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
        set_desktop(e, e.my_id);
        e.log("Switched back from ALL mode.");
    } else {
        let prev = e.desktop();
        if prev != e.my_id {
            release_remote_keys(prev);
            let pb = sys::primary_bounds();
            let v = with_state(|s| s.virt);
            sys::set_cursor(v.0.clamp(pb.left, pb.right - 1), v.1.clamp(pb.top, pb.bottom - 1));
        }
        set_desktop(e, ID_ALL);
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
    if e.settings().block_mouse_at_corners && switching::near_corner(pt.0, pt.1, &sys::monitors()) {
        return None;
    }
    let target = e.neighbour_of(from_id, dir)?;
    if !e.can_jump() {
        return None;
    }
    Some((target, dir))
}

/// `code` is a WM_ mouse message; `wheel` the wheel distance or extra button number.
/// Returns true to swallow the event.
fn on_mouse(code: i32, pt: (i32, i32), wheel: i32) -> bool {
    let Some(e) = engine() else { return false };
    let desk = e.desktop();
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
    let pb = sys::primary_bounds();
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

/// `vk` is the Windows code of the key; `wire` the code and flags to send for it.
/// Returns true to swallow the key.
fn on_key(vk: u32, up: bool, wire: (i32, i32)) -> bool {
    let Some(e) = engine() else { return false };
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
    let pressed_here = with_state(|s| {
        if desk != e.my_id && desk != ID_ALL {
            up && s.local_down.remove(&vk)
        } else {
            if down {
                s.local_down.insert(vk);
            } else {
                s.local_down.remove(&vk);
            }
            false
        }
    });
    if desk == e.my_id {
        return false;
    }
    let mut p = Packet::key(wire.0, wire.1);
    p.set_des(desk);
    e.queue(p);
    if desk == ID_ALL {
        return false;
    }
    with_state(|s| {
        if down {
            s.remote_down.insert(wire.0);
        } else {
            s.remote_down.remove(&wire.0);
        }
    });
    !pressed_here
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
    sys::lock_screen();
}

/// Replay a key from another computer on this one.
pub fn inject_key(vk: i32, flags: i32, broadcast: bool) {
    let up = flags & KEY_UP_FLAG != 0;
    // A lock request arrives as Ctrl+Alt+L addressed to everyone.
    if broadcast && !up && vk == b'L' as i32 && sys::ctrl_alt_down() {
        sys::send_key(0xA4, true, false);
        sys::send_key(0xA2, true, false);
        sys::lock_screen();
        return;
    }
    sys::send_key(vk, up, flags & KEY_EXTENDED_FLAG != 0);
}
