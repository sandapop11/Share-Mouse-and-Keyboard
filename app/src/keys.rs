//! Windows virtual-key codes (used between computers) and Mac key codes.
//!
//! Mac codes name a position on the keyboard, Windows codes mostly the character on it,
//! so this table is right for US-style layouts.

/// (Windows code, Mac code). For a lookup in either direction the first match counts.
const KEYS: &[(i32, u16)] = &[
    // Letters
    (0x41, 0), (0x42, 11), (0x43, 8), (0x44, 2), (0x45, 14), (0x46, 3), (0x47, 5), (0x48, 4), (0x49, 34),
    (0x4A, 38), (0x4B, 40), (0x4C, 37), (0x4D, 46), (0x4E, 45), (0x4F, 31), (0x50, 35), (0x51, 12), (0x52, 15),
    (0x53, 1), (0x54, 17), (0x55, 32), (0x56, 9), (0x57, 13), (0x58, 7), (0x59, 16), (0x5A, 6),
    // Digits
    (0x30, 29), (0x31, 18), (0x32, 19), (0x33, 20), (0x34, 21), (0x35, 23), (0x36, 22), (0x37, 26), (0x38, 28),
    (0x39, 25),
    // Punctuation: ; = , - . / ` [ \ ] ' and the extra key on ISO keyboards
    (0xBA, 41), (0xBB, 24), (0xBC, 43), (0xBD, 27), (0xBE, 47), (0xBF, 44), (0xC0, 50), (0xDB, 33), (0xDC, 42),
    (0xDD, 30), (0xDE, 39), (0xE2, 10),
    // Return, Tab, Space, Backspace, Esc
    (0x0D, 36), (0x09, 48), (0x20, 49), (0x08, 51), (0x1B, 53),
    // Modifiers: Shift, Ctrl, Alt/Option, Win/Command, Caps Lock
    (0xA0, 56), (0xA1, 60), (0xA2, 59), (0xA3, 62), (0xA4, 58), (0xA5, 61), (0x5B, 55), (0x5C, 54), (0x14, 57),
    (0x10, 56), (0x11, 59), (0x12, 58),
    // Left, Up, Right, Down, PgUp, PgDn, End, Home, Insert/Help, Delete
    (0x25, 123), (0x26, 126), (0x27, 124), (0x28, 125), (0x21, 116), (0x22, 121), (0x23, 119), (0x24, 115),
    (0x2D, 114), (0x2E, 117),
    // F1 to F12
    (0x70, 122), (0x71, 120), (0x72, 99), (0x73, 118), (0x74, 96), (0x75, 97), (0x76, 98), (0x77, 100), (0x78, 101),
    (0x79, 109), (0x7A, 103), (0x7B, 111),
    // Print Screen, Scroll Lock, Pause sit where a Mac has F13, F14, F15
    (0x2C, 105), (0x91, 107), (0x13, 113),
    (0x7C, 105), (0x7D, 107), (0x7E, 113), (0x7F, 106), (0x80, 64), (0x81, 79), (0x82, 80), (0x83, 90),
    // Number pad: 0 to 9, * + - . /, Num Lock/Clear
    (0x60, 82), (0x61, 83), (0x62, 84), (0x63, 85), (0x64, 86), (0x65, 87), (0x66, 88), (0x67, 89), (0x68, 91),
    (0x69, 92), (0x6A, 67), (0x6B, 69), (0x6D, 78), (0x6E, 65), (0x6F, 75), (0x90, 71),
    // Menu key, mute, volume down, volume up
    (0x5D, 110), (0xAD, 74), (0xAE, 73), (0xAF, 72),
];

const MAC_KEYPAD_ENTER: u16 = 76;
const VK_RETURN: i32 = 0x0D;

pub fn to_mac(vk: i32, extended: bool) -> Option<u16> {
    if vk == VK_RETURN && extended {
        return Some(MAC_KEYPAD_ENTER);
    }
    KEYS.iter().find(|k| k.0 == vk).map(|k| k.1)
}

/// The Windows code and whether Windows calls the key "extended".
pub fn from_mac(code: u16) -> Option<(i32, bool)> {
    if code == MAC_KEYPAD_ENTER {
        return Some((VK_RETURN, true));
    }
    let vk = KEYS.iter().find(|k| k.1 == code)?.0;
    Some((vk, is_extended(vk)))
}

pub fn is_extended(vk: i32) -> bool {
    matches!(vk, 0x21..=0x28 | 0x2C..=0x2E | 0x5B..=0x5D | 0x6F | 0x90 | 0xA3 | 0xA5 | 0xAD..=0xAF)
}

/// Ctrl and Win/Command trade places, so Ctrl+C on Windows is Command+C on a Mac.
pub fn swap_ctrl_command(vk: i32) -> i32 {
    match vk {
        0xA2 | 0x11 => 0x5B,
        0xA3 => 0x5C,
        0x5B => 0xA2,
        0x5C => 0xA3,
        _ => vk,
    }
}

/// Event flag a held Mac modifier key sets: the general bit and the one for its side.
pub fn mac_modifier_flags(code: u16) -> u64 {
    match code {
        56 => 0x2_0000 | 0x2,
        60 => 0x2_0000 | 0x4,
        59 => 0x4_0000 | 0x1,
        62 => 0x4_0000 | 0x2000,
        58 => 0x8_0000 | 0x20,
        61 => 0x8_0000 | 0x40,
        55 => 0x10_0000 | 0x8,
        54 => 0x10_0000 | 0x10,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_survive_the_trip_through_a_mac() {
        // Left out: codes that share a Mac key with the one listed first.
        let doubles = [0x10, 0x11, 0x12, 0x7C, 0x7D, 0x7E];
        for &(vk, _) in KEYS.iter().filter(|k| !doubles.contains(&k.0)) {
            let mac = to_mac(vk, is_extended(vk)).unwrap();
            assert_eq!(from_mac(mac), Some((vk, is_extended(vk))), "{vk:#x}");
        }
        assert_eq!(to_mac(VK_RETURN, true), Some(MAC_KEYPAD_ENTER));
        assert_eq!(from_mac(MAC_KEYPAD_ENTER), Some((VK_RETURN, true)));
    }

    #[test]
    fn no_windows_code_is_listed_twice() {
        for (i, k) in KEYS.iter().enumerate() {
            assert!(!KEYS[..i].iter().any(|o| o.0 == k.0), "{:#x}", k.0);
        }
    }

    #[test]
    fn swapping_twice_changes_nothing() {
        for vk in [0xA2, 0xA3, 0x5B, 0x5C, 0xA4, 0x43] {
            assert_eq!(swap_ctrl_command(swap_ctrl_command(vk)), vk);
        }
        assert_eq!(to_mac(swap_ctrl_command(0xA2), false), Some(55), "Ctrl becomes Command");
    }
}
