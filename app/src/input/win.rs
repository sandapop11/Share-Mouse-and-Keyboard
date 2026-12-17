//! Windows: low-level hooks capture input, SendInput replays it.

use super::{engine, on_key, on_mouse};
use crate::protocol::{wm, KEY_UP_FLAG};
use crate::switching::Rect;
use std::sync::atomic::{AtomicU32, Ordering};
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

static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

pub fn start() {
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

pub fn set_cursor(x: i32, y: i32) {
    unsafe {
        SetCursorPos(x, y);
    }
}

/// The hook swallows moves, so the pointer stays where it is by itself.
pub fn hold_pointer(_hold: bool) {}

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

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(l as *const MSLLHOOKSTRUCT);
        if info.flags & LLMHF_INJECTED == 0 {
            REAL_INPUT.fetch_add(1, Ordering::Relaxed);
            let wheel = (info.mouseData >> 16) as u16 as i16 as i32;
            if on_mouse(w as i32, (info.pt.x, info.pt.y), wheel) {
                return 1;
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(l as *const KBDLLHOOKSTRUCT);
        if info.flags & LLKHF_INJECTED == 0 {
            REAL_INPUT.fetch_add(1, Ordering::Relaxed);
            let flags = info.flags as i32 & (KEY_UP_FLAG | LLKHF_EXTENDED as i32);
            if on_key(info.vkCode, info.flags & LLKHF_UP != 0, (info.vkCode as i32, flags)) {
                return 1;
            }
        }
    }
    CallNextHookEx(std::ptr::null_mut(), code, w, l)
}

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

pub fn ctrl_alt_down() -> bool {
    unsafe {
        (GetAsyncKeyState(VK_CONTROL as i32) as u16 & 0x8000) != 0
            && (GetAsyncKeyState(VK_MENU as i32) as u16 & 0x8000) != 0
    }
}

pub fn lock_screen() {
    unsafe {
        LockWorkStation();
    }
}

pub fn send_key(vk: i32, up: bool, ext: bool) {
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
