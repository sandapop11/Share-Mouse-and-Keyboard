//! Persistent settings. Names and defaults follow the original's settings class
//! (see MECHANICS.md). Stored as JSON in the user's app-data folder instead of the
//! registry; the security key is protected with Windows DPAPI where available.

use crate::switching::Layout;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT_TCP_PORT: u16 = 15100;
pub const MIN_KEY_LEN: usize = 16;
pub const MAX_KEY_LEN: usize = 22;
pub const MAX_NAME_LEN: usize = 126;
pub const KEY_EXPIRE_DAYS: u64 = 365;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    // Machine setup
    pub machine_matrix: [String; 4],
    pub matrix_one_row: bool,
    /// With `matrix_one_row`: the row is a top-to-bottom stack.
    pub matrix_vertical: bool,
    /// When the layout was last edited (Unix seconds, always increasing). When computers
    /// link, the newest layout wins.
    pub matrix_stamp: u32,
    pub machine_id: u32,
    pub tcp_port: u16,
    /// Security key, DPAPI-protected and base64 encoded on disk.
    pub my_key_protected: String,
    pub first_run: bool,

    // Other options
    pub matrix_circle: bool,
    pub share_clipboard: bool,
    pub transfer_file: bool,
    pub block_screen_saver: bool,
    pub move_mouse_relatively: bool,
    pub hide_logon_logo: bool,
    pub block_mouse_at_corners: bool,
    pub hide_mouse: bool,
    pub use_vk_map: bool,
    pub draw_mouse: bool,
    pub show_clip_net_status: bool,
    pub reverse_lookup: bool,
    pub send_error_log: bool,
    pub same_subnet_only: bool,
    pub disable_cad: bool,
    pub steal_focus_when_switching: bool,

    // Keyboard shortcuts (virtual-key codes, 0 = disabled)
    pub hotkey_switch_machine: u32,
    pub hotkey_show_settings: u32,
    pub hotkey_exit: u32,
    pub hotkey_lock: u32,
    pub hotkey_switch_all: u32,
    pub hotkey_reconnect: u32,
    pub hotkey_capture: u32,
    pub hotkey_toggle_easy_mouse: u32,
    pub easy_mouse: i32,

    // IP mappings
    pub name2ip: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            machine_matrix: Default::default(),
            matrix_one_row: true,
            matrix_vertical: false,
            matrix_stamp: 0,
            machine_id: 0,
            tcp_port: DEFAULT_TCP_PORT,
            my_key_protected: String::new(),
            first_run: true,
            matrix_circle: false,
            share_clipboard: true,
            transfer_file: true,
            block_screen_saver: true,
            move_mouse_relatively: false,
            hide_logon_logo: true,
            block_mouse_at_corners: false,
            hide_mouse: true,
            use_vk_map: false,
            draw_mouse: true,
            show_clip_net_status: false,
            reverse_lookup: false,
            send_error_log: false,
            same_subnet_only: false,
            disable_cad: true,
            steal_focus_when_switching: true,
            hotkey_switch_machine: 112,
            hotkey_show_settings: 77,
            hotkey_exit: 81,
            hotkey_lock: 76,
            hotkey_switch_all: 0,
            hotkey_reconnect: 82,
            hotkey_capture: 83,
            hotkey_toggle_easy_mouse: 0,
            easy_mouse: 1,
            name2ip: "SampleRemoteMachineA 192.168.1.5\r\nSampleRemoteMachineB 192.168.1.6"
                .to_string(),
        }
    }
}

const SETTINGS_DIR: &str = "ShareMouse";
/// Folder used while the app was called "Mouse Across"; read once to carry settings over.
const OLD_SETTINGS_DIR: &str = "MouseAcross";

fn settings_path(dir: &str) -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir());
    base.join(dir).join("settings.json")
}

impl Settings {
    pub fn load() -> Self {
        let path = settings_path(SETTINGS_DIR);
        let migrate = !path.exists();
        let source = if migrate { settings_path(OLD_SETTINGS_DIR) } else { path };
        let loaded: Option<Settings> = std::fs::read(source)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let migrated = migrate && loaded.is_some();
        let mut s = loaded.unwrap_or_default();
        if s.machine_id == 0 {
            s.machine_id = loop {
                let v: u32 = rand::random();
                if v > 0 && v != 255 {
                    break v;
                }
            };
            s.save();
        } else if migrated {
            s.save();
        }
        s
    }

