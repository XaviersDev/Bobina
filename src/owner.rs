//! Which program holds a shortcut, and how to make it let go.
//!
//! Windows does not tell who registered a hot key. The known ways to find out load a DLL into every
//! running program, which anti-cheats and antiviruses dislike, so only what programs write down about
//! their own shortcuts is used here.

use crate::keys;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const SHADOWPLAY: PCWSTR = w!("Software\\NVIDIA Corporation\\Global\\ShadowPlay\\NVSPCAPS");
const AMD: PCWSTR = w!("Software\\AMD\\DVR");

type Combo = (u32, u16);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Owner {
    Nvidia,
    Amd,
}

impl Owner {
    pub fn name(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA Overlay",
            Self::Amd => "AMD Software",
        }
    }
    /// Whether `disable` knows what to do.
    pub fn can_disable(self) -> bool {
        self == Self::Nvidia
    }
}

/// Who holds one of these shortcuts, if that is known.
pub fn find(taken: &[&str]) -> Option<Owner> {
    let want: Vec<Combo> = taken.iter().filter_map(|s| keys::parse(s)).map(|(m, k)| (m.0, k)).collect();
    if want.is_empty() {
        return None;
    }
    let procs = processes();
    let holds = |v: Vec<Combo>| v.iter().any(|c| want.contains(c));
    if server(&procs).is_some() && holds(nvidia_combos(&values(HKEY_CURRENT_USER, SHADOWPLAY))) {
        return Some(Owner::Nvidia);
    }
    if procs.iter().any(|p| matches!(p.name.as_str(), "radeonsoftware.exe" | "amdrsserv.exe"))
        && [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].iter().any(|r| holds(amd_combos(&values(*r, AMD))))
    {
        return Some(Owner::Amd);
    }
    None
}

/// Turns NVIDIA's overlay off the way NVIDIA App does: its host is asked to close, and the two
/// switches in the registry of this user keep it off after a restart. It is turned on again in
/// NVIDIA App. Takes up to ten seconds.
pub fn disable_nvidia() -> bool {
    let Some(pid) = server(&processes()) else { return false };
    let mut found = (pid, 0u32);
    unsafe {
        let _ = EnumWindows(Some(ask_to_close), LPARAM(&mut found as *mut _ as isize));
    }
    tracing::info!("NVIDIA overlay: host {pid}, {} windows asked to close", found.1);
    let from = Instant::now();
    while processes().iter().any(|p| p.pid == pid) {
        if found.1 == 0 || from.elapsed() > Duration::from_secs(10) {
            tracing::warn!("NVIDIA overlay: the host is still running");
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // After the host: it saves its own values when it closes.
    for name in [w!("IsShadowPlayEnabled"), w!("IsShadowPlayEnabledUser")] {
        let off = 0u32;
        let r = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, SHADOWPLAY, name, REG_BINARY.0, Some(&off as *const u32 as _), 4) };
        if r != ERROR_SUCCESS {
            tracing::warn!("NVIDIA overlay: {r:?}");
        }
    }
    tracing::info!("NVIDIA overlay: off after {} ms", from.elapsed().as_millis());
    true
}

/// NVIDIA App, to turn the overlay off by hand if it does not listen.
pub fn nvidia_app() -> Option<PathBuf> {
    let v = values(HKEY_LOCAL_MACHINE, w!("Software\\NVIDIA Corporation\\Global\\NvApp"));
    let p = PathBuf::from(text(v.get("FullPath")?));
    p.is_file().then_some(p)
}

struct Process {
    pid: u32,
    parent: u32,
    name: String,
}

fn processes() -> Vec<Process> {
    let mut v = Vec::new();
    unsafe {
        let Ok(s) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return v };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(s, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            v.push(Process {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
                name: String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase(),
            });
            ok = Process32NextW(s, &mut e).is_ok();
        }
        let _ = CloseHandle(s);
    }
    v
}

/// The process that runs NVIDIA's overlay and holds its shortcuts. The overlay itself is only the
/// picture: ended alone, it is started again within two seconds.
fn server(procs: &[Process]) -> Option<u32> {
    let overlay = |p: &&Process| matches!(p.name.as_str(), "nvidia overlay.exe" | "nvidia share.exe");
    procs
        .iter()
        .filter(overlay)
        .find_map(|o| procs.iter().find(|p| p.pid == o.parent && p.name == "nvcontainer.exe"))
        .map(|p| p.pid)
}

unsafe extern "system" fn ask_to_close(h: HWND, l: LPARAM) -> BOOL {
    let (pid, n) = &mut *(l.0 as *mut (u32, u32));
    let mut owner = 0;
    GetWindowThreadProcessId(h, Some(&mut owner));
    if owner == *pid {
        let mut c = [0u16; 64];
        let len = GetClassNameW(h, &mut c) as usize;
        if String::from_utf16_lossy(&c[..len]).starts_with("NvContainerWindowClass")
            && PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok()
        {
            *n += 1;
        }
    }
    true.into()
}

