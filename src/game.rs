//! Which game is on the screen, for the name of its folder.

use crate::settings::data_dir;
use std::path::Path;
use windows::core::{w, HSTRING, PWSTR};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT, CloseHandle};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Folders in which stores keep their games: the next one is named after the game.
const STORES: [&str; 8] = [
    "\\steamapps\\common\\",
    "\\epic games\\",
    "\\xboxgames\\",
    "\\gog galaxy\\games\\",
    "\\gog games\\",
    "\\ubisoft game launcher\\games\\",
    "\\ea games\\",
    "\\riot games\\",
];

/// Programs that fill the screen and are no games.
const OTHERS: [&str; 34] = [
    "explorer", "bobina", "chrome", "msedge", "firefox", "opera", "brave", "vivaldi", "browser", "zen", "arc", "telegram", "discord",
    "vlc", "mpc-hc64", "mpc-be64", "potplayermini64", "mpv", "wmplayer", "microsoft.media.player", "applicationframehost", "code",
    "devenv", "idea64", "obs64", "steam", "steamwebhelper", "epicgameslauncher", "powerpnt", "photos", "windowsterminal", "sharex",
    "spotify", "claude",
];

/// Programs that run a game under a name of their own.
const RUNNERS: [(&str, &str); 6] = [
    ("vodka", "Grand Theft Auto VI"),
    ("vodka-continued", "Grand Theft Auto VI"),
    ("vodka-native", "Grand Theft Auto VI"),
    ("hustler", "Grand Theft Auto VI"),
    ("larp", "Grand Theft Auto VI"),
    ("kalinka", "Grand Theft Auto VI"),
];

/// Names that belong to the engine and not to the game.
const ENGINES: [&str; 8] = ["unreal", "unity", "bootstrappackagedgame", "windows", "openjdk", "java", "electron", "godot"];

/// The game in front. If our own window is in front, the one right behind it.
pub fn current() -> Option<String> {
    unsafe {
        let front = GetForegroundWindow();
        let mut found = Behind { hwnd: front, own: pid(front) == GetCurrentProcessId() };
        if found.own {
            found.hwnd = HWND::default();
            let _ = EnumWindows(Some(behind), LPARAM(&mut found as *mut _ as isize));
        }
        name(found.hwnd)
    }
}

struct Behind {
    hwnd: HWND,
    own: bool,
}

unsafe fn pid(h: HWND) -> u32 {
    let mut p = 0;
    GetWindowThreadProcessId(h, Some(&mut p));
    p
}

unsafe extern "system" fn behind(h: HWND, l: LPARAM) -> BOOL {
    let mut hidden = 0u32;
    let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut hidden as *mut _ as _, 4);
    let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
    if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() || hidden != 0 || ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0) != 0 || pid(h) == GetCurrentProcessId() {
        return true.into();
    }
    (*(l.0 as *mut Behind)).hwnd = h;
    false.into()
}

unsafe fn name(h: HWND) -> Option<String> {
    if h.is_invalid() {
        return None;
    }
    let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid(h)).ok()?;
    let (mut buf, mut n) = ([0u16; 1024], 1024u32);
    let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
    let _ = CloseHandle(p);
    r.ok()?;
    let path = String::from_utf16_lossy(&buf[..n as usize]);
    let mut t = [0u16; 256];
    let n = GetWindowTextW(h, &mut t) as usize;
    let (name, sure) = choose(&path, &product(&path), &String::from_utf16_lossy(&t[..n]), fills(h))?;
    Some(if sure { name } else { remembered(&data_dir().join("games.json"), &path, name) })
}

/// The title of a window may change, with every level or even every second. A game keeps the name it had first.
fn remembered(list: &Path, path: &str, name: String) -> String {
    use std::collections::BTreeMap;
    let mut all: BTreeMap<String, String> =
        std::fs::read(list).ok().and_then(|v| serde_json::from_slice(&v).ok()).unwrap_or_default();
    if let Some(n) = all.get(path) {
        return n.clone();
    }
    all.insert(path.to_string(), name.clone());
    if let Ok(v) = serde_json::to_vec_pretty(&all) {
        let _ = std::fs::write(list, v);
    }
    name
}

unsafe fn fills(h: HWND) -> bool {
    let mut r = RECT::default();
    let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = GetWindowRect(h, &mut r);
    let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
    let s = m.rcMonitor;
    r.left <= s.left && r.top <= s.top && r.right >= s.right && r.bottom >= s.bottom
}

/// The product name from the properties of the file.
unsafe fn product(path: &str) -> String {
    let f = HSTRING::from(path);
    let n = GetFileVersionInfoSizeW(&f, None);
    let mut d = vec![0u8; n as usize];
    if n == 0 || GetFileVersionInfoW(&f, 0, n, d.as_mut_ptr() as _).is_err() {
        return String::new();
    }
    let (mut p, mut len) = (std::ptr::null_mut(), 0u32);
    if !VerQueryValueW(d.as_ptr() as _, w!("\\VarFileInfo\\Translation"), &mut p, &mut len).as_bool() || len < 4 {
        return String::new();
    }
    let lang = *(p as *const [u16; 2]);
    let key = HSTRING::from(format!("\\StringFileInfo\\{:04x}{:04x}\\ProductName", lang[0], lang[1]));
    if !VerQueryValueW(d.as_ptr() as _, &key, &mut p, &mut len).as_bool() || len == 0 {
        return String::new();
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p as *const u16, len as usize))
}

