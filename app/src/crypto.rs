//! Stream encryption and the packet "magic" number (see MECHANICS.md, Encryption).

use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::Aes256;
use hmac::{Hmac, Mac};
use sha1::Sha1;
use sha2::{Digest, Sha256};

/// ulong.MaxValue as text: salt source and IV source.
pub const INITIAL_IV: &str = "18446744073709551615";
pub const PBKDF2_ROUNDS: u32 = 50_000;
pub const MAGIC_ROUNDS: u32 = 50_000;

/// 32-byte AES key: PBKDF2-HMAC-SHA1(key UTF-8, UTF-16LE(INITIAL_IV), 50000).
pub fn derive_key(key: &str) -> [u8; 32] {
    let salt: Vec<u8> = INITIAL_IV.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let mut out = [0u8; 32];
    pbkdf2_sha1(key.as_bytes(), &salt, PBKDF2_ROUNDS, &mut out);
    out
}

/// Fixed IV: first 16 characters of INITIAL_IV as ASCII.
pub fn iv() -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv.copy_from_slice(&INITIAL_IV.as_bytes()[..16]);
    iv
}

fn pbkdf2_sha1(password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) {
    type H = Hmac<Sha1>;
    for (block_index, chunk) in out.chunks_mut(20).enumerate() {
        let mut mac = <H as Mac>::new_from_slice(password).expect("hmac key");
        mac.update(salt);
        mac.update(&(block_index as u32 + 1).to_be_bytes());
        let mut u = mac.finalize().into_bytes();
        let mut t = u;
        for _ in 1..rounds {
            let mut mac = <H as Mac>::new_from_slice(password).expect("hmac key");
            mac.update(&u);
            u = mac.finalize().into_bytes();
            for (a, b) in t.iter_mut().zip(u.iter()) {
                *a ^= b;
            }
        }
        chunk.copy_from_slice(&t[..chunk.len()]);
    }
}

/// Get24BitHash: key chars as bytes in a 32-byte buffer, SHA256, then 50000 more rounds.
pub fn magic(key: &str) -> u32 {
    let mut buf = [0u8; 32];
    for (i, c) in key.chars().take(32).enumerate() {
        buf[i] = c as u32 as u8;
    }
    let mut h: [u8; 32] = Sha256::digest(buf).into();
    for _ in 0..MAGIC_ROUNDS {
        h = Sha256::digest(h).into();
    }
    ((h[0] as u32) << 23) + ((h[1] as u32) << 16) + ((h[31] as u32) << 8) + h[2] as u32
}

/// One direction of a continuous AES-256-CBC stream (whole 16-byte blocks only;
/// every packet is 32 or 64 bytes so nothing is ever left over).
pub struct CbcStream {
    cipher: Aes256,
    prev: [u8; 16],
}

impl CbcStream {
    pub fn new(key: &[u8; 32]) -> Self {
        Self { cipher: Aes256::new(key.into()), prev: iv() }
    }

    pub fn encrypt(&mut self, data: &mut [u8]) {
        debug_assert!(data.len() % 16 == 0);
        for block in data.chunks_mut(16) {
            for (b, p) in block.iter_mut().zip(self.prev.iter()) {
                *b ^= p;
            }
            let ga = aes::Block::from_mut_slice(block);
            self.cipher.encrypt_block(ga);
            self.prev.copy_from_slice(block);
        }
    }

    pub fn decrypt(&mut self, data: &mut [u8]) {
        debug_assert!(data.len() % 16 == 0);
        for block in data.chunks_mut(16) {
            let mut ct = [0u8; 16];
            ct.copy_from_slice(block);
            let ga = aes::Block::from_mut_slice(block);
            self.cipher.decrypt_block(ga);
            for (b, p) in block.iter_mut().zip(self.prev.iter()) {
                *b ^= p;
            }
            self.prev = ct;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbc_round_trip() {
        let k = [7u8; 32];
        let mut e = CbcStream::new(&k);
        let mut d = CbcStream::new(&k);
        let mut a = [1u8; 32];
        let mut b = [2u8; 64];
        e.encrypt(&mut a);
        e.encrypt(&mut b);
        d.decrypt(&mut a);
        d.decrypt(&mut b);
        assert_eq!(a, [1u8; 32]);
        assert_eq!(b, [2u8; 64]);
    }

    #[test]
    fn pbkdf2_known_vector() {
        // RFC 6070 test vector 2: "password"/"salt", 2 rounds.
        let mut out = [0u8; 20];
        pbkdf2_sha1(b"password", b"salt", 2, &mut out);
        assert_eq!(
            out,
            [
                0xea, 0x6c, 0x01, 0x4d, 0xc7, 0x2d, 0x6f, 0x8c, 0xcd, 0x1e, 0xd9, 0x2a, 0xce, 0x1d,
                0x41, 0xf0, 0xd8, 0xde, 0x89, 0x57
            ]
        );
    }
}