type Values = HashMap<String, Vec<u8>>;

fn values(root: HKEY, path: PCWSTR) -> Values {
    let mut out = Values::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(root, &HSTRING::from_wide(path.as_wide()).unwrap_or_default(), 0, KEY_READ, &mut k) != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            let (mut name, mut nl) = ([0u16; 512], 512u32);
            let (mut data, mut dl) = ([0u8; 2048], 2048u32);
            match RegEnumValueW(k, i, PWSTR(name.as_mut_ptr()), &mut nl, None, None, Some(data.as_mut_ptr()), Some(&mut dl)) {
                ERROR_SUCCESS => {
                    out.insert(String::from_utf16_lossy(&name[..nl as usize]), data[..dl as usize].to_vec());
                }
                // Too long to be a shortcut.
                ERROR_MORE_DATA => {}
                _ => break,
            }
        }
        let _ = RegCloseKey(k);
    }
    out
}

fn text(v: &[u8]) -> String {
    let w: Vec<u16> = v.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&w)
}

/// `RecordHKeyCount` = 2, `RecordHKey0` = Alt, `RecordHKey1` = F9.
fn nvidia_combos(v: &Values) -> Vec<Combo> {
    let num = |k: &str| v.get(k).and_then(|b| b.first_chunk::<4>()).map(|b| u32::from_le_bytes(*b));
    let names = v.keys().filter_map(|k| k.strip_suffix("Count")).filter(|k| k.contains("HKey"));
    names
        .filter_map(|name| {
            let (mut mods, mut key) = (0, None);
            for i in 0..num(&format!("{name}Count"))?.min(5) {
                match num(&format!("{name}{i}"))? {
                    0x10 => mods |= MOD_SHIFT.0,
                    0x11 => mods |= MOD_CONTROL.0,
                    0x12 => mods |= MOD_ALT.0,
                    0x5B | 0x5C => mods |= MOD_WIN.0,
                    k => key = Some(k as u16),
                }
            }
            Some((mods, key?))
        })
        .collect()
}

/// `ToggleRsHotkey` = "Alt,R".
fn amd_combos(v: &Values) -> Vec<Combo> {
    v.iter()
        .filter(|(k, _)| k.ends_with("Hotkey"))
        .filter_map(|(_, b)| keys::parse(&text(b).replace(',', "+")))
        .map(|(m, k)| (m.0, k))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u8> {
        s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn nvidia_shortcuts_are_read() {
        let list = [
            ("GFEOverlayHKeyV2Count", 2),
            ("GFEOverlayHKeyV20", 0x12),
            ("GFEOverlayHKeyV21", 0x5A),
            ("IRToggleHKeyCount", 3),
            ("IRToggleHKey0", 0x12),
            ("IRToggleHKey1", 0x10),
            ("IRToggleHKey2", 0x79),
            ("CustomOverlayBHKeyCount", 0),
            ("BrokenHKeyCount", 2),
            ("RecordingFPS", 60),
        ];
        let v: Values = list.iter().map(|(k, n)| (k.to_string(), u32::to_le_bytes(*n).to_vec())).collect();
        let mut got = nvidia_combos(&v);
        got.sort();
        let mut want: Vec<Combo> =
            ["Alt+Z", "Alt+Shift+F10"].iter().map(|s| keys::parse(s).unwrap()).map(|(m, k)| (m.0, k)).collect();
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn amd_shortcuts_are_read() {
        let v: Values = [("ToggleRsHotkey", "Alt,Z"), ("TakeScreenshotHotkey", "None"), ("SaveDir", "Alt,X")]
            .iter()
            .map(|(k, s)| (k.to_string(), wide(s)))
            .collect();
        assert_eq!(amd_combos(&v), vec![(MOD_ALT.0, 0x5A)]);
    }

    #[test]
    fn the_host_is_the_parent_of_the_overlay() {
        let p = |pid, parent, name: &str| Process { pid, parent, name: name.into() };
        let mut v = vec![p(1, 0, "nvcontainer.exe"), p(2, 1, "nvcontainer.exe"), p(4, 3, "nvidia overlay.exe"), p(3, 2, "nvidia overlay.exe")];
        assert_eq!(server(&v), Some(2));
        v.truncate(2);
        assert_eq!(server(&v), None);
    }

    #[test]
    fn nothing_is_named_without_a_reason() {
        assert_eq!(find(&[]), None);
        assert_eq!(find(&["Ctrl+Alt+Shift+F23"]), None);
    }
}