/// The name of the game and whether it stays the same as long as the game is where it is.
fn choose(path: &str, product: &str, title: &str, fills: bool) -> Option<(String, bool)> {
    let low = path.to_lowercase();
    let stem = Path::new(&low.replace('\\', "/")).file_stem()?.to_str()?.to_string();
    if OTHERS.contains(&stem.as_str()) {
        return None;
    }
    if let Some(r) = RUNNERS.iter().find(|r| r.0 == stem) {
        return Some((r.1.into(), true));
    }
    let store = STORES.iter().find_map(|s| {
        let at = low.find(s)? + s.len();
        // The same letters in lower case may take another number of bytes.
        let rest = path.get(at..).filter(|_| low.len() == path.len())?;
        rest.split_once('\\').map(|r| r.0.to_string())
    });
    if store.is_none() && !fills {
        return None;
    }
    if title.starts_with("Minecraft") {
        return Some(("Minecraft".into(), true));
    }
    let engine = |s: &str| ENGINES.iter().any(|e| s.to_lowercase().contains(e));
    [store.unwrap_or_default(), product.to_string(), still(title), path.rsplit('\\').next()?.trim_end_matches(".exe").to_string()]
        .iter()
        .map(|s| clean(s))
        .enumerate()
        .find(|(_, s)| s.chars().count() > 1 && !engine(s))
        .map(|(n, s)| (s, n != 2))
}

/// A title without the parts that count something, such as "120 fps".
fn still(title: &str) -> String {
    let counts = |s: &str| {
        let s = s.to_lowercase();
        let unit = |w: &str| matches!(w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ','), "fps" | "ms" | "frame" | "frames" | "%" | "mb" | "gb");
        s.contains(|c: char| c.is_ascii_digit()) && s.split_whitespace().any(unit)
    };
    title.split(['|', '[', ']', '(', ')']).filter(|p| !p.trim().is_empty() && !counts(p)).map(str::trim).collect::<Vec<_>>().join(" ")
}

/// What Windows accepts as the name of a folder.
fn clean(s: &str) -> String {
    let s: String = s
        .chars()
        .filter(|c| !matches!(c, '™' | '®' | '©' | '\0'))
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { ' ' } else { c })
        .collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.chars().take(60).collect::<String>().trim_end_matches(['.', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_told_from_programs() {
        let c = |p: &str, n: &str, t: &str, f: bool| choose(p, n, t, f).map(|r| r.0);
        assert_eq!(c(r"D:\Games\VODKA\vodka.exe", "", "Americas | VODKA | 29 fps | 34.7 ms | frame 10033", true).unwrap(), "Grand Theft Auto VI");
        assert_eq!(c(r"D:\Games\X\x.exe", "", "Star Trail | 120 fps (8.3 ms)", true).unwrap(), "Star Trail");
        assert_eq!(c(r"D:\SteamLibrary\steamapps\common\Among Us\Among Us.exe", "", "Among Us", false).unwrap(), "Among Us");
        assert_eq!(c(r"D:\Games\GTA\GTA6.exe", "Grand Theft Auto VI™", "", true).unwrap(), "Grand Theft Auto VI");
        assert_eq!(c(r"D:\Games\X\X-Win64-Shipping.exe", "BootstrapPackagedGame", "Star: Trail", true).unwrap(), "Star Trail");
        assert_eq!(c(r"C:\j\bin\javaw.exe", "OpenJDK Platform", "Minecraft 1.21.4", true).unwrap(), "Minecraft");
        assert_eq!(c(r"C:\x\vivaldi.exe", "Vivaldi", "YouTube", true), None);
        assert_eq!(c(r"C:\x\notepad.exe", "Notepad", "a", false), None);
    }

    #[test]
    fn a_game_keeps_its_first_name() {
        let f = std::env::temp_dir().join(format!("bobina-games-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&f);
        assert_eq!(remembered(&f, "a.exe", "Level 1".into()), "Level 1");
        assert_eq!(remembered(&f, "a.exe", "Level 2".into()), "Level 1");
        assert_eq!(remembered(&f, "b.exe", "Other".into()), "Other");
        let _ = std::fs::remove_file(&f);
        assert!(choose(r"D:\Games\X\x.exe", "Product", "Level 1", true).unwrap().1);
        assert!(!choose(r"D:\Games\X\x.exe", "", "Level 1", true).unwrap().1);
    }

    #[test]
    fn folder_names_are_safe() {
        assert_eq!(clean("  A/B: \"C\"?  D... "), "A B C D");
        assert_eq!(clean("Ведьмак 3"), "Ведьмак 3");
    }
}
