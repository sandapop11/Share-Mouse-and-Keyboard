//! Systems without input support: the window, clipboard and file copying still work.

use crate::switching::Rect;

pub fn start() {
    if let Some(e) = super::engine() {
        e.log("Sharing the mouse and keyboard isn't available on this system.");
    }
}
pub fn stop() {}
pub fn desktop_bounds() -> Rect {
    Rect { left: 0, top: 0, right: 1920, bottom: 1080 }
}
pub fn primary_bounds() -> Rect {
    desktop_bounds()
}
pub fn monitors() -> Vec<Rect> {
    vec![desktop_bounds()]
}
pub fn cursor_pos() -> Option<(i32, i32)> {
    None
}
pub fn set_cursor(_x: i32, _y: i32) {}
pub fn hold_pointer(_hold: bool) {}
pub fn take_real_input_count() -> u32 {
    0
}
pub fn keep_awake() {}
pub fn lock_screen() {}
pub fn ctrl_alt_down() -> bool {
    false
}
pub fn inject_mouse_absolute(_x: i32, _y: i32, _delta: i32, _code: i32) {}
pub fn inject_mouse_relative(_dx: i32, _dy: i32, _delta: i32, _code: i32) {}
pub fn send_key(_vk: i32, _up: bool, _ext: bool) {}
