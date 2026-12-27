use crate::view::Clip;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tiny_skia::{IntSize, Pixmap};
use windows::core::HSTRING;
use windows::Win32::Foundation::{HWND, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// A free name such as "2026-12-26 19-20-11.mp4".
pub fn new_path(folder: &Path, prefix: &str, ext: &str) -> PathBuf {
    let t = unsafe { GetLocalTime() };
    let stem = format!(
        "{prefix}{}{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        if prefix.is_empty() { "" } else { " " },
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let mut p = folder.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = folder.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    p
}

/// The newest videos and pictures of the folder and of the games' folders in it.
pub fn list(folder: &Path) -> Vec<Clip> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            let name = e.file_name().to_string_lossy().to_string();
            v.extend(inside(&e.path(), Some(name)));
        }
    }
    v.extend(inside(folder, None));
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(200).map(|x| x.1).collect()
}

fn inside(folder: &Path, game: Option<String>) -> Vec<(SystemTime, Clip)> {
    let Ok(dir) = std::fs::read_dir(folder) else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let path = e.path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            if !matches!(ext.as_str(), "mp4" | "mkv" | "png") {
                return None;
            }
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            let name = path.file_name()?.to_string_lossy().to_string();
            Some((m.modified().ok()?, Clip { name, game: game.clone(), path, bytes: m.len(), thumb: None }))
        })
        .collect()
}

/// The picture Explorer shows for the file, `w` x `h` pixels at most.
pub fn thumb(path: &Path, w: i32, h: i32) -> Option<Pixmap> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let bmp = item.GetImage(SIZE { cx: w, cy: h }, SIIGBF_THUMBNAILONLY).ok()?;
        let mut b = BITMAP::default();
        let ok = GetObjectW(bmp, size_of::<BITMAP>() as i32, Some(&mut b as *mut _ as *mut _)) != 0;
        let (bw, bh) = (b.bmWidth.max(1), b.bmHeight.abs().max(1));
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bw,
            biHeight: -bh,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut px = vec![0u8; (bw * bh * 4) as usize];
        let dc = GetDC(None);
        let n = GetDIBits(dc, bmp, 0, bh as u32, Some(px.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(bmp);
        if !ok || n == 0 {
            return None;
        }
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        Pixmap::from_vec(px, IntSize::from_wh(bw as u32, bh as u32)?)
    }
}

/// Opens the folder with the file selected.
pub fn reveal(path: &Path) {
    unsafe {
        let id = ILCreateFromPathW(&HSTRING::from(path.as_os_str()));
        if !id.is_null() {
            let _ = SHOpenFolderAndSelectItems(id, None, 0);
            ILFree(Some(id));
        }
    }
}

pub fn open(path: &Path) {
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), &HSTRING::from(path.as_os_str()), None, None, SW_SHOWNORMAL);
    }
}

/// Lets a file be chosen; `kinds` is a list such as "*.mp4;*.mov".
pub fn choose_file(hwnd: HWND, now: &Path, name: &str, kinds: &str) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
        let (name, kinds) = (HSTRING::from(name), HSTRING::from(kinds));
        d.SetFileTypes(&[COMDLG_FILTERSPEC { pszName: windows::core::PCWSTR(name.as_ptr()), pszSpec: windows::core::PCWSTR(kinds.as_ptr()) }]).ok()?;
        if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(now.as_os_str()), None) {
            let _ = d.SetDefaultFolder(&i);
        }
        d.Show(hwnd).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// To the recycle bin. Windows asks first if the disk has none.
pub fn recycle(hwnd: HWND, path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = path.as_os_str().encode_wide().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

pub fn choose_folder(hwnd: HWND, now: &Path) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        d.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        if let Ok(i) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(now.as_os_str()), None) {
            let _ = d.SetFolder(&i);
        }
        d.Show(hwnd).ok()?;
        let p = d.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}
