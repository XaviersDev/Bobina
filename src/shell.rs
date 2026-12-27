//! Tray icon, start with Windows, notification sounds.

use crate::text::Texts;
use std::sync::OnceLock;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_TRAY: u32 = WM_APP + 10;
pub const M_OPEN: usize = 1;
pub const M_RECORD: usize = 2;
pub const M_EXIT: usize = 3;
pub const M_UPDATE: usize = 4;

pub struct Tray(HWND, HICON);

impl Tray {
    pub fn new(hwnd: HWND, icon: HICON) -> Self {
        let t = Self(hwnd, icon);
        t.show();
        t
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.0,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: self.1,
            ..Default::default()
        };
        for (a, b) in d.szTip.iter_mut().zip("Bobina".encode_utf16()) {
            *a = b;
        }
        d
    }

    /// Also called when the taskbar comes back after a crash of Explorer.
    pub fn show(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &self.data());
        }
    }

    pub fn menu(&self, t: &Texts, recording: bool, fresh: Option<String>) {
        unsafe {
            let Ok(m) = CreatePopupMenu() else { return };
            let _ = AppendMenuW(m, MF_STRING, M_OPEN, &HSTRING::from(t.open));
            let _ = AppendMenuW(m, MF_STRING, M_RECORD, &HSTRING::from(if recording { t.stop } else { t.record }));
            if let Some(v) = fresh.filter(|_| !recording) {
                let _ = AppendMenuW(m, MF_STRING, M_UPDATE, &HSTRING::from(format!("{} {v}", t.update)));
            }
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(m, MF_STRING, M_EXIT, &HSTRING::from(t.exit));
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(self.0);
            let _ = TrackPopupMenu(m, TPM_BOTTOMALIGN | TPM_RIGHTBUTTON, p.x, p.y, 0, self.0, None);
            let _ = DestroyMenu(m);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }
}

pub fn autostart(on: bool) {
    let path = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, path, 0, KEY_SET_VALUE, &mut k).is_err() {
            return;
        }
        match std::env::current_exe() {
            Ok(exe) if on => {
                let v: Vec<u8> = format!("\"{}\" --tray\0", exe.display()).encode_utf16().flat_map(u16::to_le_bytes).collect();
                let _ = RegSetValueExW(k, w!("Bobina"), 0, REG_SZ, Some(&v));
            }
            _ => {
                let _ = RegDeleteValueW(k, w!("Bobina"));
            }
        }
        let _ = RegCloseKey(k);
    }
}

#[derive(Clone, Copy)]
pub enum Beep {
    Start,
    Stop,
    Done,
}

/// Two short soft tones, made here instead of shipping sound files.
pub fn beep(b: Beep) {
    static WAVES: OnceLock<[Vec<u8>; 3]> = OnceLock::new();
    let w = WAVES.get_or_init(|| [wave(&[523.0, 784.0]), wave(&[784.0, 523.0]), wave(&[880.0])]);
    unsafe {
        let _ = PlaySoundW(PCWSTR(w[b as usize].as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

fn wave(tones: &[f32]) -> Vec<u8> {
    const R: u32 = 44_100;
    let one = R as usize * 75 / 1000;
    let n = one * tones.len();
    let mut v = Vec::with_capacity(44 + n * 2);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + n as u32 * 2).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&[1, 0, 1, 0]);
    v.extend_from_slice(&R.to_le_bytes());
    v.extend_from_slice(&(R * 2).to_le_bytes());
    v.extend_from_slice(&[2, 0, 16, 0]);
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(n as u32 * 2).to_le_bytes());
    for f in tones {
        for i in 0..one {
            let t = i as f32 / one as f32;
            let env = (t * 12.0).min(1.0) * (1.0 - t).powi(2);
            let s = (i as f32 / R as f32 * f * std::f32::consts::TAU).sin() * env * 0.16;
            v.extend_from_slice(&((s * 32767.0) as i16).to_le_bytes());
        }
    }
    v
}

/// Text that was copied somewhere.
pub fn pasted() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
    unsafe {
        OpenClipboard(None).ok()?;
        // 13 is text in UTF-16.
        let s = GetClipboardData(13).ok().and_then(|h| {
            let h = HGLOBAL(h.0);
            let p = GlobalLock(h) as *const u16;
            let s = (!p.is_null()).then(|| windows::core::PCWSTR(p).to_string().ok()).flatten();
            let _ = GlobalUnlock(h);
            s
        });
        let _ = CloseClipboard();
        s.map(|s| s.replace('\r', "").chars().take(2000).collect())
    }
}
