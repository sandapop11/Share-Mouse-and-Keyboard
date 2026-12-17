//! macOS: an event tap captures input, posted CGEvents replay it. Both need the user's
//! permission under Privacy & Security > Accessibility.

use super::{engine, held_at, on_key, on_mouse, KEY_EXTENDED_FLAG};
use crate::keys;
use crate::protocol::{wm, KEY_UP_FLAG};
use crate::switching::{self, Rect};
use objc2_core_foundation::{
    kCFRunLoopCommonModes, CFBoolean, CFDictionary, CFMachPort, CFRetained, CFRunLoop, CFString, CGPoint,
};
use objc2_core_graphics::*;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::ffi::{c_char, c_void};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Marks events this app posts, so the tap doesn't take them for the user's own.
const OURS: i64 = 0x5348_4D53;
/// Pixels scrolled per wheel notch (120 on the wire).
const PIXELS_PER_NOTCH: i32 = 40;
const NOTCH: i32 = 120;
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    static kAXTrustedCheckOptionPrompt: &'static CFString;
    fn AXIsProcessTrusted() -> u8;
    fn AXIsProcessTrustedWithOptions(options: *const CFDictionary) -> u8;
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPMAssertionDeclareUserActivity(name: &CFString, kind: u32, id: *mut u32) -> i32;
}

static TAP: AtomicPtr<CFMachPort> = AtomicPtr::new(std::ptr::null_mut());
static STOPPED: AtomicBool = AtomicBool::new(false);
static WAITING_FOR_PERMISSION: AtomicBool = AtomicBool::new(false);
static REAL_INPUT: AtomicU32 = AtomicU32::new(0);

fn log(m: &str) {
    if let Some(e) = engine() {
        e.log(m);
    }
}

// ----- permission -----

pub fn needs_permission() -> bool {
    WAITING_FOR_PERMISSION.load(Ordering::SeqCst)
}

