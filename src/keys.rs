//! Shortcuts as text ("Alt+F9") and as Windows wants them.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

const NAMED: [(&str, u16); 29] = [
    ("Space", 0x20),
    ("Enter", 0x0D),
    ("Tab", 0x09),
    ("Esc", 0x1B),
    ("Backspace", 0x08),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PgUp", 0x21),
    ("PgDn", 0x22),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("Pause", 0x13),
    ("PrtSc", 0x2C),
    ("ScrLk", 0x91),
    ("Num*", 0x6A),
    // No plus sign in the name: it separates the keys.
    ("NumPlus", 0x6B),
    ("Num-", 0x6D),
    ("Num.", 0x6E),
    ("Num/", 0x6F),
    ("`", 0xC0),
    ("-", 0xBD),
    ("=", 0xBB),
    ("[", 0xDB),
    ("]", 0xDD),
    ("\\", 0xDC),
];

pub fn name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x60..=0x69 => Some(format!("Num{}", vk - 0x60)),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => NAMED.iter().find(|k| k.1 == vk).map(|k| k.0.to_string()),
    }
}

pub fn parse(s: &str) -> Option<(HOT_KEY_MODIFIERS, u16)> {
    let mut m = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in s.split('+') {
        match part.trim() {
            "Ctrl" => m |= MOD_CONTROL,
            "Alt" => m |= MOD_ALT,
            "Shift" => m |= MOD_SHIFT,
            "Win" => m |= MOD_WIN,
            p => key = Some((1..=0xFEu16).find(|vk| name(*vk).is_some_and(|n| n.eq_ignore_ascii_case(p)))?),
        }
    }
    key.map(|k| (m, k))
}

/// The shortcut for a key pressed right now, with the modifiers that are held.
pub fn pressed(vk: u16) -> Option<String> {
    let key = name(vk)?;
    let held = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let mods = [
        ("Ctrl", held(VK_CONTROL)),
        ("Alt", held(VK_MENU)),
        ("Shift", held(VK_SHIFT)),
        ("Win", held(VK_LWIN) || held(VK_RWIN)),
    ];
    // A plain letter would be taken away from every other program.
    let alone = matches!(vk, 0x70..=0x87 | 0x13 | 0x2C | 0x2D | 0x91 | 0x60..=0x6F);
    if !alone && !mods[0].1 && !mods[1].1 && !mods[3].1 {
        return None;
    }
    let mut v: Vec<&str> = mods.iter().filter(|m| m.1).map(|m| m.0).collect();
    v.push(&key);
    Some(v.join("+"))
}

pub fn register(hwnd: HWND, id: i32, s: &str) -> bool {
    let Some((m, k)) = parse(s) else { return false };
    unsafe { RegisterHotKey(hwnd, id, m | MOD_NOREPEAT, k as u32).is_ok() }
}

/// A shortcut with Alt or Win looks to the program in front like a lone press of that key, and it
/// opens its menu. A key without a meaning in between prevents that.
pub fn quiet() {
    let key = |up| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0xE8), dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() }, ..Default::default() },
        },
    };
    unsafe {
        SendInput(&[key(false), key(true)], size_of::<INPUT>() as i32);
    }
}

pub fn unregister(hwnd: HWND, id: i32) {
    unsafe {
        let _ = UnregisterHotKey(hwnd, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Keys;
    use crate::view::KeyId;

    #[test]
    fn every_name_reads_back() {
        for vk in 1..=0xFEu16 {
            if let Some(n) = name(vk) {
                assert_eq!(parse(&format!("Ctrl+{n}")), Some((MOD_CONTROL, vk)), "{n}");
            }
        }
        assert_eq!(parse("Alt+Nonsense"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn the_defaults_are_valid_and_differ() {
        let k = Keys::default();
        let all: Vec<_> = KeyId::ALL.iter().map(|i| parse(k.get(*i)).unwrap()).collect();
        for (n, a) in all.iter().enumerate() {
            assert!(!all[..n].contains(a));
        }
    }
}
