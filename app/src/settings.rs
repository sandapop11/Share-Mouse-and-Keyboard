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

    /// On a Mac: Ctrl from other computers acts as Command and the other way round.
    pub mac_swap_ctrl_command: bool,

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
            mac_swap_ctrl_command: true,
            name2ip: "SampleRemoteMachineA 192.168.1.5\r\nSampleRemoteMachineB 192.168.1.6"
                .to_string(),
        }
    }
}

const SETTINGS_DIR: &str = "ShareMouse";
/// Folder used while the app was called "Mouse Across"; read once to carry settings over.
const OLD_SETTINGS_DIR: &str = "MouseAcross";

fn settings_path(dir: &str) -> PathBuf {
    base_dir().join(dir).join("settings.json")
}

/// Where this system keeps apps' settings.
fn base_dir() -> PathBuf {
    let var = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))
    };
    dir.unwrap_or_else(std::env::temp_dir)
}

/// Files fetched from other computers, kept until the next fetch.
#[cfg(not(windows))]
pub fn received_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match home {
        Some(h) if cfg!(target_os = "macos") => h.join("Library/Caches/ShareMouse"),
        Some(h) => h.join(".cache/sharemouse"),
        None => std::env::temp_dir().join("sharemouse"),
    }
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
            let _ = std::fs::write(&p, j);
            // Only this user may read it.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
            }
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
        .ok()
        .or_else(host_name)
        // A Mac calls itself NAME.local; the others use NAME.
        .and_then(|n| n.split('.').next().filter(|n| !n.is_empty()).map(str::to_uppercase))
        .unwrap_or_else(|| "THIS-PC".into())
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut b = [0u8; 256];
    let ok = unsafe { libc::gethostname(b.as_mut_ptr() as *mut libc::c_char, b.len() - 1) } == 0;
    let end = b.iter().position(|&c| c == 0)?;
    ok.then(|| String::from_utf8_lossy(&b[..end]).into_owned())
}

#[cfg(not(unix))]
fn host_name() -> Option<String> {
    None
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

/// The security key is encrypted with a random key that only this app can get from the
/// Mac's Keychain.
#[cfg(target_os = "macos")]
mod keychain {
    use super::{b64_decode, b64_encode};
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::ChaCha20Poly1305;
    use rand::RngCore;
    use security_framework::passwords::{get_generic_password, set_generic_password};
    use std::sync::OnceLock;

    const SERVICE: &str = "ShareMouse";
    const ACCOUNT: &str = "settings key";
    const NOT_FOUND: i32 = -25300;

    /// Asked for once per run: the Keychain may show a question each time.
    fn cipher() -> Option<&'static ChaCha20Poly1305> {
        static CIPHER: OnceLock<Option<ChaCha20Poly1305>> = OnceLock::new();
        CIPHER
            .get_or_init(|| {
                let key = match get_generic_password(SERVICE, ACCOUNT) {
                    Ok(k) => k,
                    Err(e) if e.code() == NOT_FOUND => {
                        let mut k = vec![0u8; 32];
                        rand::rngs::OsRng.fill_bytes(&mut k);
                        set_generic_password(SERVICE, ACCOUNT, &k).ok()?;
                        k
                    }
                    Err(_) => return None,
                };
                ChaCha20Poly1305::new_from_slice(&key).ok()
            })
            .as_ref()
    }

    pub fn seal(plain: &str) -> Option<String> {
        let mut out = vec![0u8; 12];
        rand::rngs::OsRng.fill_bytes(&mut out);
        let nonce: [u8; 12] = out[..].try_into().ok()?;
        out.extend(cipher()?.encrypt(&nonce.into(), plain.as_bytes()).ok()?);
        Some(format!("keychain:{}", b64_encode(&out)))
    }

    pub fn open(s: &str) -> Option<String> {
        let data = b64_decode(s.strip_prefix("keychain:")?)?;
        let (nonce, body) = data.split_at_checked(12)?;
        let nonce: [u8; 12] = nonce.try_into().ok()?;
        String::from_utf8(cipher()?.decrypt(&nonce.into(), body).ok()?).ok()
    }

    #[cfg(test)]
    #[test]
    fn sealed_key_opens_again() {
        let s = seal("secret key").expect("Keychain is available");
        assert!(!s.contains("secret"));
        assert_eq!(open(&s).as_deref(), Some("secret key"));
        assert_eq!(open("keychain:AAAA"), None);
    }
}

#[cfg(target_os = "macos")]
fn protect(plain: &str) -> String {
    keychain::seal(plain).unwrap_or_else(|| format!("plain:{}", b64_encode(plain.as_bytes())))
}

#[cfg(target_os = "macos")]
fn unprotect(s: &str) -> Option<String> {
    match s.strip_prefix("plain:") {
        Some(p) => String::from_utf8(b64_decode(p)?).ok(),
        None => keychain::open(s),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn protect(plain: &str) -> String {
    format!("plain:{}", b64_encode(plain.as_bytes()))
}

#[cfg(not(any(windows, target_os = "macos")))]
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