    pub fn save(&self) {
        let p = settings_path(SETTINGS_DIR);
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(j) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(p, j);
        }
    }

    pub fn layout(&self) -> Layout {
        match (self.matrix_one_row, self.matrix_vertical) {
            (false, _) => Layout::TwoRows,
            (true, true) => Layout::Vertical,
            (true, false) => Layout::Horizontal,
        }
    }

    pub fn set_layout(&mut self, l: Layout) {
        self.matrix_one_row = l != Layout::TwoRows;
        self.matrix_vertical = l == Layout::Vertical;
    }

    pub fn same_matrix(&self, o: &Settings) -> bool {
        self.machine_matrix == o.machine_matrix
            && self.layout() == o.layout()
            && self.matrix_circle == o.matrix_circle
    }

    /// Mark the layout as edited now. Never goes backwards, even if another computer's
    /// clock runs ahead.
    pub fn touch_matrix(&mut self) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as u32)
            .unwrap_or(0);
        self.matrix_stamp = now.max(self.matrix_stamp.saturating_add(1));
    }

    pub fn key(&self) -> String {
        unprotect(&self.my_key_protected).unwrap_or_default()
    }

    pub fn set_key(&mut self, key: &str) {
        self.my_key_protected = protect(key);
    }

    /// Name -> IP pairs from the "IP Mappings" tab, one "NAME IP" per line.
    pub fn name_to_ip(&self) -> Vec<(String, String)> {
        self.name2ip
            .lines()
            .filter_map(|l| {
                let mut it = l.split_whitespace();
                Some((it.next()?.to_uppercase(), it.next()?.to_string()))
            })
            .collect()
    }
}

/// Key rules: at least 16 characters once spaces are removed.
pub fn is_key_valid(key: &str) -> bool {
    key.chars().filter(|c| !c.is_whitespace()).count() >= MIN_KEY_LEN
}

pub fn strip_key(key: &str) -> String {
    key.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Character sets the original's key generator cycles through, in this order.
pub const KEY_SETS: [&str; 4] = [
    "abcdefghjkmnpqrstuvxyz",
    "ABCDEFGHJKMNPQRSTUVXYZ",
    "123456789",
    "~!@#$%^*()_-+=:;<,>.?/\\|[]",
];

/// New random key: 16 characters; character i comes from set i % 4, picked by one
/// random byte modulo the set length.
pub fn create_random_key() -> String {
    use rand::RngCore;
    let mut rng = rand::rngs::OsRng;
    (0..MIN_KEY_LEN)
        .map(|i| {
            let set = KEY_SETS[i % KEY_SETS.len()].as_bytes();
            let mut b = [0u8; 1];
            rng.fill_bytes(&mut b);
            set[b[0] as usize % set.len()] as char
        })
        .collect()
}

/// Key as shown in the box: groups of 4 characters joined by two spaces.
pub fn key_display(key: &str) -> String {
    let chars: Vec<char> = key.chars().filter(|c| !c.is_whitespace()).collect();
    chars
        .chunks(4)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("  ")
}

pub fn local_machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "THIS-PC".into())
        .to_uppercase()
}

/// Must not change with the app name: saved keys can only be decrypted with this exact value.
const ENTROPY: &[u8] = b"MouseAcross-key-v1";

#[cfg(windows)]
fn protect(plain: &str) -> String {
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
    use windows_sys::Win32::Foundation::LocalFree;
    let mut data = plain.as_bytes().to_vec();
    let mut ent = ENTROPY.to_vec();
    let inp = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_mut_ptr() };
    let ent_b = CRYPT_INTEGER_BLOB { cbData: ent.len() as u32, pbData: ent.as_mut_ptr() };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        if CryptProtectData(&inp, std::ptr::null(), &ent_b, std::ptr::null(), std::ptr::null(), 0, &mut out) != 0 {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            return format!("dpapi:{}", b64_encode(&bytes));
        }
    }
    format!("plain:{}", b64_encode(plain.as_bytes()))
}

#[cfg(windows)]
fn unprotect(s: &str) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
    use windows_sys::Win32::Foundation::LocalFree;
    if let Some(rest) = s.strip_prefix("plain:") {
        return String::from_utf8(b64_decode(rest)?).ok();
    }
    let mut data = b64_decode(s.strip_prefix("dpapi:")?)?;
    let mut ent = ENTROPY.to_vec();
    let inp = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_mut_ptr() };
    let ent_b = CRYPT_INTEGER_BLOB { cbData: ent.len() as u32, pbData: ent.as_mut_ptr() };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        if CryptUnprotectData(&inp, std::ptr::null_mut(), &ent_b, std::ptr::null(), std::ptr::null(), 0, &mut out) != 0 {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            return String::from_utf8(bytes).ok();
        }
    }
    None
}

#[cfg(not(windows))]
fn protect(plain: &str) -> String {
    format!("plain:{}", b64_encode(plain.as_bytes()))
}

#[cfg(not(windows))]
fn unprotect(s: &str) -> Option<String> {
    String::from_utf8(b64_decode(s.strip_prefix("plain:")?)?).ok()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in s.bytes().filter(|&c| c != b'=') {
        let v = B64.iter().position(|&x| x == c)? as u32;
        buf = buf << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}