pub fn open_permission_settings() {
    let _ = std::process::Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

/// Shows the system's "would like to control this computer" message once.
fn ask_for_permission() {
    unsafe {
        let options = CFDictionary::from_slices(&[kAXTrustedCheckOptionPrompt], &[CFBoolean::new(true)]);
        let options: &CFDictionary = options.as_opaque();
        AXIsProcessTrustedWithOptions(options);
    }
}

// ----- capture -----

pub fn start() {
    // Without this macOS slows the app down when its window is hidden.
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(
        NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical,
        &NSString::from_str("Sharing the mouse and keyboard"),
    );
    std::mem::forget(activity);

    std::thread::spawn(|| {
        let mut asked = false;
        while !STOPPED.load(Ordering::SeqCst) {
            if unsafe { AXIsProcessTrusted() } != 0 {
                if let Some(tap) = create_tap() {
                    WAITING_FOR_PERMISSION.store(false, Ordering::SeqCst);
                    log("Input hook installed.");
                    run_tap(tap);
                    return;
                }
            }
            if !asked {
                asked = true;
                WAITING_FOR_PERMISSION.store(true, Ordering::SeqCst);
                log("Waiting for permission: turn on ShareMouse in System Settings > Privacy & Security > Accessibility.");
                ask_for_permission();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
}

pub fn stop() {
    STOPPED.store(true, Ordering::SeqCst);
    hold_pointer(false);
    if let Some(tap) = unsafe { TAP.load(Ordering::SeqCst).as_ref() } {
        CGEvent::tap_enable(tap, false);
    }
}

fn create_tap() -> Option<CFRetained<CFMachPort>> {
    let mask = [
        CGEventType::MouseMoved,
        CGEventType::LeftMouseDown,
        CGEventType::LeftMouseUp,
        CGEventType::LeftMouseDragged,
        CGEventType::RightMouseDown,
        CGEventType::RightMouseUp,
        CGEventType::RightMouseDragged,
        CGEventType::OtherMouseDown,
        CGEventType::OtherMouseUp,
        CGEventType::OtherMouseDragged,
        CGEventType::ScrollWheel,
        CGEventType::KeyDown,
        CGEventType::KeyUp,
        CGEventType::FlagsChanged,
    ]
    .iter()
    .fold(0, |m, t| m | 1u64 << t.0);
    unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(tap_callback),
            std::ptr::null_mut(),
        )
    }
}

/// Delivers events on this thread until the app ends.
fn run_tap(tap: CFRetained<CFMachPort>) {
    let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0);
    if let Some(l) = CFRunLoop::current() {
        l.add_source(source.as_deref(), unsafe { kCFRunLoopCommonModes });
    }
    // Kept for the life of the process.
    TAP.store(CFRetained::into_raw(tap).as_ptr(), Ordering::SeqCst);
    CFRunLoop::run();
}

unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    kind: CGEventType,
    event: NonNull<CGEvent>,
    _info: *mut c_void,
) -> *mut CGEvent {
    if kind == CGEventType::TapDisabledByTimeout || kind == CGEventType::TapDisabledByUserInput {
        if !STOPPED.load(Ordering::SeqCst) {
            if let Some(tap) = TAP.load(Ordering::SeqCst).as_ref() {
                CGEvent::tap_enable(tap, true);
            }
        }
        return event.as_ptr();
    }
    let ev = event.as_ref();
    if field(ev, CGEventField::EventSourceUserData) == OURS {
        return event.as_ptr();
    }
    REAL_INPUT.fetch_add(1, Ordering::Relaxed);
    if captured(kind, ev) {
        std::ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

fn field(ev: &CGEvent, f: CGEventField) -> i64 {
    CGEvent::integer_value_field(Some(ev), f)
}

/// Passes one event on in Windows terms. True when it must not reach this Mac.
fn captured(kind: CGEventType, ev: &CGEvent) -> bool {
    let at = CGEvent::location(Some(ev));
    let at = (at.x.floor() as i32, at.y.floor() as i32);
    let button = || match field(ev, CGEventField::MouseEventButtonNumber) {
        2 => None,
        3 => Some(1),
        _ => Some(2),
    };
    match kind {
        CGEventType::MouseMoved
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged
        | CGEventType::OtherMouseDragged => {
            // The pointer is frozen while held, so only the distance moved counts.
            let to = held_at().map(|p| {
                let dx = field(ev, CGEventField::MouseEventDeltaX) as i32;
                let dy = field(ev, CGEventField::MouseEventDeltaY) as i32;
                (p.0 + dx, p.1 + dy)
            });
            on_mouse(wm::MOVE, to.unwrap_or(at), 0)
        }
        CGEventType::LeftMouseDown => on_mouse(wm::LDOWN, at, 0),
        CGEventType::LeftMouseUp => on_mouse(wm::LUP, at, 0),
        CGEventType::RightMouseDown => on_mouse(wm::RDOWN, at, 0),
        CGEventType::RightMouseUp => on_mouse(wm::RUP, at, 0),
        CGEventType::OtherMouseDown => match button() {
            None => on_mouse(wm::MDOWN, at, 0),
            Some(x) => on_mouse(wm::XDOWN, at, x),
        },
        CGEventType::OtherMouseUp => match button() {
            None => on_mouse(wm::MUP, at, 0),
            Some(x) => on_mouse(wm::XUP, at, x),
        },
        CGEventType::ScrollWheel => {
            let (v, h) = if field(ev, CGEventField::ScrollWheelEventIsContinuous) != 0 {
                let px = |f| field(ev, f) as i32 * NOTCH / PIXELS_PER_NOTCH;
                (
                    px(CGEventField::ScrollWheelEventPointDeltaAxis1),
                    px(CGEventField::ScrollWheelEventPointDeltaAxis2),
                )
            } else {
                let lines = |f| field(ev, f) as i32 * NOTCH;
                (lines(CGEventField::ScrollWheelEventDeltaAxis1), lines(CGEventField::ScrollWheelEventDeltaAxis2))
            };
            let mut swallow = held_at().is_some();
            if v != 0 {
                swallow |= on_mouse(wm::WHEEL, at, v);
            }
            // Positive is left on a Mac, right on Windows.
            if h != 0 {
                swallow |= on_mouse(wm::HWHEEL, at, -h);
            }
            swallow
        }
        CGEventType::KeyDown => key(ev, false),
        CGEventType::KeyUp => key(ev, true),
        CGEventType::FlagsChanged => {
            let code = field(ev, CGEventField::KeyboardEventKeycode) as u16;
            if code == 57 {
                // Caps Lock reports a change, not a press and a release.
                let swallow = key(ev, false);
                return key(ev, true) || swallow;
            }
            let side = keys::mac_modifier_flags(code) & 0xFFFF;
            key(ev, CGEvent::flags(Some(ev)).0 & side == 0)
        }
        _ => false,
    }
}

fn key(ev: &CGEvent, up: bool) -> bool {
    let code = field(ev, CGEventField::KeyboardEventKeycode) as u16;
    let Some((vk, ext)) = keys::from_mac(code) else {
        return held_at().is_some();
    };
    let (wire, ext) = match swapped(vk) {
        w if w != vk => (w, keys::is_extended(w)),
        w => (w, ext),
    };
    let flags = if up { KEY_UP_FLAG } else { 0 } | if ext { KEY_EXTENDED_FLAG } else { 0 };
    on_key(vk as u32, up, (wire, flags))
}

fn swapped(vk: i32) -> i32 {
    if engine().map_or(true, |e| e.settings().mac_swap_ctrl_command) {
        keys::swap_ctrl_command(vk)
    } else {
        vk
    }
}

pub fn take_real_input_count() -> u32 {
    REAL_INPUT.swap(0, Ordering::SeqCst)
}

// ----- screens and pointer -----

fn rect(d: CGDirectDisplayID) -> Rect {
    let r = CGDisplayBounds(d);
    Rect {
        left: r.origin.x as i32,
        top: r.origin.y as i32,
        right: (r.origin.x + r.size.width) as i32,
        bottom: (r.origin.y + r.size.height) as i32,
    }
}

pub fn primary_bounds() -> Rect {
    rect(CGMainDisplayID())
}

pub fn monitors() -> Vec<Rect> {
    let mut ids = [0; 16];
    let mut n = 0;
    unsafe { CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut n) };
    ids[..(n as usize).min(ids.len())].iter().map(|&d| rect(d)).collect()
}

pub fn desktop_bounds() -> Rect {
    monitors()
        .into_iter()
        .reduce(|a, b| Rect {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        })
        .unwrap_or_else(primary_bounds)
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    let ev = CGEvent::new(None)?;
    let p = CGEvent::location(Some(&ev));
    Some((p.x.floor() as i32, p.y.floor() as i32))
}

pub fn set_cursor(x: i32, y: i32) {
    CGWarpMouseCursorPosition(CGPoint { x: x as f64, y: y as f64 });
}

/// Freeze and hide the pointer while another computer is being controlled. Dropping the
/// events alone would still let it move.
pub fn hold_pointer(hold: bool) {
    static HELD: AtomicBool = AtomicBool::new(false);
    if HELD.swap(hold, Ordering::SeqCst) == hold {
        return;
    }
    CGAssociateMouseAndMouseCursorPosition(!hold);
    if hold {
        allow_hiding_in_background();
        CGDisplayHideCursor(CGMainDisplayID());
    } else {
        CGDisplayShowCursor(CGMainDisplayID());
    }
}

/// macOS only lets the front app hide the pointer unless this undocumented setting is on.
/// Looked up at run time: if it ever goes away the pointer just stays visible.
fn allow_hiding_in_background() {
    unsafe {
        let find = |name: &[u8]| libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr() as *const c_char);
        let (conn, set) = (find(b"_CGSDefaultConnection\0"), find(b"CGSSetConnectionProperty\0"));
        if conn.is_null() || set.is_null() {
            return;
        }
        let conn: extern "C" fn() -> i32 = std::mem::transmute(conn);
        let set: extern "C" fn(i32, i32, &CFString, &CFBoolean) -> i32 = std::mem::transmute(set);
        let id = conn();
        set(id, id, &CFString::from_str("SetsCursorInBackground"), CFBoolean::new(true));
    }
}

pub fn keep_awake() {
    const REMOTE_USER: u32 = 1;
    static ID: Mutex<u32> = Mutex::new(0);
    let mut id = ID.lock().unwrap();
    unsafe {
        IOPMAssertionDeclareUserActivity(&CFString::from_str("ShareMouse is in use"), REMOTE_USER, &mut *id);
    }
}

// ----- replay -----

struct Replay {
    /// Keys held by the other computer: (Windows code as received, Mac code).
    keys: Vec<(i32, u16)>,
    caps: bool,
    buttons: Vec<u32>,
    last_click: Option<(u32, Instant, (i32, i32), i64)>,
    /// Wheel distance too small to scroll a pixel yet: vertical, horizontal.
    wheel: (i32, i32),
}

static REPLAY: Mutex<Replay> =
    Mutex::new(Replay { keys: Vec::new(), caps: false, buttons: Vec::new(), last_click: None, wheel: (0, 0) });

impl Replay {
    fn flags(&self) -> u64 {
        let caps = if self.caps { CGEventFlags::MaskAlphaShift.0 } else { 0 };
        self.keys.iter().fold(caps, |f, k| f | keys::mac_modifier_flags(k.1))
    }
}

fn post(ev: Option<CFRetained<CGEvent>>, flags: u64) {
    let ev = ev.as_deref();
    CGEvent::set_integer_value_field(ev, CGEventField::EventSourceUserData, OURS);
    CGEvent::set_flags(ev, CGEventFlags(flags));
    CGEvent::post(CGEventTapLocation::HIDEventTap, ev);
}

/// x, y in 0..65535 over the main screen.
pub fn inject_mouse_absolute(x: i32, y: i32, delta: i32, code: i32) {
    let b = primary_bounds();
    let to = (
        switching::from_universal(x.clamp(0, 65535), b.left, b.right).min(b.right - 1),
        switching::from_universal(y.clamp(0, 65535), b.top, b.bottom).min(b.bottom - 1),
    );
    mouse(to, delta, code);
}

pub fn inject_mouse_relative(dx: i32, dy: i32, delta: i32, code: i32) {
    let Some((x, y)) = cursor_pos() else { return };
    let b = desktop_bounds();
    let (dx, dy) = if code == wm::MOVE { (dx, dy) } else { (0, 0) };
    mouse(((x + dx).clamp(b.left, b.right - 1), (y + dy).clamp(b.top, b.bottom - 1)), delta, code);
}

fn mouse(to: (i32, i32), delta: i32, code: i32) {
    let mut r = REPLAY.lock().unwrap();
    let flags = r.flags();
    let from = cursor_pos().unwrap_or(to);
    let point = CGPoint { x: to.0 as f64, y: to.1 as f64 };
    if from != to || code == wm::MOVE {
        // Apps only see a drag when the move says which button is down.
        let held = r.buttons.iter().min().copied();
        let kind = match held {
            None => CGEventType::MouseMoved,
            Some(0) => CGEventType::LeftMouseDragged,
            Some(1) => CGEventType::RightMouseDragged,
            Some(_) => CGEventType::OtherMouseDragged,
        };
        let ev = CGEvent::new_mouse_event(None, kind, point, CGMouseButton(held.unwrap_or(0)));
        CGEvent::set_integer_value_field(ev.as_deref(), CGEventField::MouseEventDeltaX, (to.0 - from.0) as i64);
        CGEvent::set_integer_value_field(ev.as_deref(), CGEventField::MouseEventDeltaY, (to.1 - from.1) as i64);
        post(ev, flags);
    }
    let side = if delta == 1 { 3 } else { 4 };
    let (kind, button, down) = match code {
        wm::LDOWN => (CGEventType::LeftMouseDown, 0, true),
        wm::LUP => (CGEventType::LeftMouseUp, 0, false),
        wm::RDOWN => (CGEventType::RightMouseDown, 1, true),
        wm::RUP => (CGEventType::RightMouseUp, 1, false),
        wm::MDOWN => (CGEventType::OtherMouseDown, 2, true),
        wm::MUP => (CGEventType::OtherMouseUp, 2, false),
        wm::XDOWN => (CGEventType::OtherMouseDown, side, true),
        wm::XUP => (CGEventType::OtherMouseUp, side, false),
        wm::WHEEL | wm::HWHEEL => {
            let left = if code == wm::WHEEL { &mut r.wheel.0 } else { &mut r.wheel.1 };
            *left += delta * PIXELS_PER_NOTCH;
            let px = *left / NOTCH;
            *left -= px * NOTCH;
            let (v, h) = if code == wm::WHEEL { (px, 0) } else { (0, -px) };
            if px != 0 {
                post(CGEvent::new_scroll_wheel_event2(None, CGScrollEventUnit::Pixel, 2, v, h, 0), flags);
            }
            return;
        }
        _ => return,
    };
    if down {
        let count = match r.last_click {
            Some((b, t, p, n))
                if b == button && t.elapsed() < DOUBLE_CLICK && (p.0 - to.0).abs() < 5 && (p.1 - to.1).abs() < 5 =>
            {
                n + 1
            }
            _ => 1,
        };
        r.last_click = Some((button, Instant::now(), to, count));
        r.buttons.push(button);
    } else {
        r.buttons.retain(|b| *b != button);
    }
    let ev = CGEvent::new_mouse_event(None, kind, point, CGMouseButton(button));
    let count = r.last_click.filter(|c| c.0 == button).map_or(1, |c| c.3);
    CGEvent::set_integer_value_field(ev.as_deref(), CGEventField::MouseEventClickState, count);
    post(ev, flags);
}

/// True while the other computer holds Ctrl and Alt.
pub fn ctrl_alt_down() -> bool {
    let r = REPLAY.lock().unwrap();
    let held = |codes: [i32; 3]| r.keys.iter().any(|k| codes.contains(&k.0));
    held([0xA2, 0xA3, 0x11]) && held([0xA4, 0xA5, 0x12])
}

pub fn send_key(vk: i32, up: bool, ext: bool) {
    let Some(code) = keys::to_mac(swapped(vk), ext) else { return };
    let mut r = REPLAY.lock().unwrap();
    if code == 57 {
        // Posting Caps Lock doesn't switch it on; typed letters follow this flag instead.
        if !up {
            r.caps = !r.caps;
        }
        return;
    }
    let repeat = r.keys.iter().any(|k| k.1 == code);
    if up {
        r.keys.retain(|k| k.1 != code);
    } else if !repeat {
        r.keys.push((vk, code));
    }
    // Real keyboards mark arrows and function keys like this, and some apps check it.
    let group = match code {
        123..=126 => CGEventFlags::MaskNumericPad.0 | CGEventFlags::MaskSecondaryFn.0,
        96..=101 | 103 | 105..=107 | 109 | 111 | 113..=122 => CGEventFlags::MaskSecondaryFn.0,
        65 | 67 | 69 | 71 | 75 | 76 | 78 | 82..=89 | 91 | 92 => CGEventFlags::MaskNumericPad.0,
        _ => 0,
    };
    let ev = CGEvent::new_keyboard_event(None, code, !up);
    if repeat && !up {
        CGEvent::set_integer_value_field(ev.as_deref(), CGEventField::KeyboardEventAutorepeat, 1);
    }
    post(ev, r.flags() | group);
}

/// Control+Command+Q, the system's own lock shortcut.
pub fn lock_screen() {
    const Q: u16 = 12;
    let flags = CGEventFlags::MaskControl.0 | CGEventFlags::MaskCommand.0;
    post(CGEvent::new_keyboard_event(None, Q, true), flags);
    post(CGEvent::new_keyboard_event(None, Q, false), flags);
}
