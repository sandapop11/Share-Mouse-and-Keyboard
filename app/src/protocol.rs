//! Packet layout and types (see MECHANICS.md, Packet).

pub const SMALL: usize = 32;
pub const BIG: usize = 64;
pub const ID_NONE: u32 = 0;
pub const ID_ALL: u32 = 255;
pub const DEDUP_WINDOW: usize = 50;
pub const NAME_LEN: usize = 32;
pub const CLIP_CHUNK: usize = 48;
pub const CLIP_INBAND_MAX: usize = 1_048_576;
pub const CLIP_SEPARATOR: &str = "{4CFF57F7-BEDD-43d5-AE8F-27A61E886F2F}";

pub mod ty {
    pub const INVALID: u8 = 255;
    pub const ERROR: u8 = 254;
    pub const HI: u8 = 2;
    pub const HELLO: u8 = 3;
    pub const BYEBYE: u8 = 4;
    pub const HEARTBEAT: u8 = 20;
    pub const AWAKE: u8 = 21;
    pub const HIDEMOUSE: u8 = 50;
    pub const HEARTBEAT_EX: u8 = 51;
    pub const HEARTBEAT_EX_L2: u8 = 52;
    pub const HEARTBEAT_EX_L3: u8 = 53;
    pub const CLIPBOARD: u8 = 69;
    pub const CLIPBOARD_DATA_END: u8 = 76;
    pub const MACHINE_SWITCHED: u8 = 77;
    pub const CLIPBOARD_ASK: u8 = 78;
    pub const CLIPBOARD_PUSH: u8 = 79;
    /// ShareMouse only: files were copied. Word 0 = number to ask for them by, word 1 = how
    /// many items. Never sent to the original app.
    pub const FILE_OFFER: u8 = 100;
    pub const NEXT_MACHINE: u8 = 121;
    pub const KEYBD: u8 = 122;
    pub const MOUSE: u8 = 123;
    pub const CLIPBOARD_TEXT: u8 = 124;
    pub const CLIPBOARD_IMAGE: u8 = 125;
    pub const HANDSHAKE: u8 = 126;
    pub const HANDSHAKE_ACK: u8 = 127;
    pub const MATRIX: u8 = 128;
    pub const MATRIX_SWAP_FLAG: u8 = 2;
    pub const MATRIX_TWO_ROW_FLAG: u8 = 4;
}

/// WM_ codes carried in mouse dwFlags.
pub mod wm {
    pub const MOVE: i32 = 512;
    pub const LDOWN: i32 = 513;
    pub const LUP: i32 = 514;
    pub const RDOWN: i32 = 516;
    pub const RUP: i32 = 517;
    pub const MDOWN: i32 = 519;
    pub const MUP: i32 = 520;
    pub const WHEEL: i32 = 522;
    pub const XDOWN: i32 = 523;
    pub const XUP: i32 = 524;
    pub const HWHEEL: i32 = 526;
}

pub const KEY_UP_FLAG: i32 = 128;

#[derive(Clone, Copy)]
pub struct Packet(pub [u8; BIG]);

impl Default for Packet {
    fn default() -> Self {
        Packet([0; BIG])
    }
}

pub fn is_big(t: u8) -> bool {
    matches!(t, 3 | 20 | 21 | 51 | 69 | 76 | 78 | 79 | 124..=127) || t & 0x80 != 0
}

impl Packet {
    pub fn new(t: u8) -> Self {
        let mut p = Packet::default();
        p.0[0] = t;
        p
    }
    pub fn ty(&self) -> u8 {
        self.0[0]
    }
    pub fn size(&self) -> usize {
        if is_big(self.ty()) {
            BIG
        } else {
            SMALL
        }
    }
    fn get_i32(&self, o: usize) -> i32 {
        i32::from_le_bytes(self.0[o..o + 4].try_into().unwrap())
    }
    fn set_i32(&mut self, o: usize, v: i32) {
        self.0[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    pub fn id(&self) -> u32 {
        self.get_i32(4) as u32
    }
    pub fn set_id(&mut self, v: u32) {
        self.set_i32(4, v as i32)
    }
    pub fn src(&self) -> u32 {
        self.get_i32(8) as u32
    }
    pub fn set_src(&mut self, v: u32) {
        self.set_i32(8, v as i32)
    }
    pub fn des(&self) -> u32 {
        self.get_i32(12) as u32
    }
    pub fn set_des(&mut self, v: u32) {
        self.set_i32(12, v as i32)
    }
    /// Payload ints at 16, 20, 24, 28 (mouse x, y, wDelta, dwFlags; key wVk, dwFlags at 24/28;
    /// Machine1..4).
    pub fn word(&self, i: usize) -> i32 {
        self.get_i32(16 + i * 4)
    }
    pub fn set_word(&mut self, i: usize, v: i32) {
        self.set_i32(16 + i * 4, v)
    }
    pub fn name(&self) -> String {
        String::from_utf8_lossy(&self.0[32..64]).trim_matches(|c: char| c == ' ' || c == '\0').to_string()
    }
    pub fn set_name(&mut self, n: &str) {
        let mut b = [b' '; NAME_LEN];
        for (i, c) in n.bytes().take(NAME_LEN).enumerate() {
            b[i] = if c.is_ascii() { c } else { b'?' };
        }
        self.0[32..64].copy_from_slice(&b);
    }

    pub fn mouse(x: i32, y: i32, delta: i32, flags: i32) -> Self {
        let mut p = Packet::new(ty::MOUSE);
        p.set_word(0, x);
        p.set_word(1, y);
        p.set_word(2, delta);
        p.set_word(3, flags);
        p
    }
    pub fn key(vk: i32, flags: i32) -> Self {
        let mut p = Packet::new(ty::KEYBD);
        p.set_word(2, vk);
        p.set_word(3, flags);
        p
    }

    /// Stamp magic and checksum before encryption: b3 = magic>>24, b2 = magic>>16,
    /// b1 = sum(b2..b31) mod 256.
    pub fn seal(&mut self, magic: u32) {
        self.0[3] = (magic >> 24) as u8;
        self.0[2] = (magic >> 16) as u8;
        self.0[1] = 0;
        let sum = self.0[2..32].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        self.0[1] = sum;
    }

    /// Check magic and checksum on the first 32 bytes; marks the packet invalid on failure
    /// and clears bytes 1..3 either way.
    pub fn verify(&mut self, magic: u32) -> bool {
        let got = ((self.0[3] as u32) << 24) | ((self.0[2] as u32) << 16);
        let sum = self.0[2..32].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        let ok = got == (magic & 0xFFFF_0000) && sum == self.0[1];
        if !ok {
            self.0[0] = ty::INVALID;
        }
        self.0[1] = 0;
        self.0[2] = 0;
        self.0[3] = 0;
        ok
    }
}

/// Clipboard text body: "TXT" + text, UTF-16LE, raw deflate.
pub fn encode_clip_text(text: &str) -> Vec<u8> {
    use std::io::Write;
    let tagged = format!("TXT{text}");
    let raw: Vec<u8> = tagged.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = enc.write_all(&raw);
    enc.finish().unwrap_or_default()
}

/// Decode a clipboard text body; prefers the TXT part, then untagged text.
pub fn decode_clip_text(data: &[u8]) -> Option<String> {
    use std::io::Read;
    let mut dec = flate2::read::DeflateDecoder::new(data);
    let mut raw = Vec::new();
    // Trailing zero padding after the deflate stream is ignored by the decoder.
    let _ = dec.read_to_end(&mut raw);
    if raw.is_empty() {
        return None;
    }
    let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let all = String::from_utf16_lossy(&units);
    let all = all.trim_end_matches('\0');
    let mut untagged = None;
    for part in all.split(CLIP_SEPARATOR) {
        if let Some(t) = part.strip_prefix("TXT") {
            return Some(t.to_string());
        }
        if !part.starts_with("RTF") && !part.starts_with("HTM") && !part.is_empty() {
            untagged.get_or_insert_with(|| part.to_string());
        }
    }
    untagged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_verify() {
        let mut p = Packet::mouse(100, 200, 0, wm::MOVE);
        p.set_src(42);
        p.seal(0x1234_5678);
        assert!(p.clone().verify(0x1234_0000 | 0x99));
        let mut bad = p;
        bad.0[20] ^= 1;
        assert!(!bad.verify(0x1234_5678));
    }

    #[test]
    fn clip_round_trip() {
        let mut b = encode_clip_text("hello wörld");
        b.extend_from_slice(&[0; 13]);
        assert_eq!(decode_clip_text(&b).as_deref(), Some("hello wörld"));
    }

    #[test]
    fn names() {
        let mut p = Packet::new(ty::HELLO);
        p.set_name("DESK-1");
        assert_eq!(p.name(), "DESK-1");
        assert_eq!(p.size(), BIG);
        assert_eq!(Packet::new(ty::MOUSE).size(), SMALL);
        assert!(is_big(ty::MATRIX | 4));
    }
}
