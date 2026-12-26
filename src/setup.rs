//! Puts the program in its place and takes it away again. The installer is the program itself under
//! the name `bobina-setup.exe`. Everything belongs to the user, so no administrator is needed.

use crate::app;
use crate::files;
use crate::gfx::{Canvas, Fonts};
use crate::settings::data_dir;
use crate::shell;
use crate::text::{self, Texts};
use crate::view::{self, SetupAct, SetupData, SETUP_H, SETUP_W};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use tiny_skia::{IntSize, Pixmap};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const NAME: &str = "Bobina";
const EXE: &str = "bobina.exe";
const KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Bobina");
const WM_DONE: u32 = WM_APP + 1;
const T_SPIN: usize = 1;

type Fault = String;

fn text_of<E: std::fmt::Display>(e: E) -> Fault {
    e.to_string()
}

// ---- where things are

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

fn links() -> [Option<PathBuf>; 2] {
    [&FOLDERID_Programs, &FOLDERID_Desktop].map(|id| known(id).map(|d| d.join("Bobina.lnk")))
}

/// The folder it is installed in, if it is.
pub fn place() -> Option<PathBuf> {
    let (mut buf, mut n) = ([0u16; 1024], 2048u32);
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, KEY, w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as _), Some(&mut n)) };
    let len = (n as usize / 2).saturating_sub(1);
    (r.is_ok() && len > 0).then(|| String::from_utf16_lossy(&buf[..len]).into())
}

fn usual() -> PathBuf {
    known(&FOLDERID_LocalAppData).unwrap_or_else(|| data_dir().join("..")).join("Programs").join(NAME)
}

/// The program gets a folder of its own, whatever was chosen.
fn own_folder(p: PathBuf) -> PathBuf {
    if p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(NAME)) { p } else { p.join(NAME) }
}

// ---- the work

/// Asks a running program to finish its recording and go.
pub fn quit() -> bool {
    for _ in 0..150 {
        let Ok(h) = (unsafe { FindWindowW(app::CLASS, None) }) else { return true };
        unsafe {
            let _ = PostMessageW(h, WM_COMMAND, WPARAM(shell::M_EXIT), LPARAM(0));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

fn install(dir: &Path, desktop: bool) -> Result<PathBuf, Fault> {
    let from = std::env::current_exe().map_err(text_of)?;
    if !quit() {
        return Err("the program does not close".into());
    }
    std::fs::create_dir_all(dir).map_err(text_of)?;
    let exe = dir.join(EXE);
    copy(&from, &exe).map_err(text_of)?;
    let [menu, desk] = links();
    if let Some(l) = menu {
        link(&l, &exe).map_err(text_of)?;
    }
    if let Some(l) = desk.filter(|_| desktop) {
        link(&l, &exe).map_err(text_of)?;
    }
    register(dir).map_err(text_of)?;
    Ok(exe)
}

/// Written aside first: the old version stays whole if the disk is full. The process that has just
/// closed its window may hold the file for a moment longer.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    let new = to.with_extension("new");
    std::fs::write(&new, std::fs::read(from)?)?;
    let mut r = Ok(());
    for _ in 0..30 {
        r = std::fs::rename(&new, to);
        if r.is_ok() {
            return r;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = std::fs::remove_file(&new);
    r
}

fn link(at: &Path, exe: &Path) -> windows::core::Result<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe.as_os_str()))?;
        if let Some(d) = exe.parent() {
            l.SetWorkingDirectory(&HSTRING::from(d.as_os_str()))?;
        }
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at.as_os_str()), true)
    }
}

/// The entry in the list of programs of Windows.
fn register(dir: &Path) -> windows::core::Result<()> {
    let exe = dir.join(EXE);
    let size = std::fs::metadata(&exe).map_or(0, |m| m.len() >> 10) as u32;
    let (exe, dir) = (exe.display(), dir.display());
    unsafe {
        let mut k = HKEY::default();
        RegCreateKeyW(HKEY_CURRENT_USER, KEY, &mut k).ok()?;
        let text = |name: PCWSTR, v: String| {
            let v: Vec<u8> = v.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            RegSetValueExW(k, name, 0, REG_SZ, Some(&v)).ok()
        };
        let number = |name: PCWSTR, v: u32| RegSetValueExW(k, name, 0, REG_DWORD, Some(&v.to_le_bytes())).ok();
        let r = text(w!("DisplayName"), NAME.into())
            .and_then(|_| text(w!("DisplayVersion"), env!("CARGO_PKG_VERSION").into()))
            .and_then(|_| text(w!("DisplayIcon"), format!("{exe}")))
            .and_then(|_| text(w!("Publisher"), "XaviersDev".into()))
            .and_then(|_| text(w!("URLInfoAbout"), format!("https://github.com/{}", crate::update::REPO)))
            .and_then(|_| text(w!("InstallLocation"), format!("{dir}")))
            .and_then(|_| text(w!("UninstallString"), format!("\"{exe}\" --uninstall")))
            .and_then(|_| number(w!("EstimatedSize"), size))
            .and_then(|_| number(w!("NoModify"), 1))
            .and_then(|_| number(w!("NoRepair"), 1));
        let _ = RegCloseKey(k);
        r
    }
}

/// After an update from inside the program the list of programs has to learn the new version.
pub fn refresh() {
    let own = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    if let Some(dir) = place().filter(|p| Some(p) == own.as_ref()) {
        let _ = register(&dir);
    }
}

/// Takes away what the program made for itself. Recordings are not touched, and a folder goes only
/// if nothing else is in it.
fn remove(dir: &Path) -> Result<PathBuf, Fault> {
    if !quit() {
        return Err("the program does not close".into());
    }
    let mut r = Ok(());
    for _ in 0..30 {
        r = match std::fs::remove_file(dir.join(EXE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
        if r.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    r.map_err(text_of)?;
    for f in ["old", "new"] {
        let _ = std::fs::remove_file(dir.join(EXE).with_extension(f));
    }
    let _ = std::fs::remove_dir(dir);
    for l in links().into_iter().flatten() {
        let _ = std::fs::remove_file(l);
    }
    shell::autostart(false);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, KEY);
    }
    let data = data_dir();
    for f in ["settings.json", "settings.bak", "settings.tmp", "bobina.log"] {
        let _ = std::fs::remove_file(data.join(f));
    }
    for d in ["replay", "unfinished"] {
        let _ = std::fs::remove_dir_all(data.join(d));
    }
    let _ = std::fs::remove_dir(data);
    Ok(PathBuf::new())
}

/// A running program cannot delete its own file, so a copy in the temporary folder does it.
pub fn uninstall() {
    let copy = std::env::temp_dir().join("bobina-uninstall.exe");
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    if let (Some(dir), Ok(exe)) = (dir, std::env::current_exe()) {
        if std::fs::copy(exe, &copy).is_ok() {
            let _ = std::process::Command::new(copy).arg("--remove").arg(dir).current_dir(std::env::temp_dir()).spawn();
        }
    }
}

// ---- the window

struct Window {
    hwnd: HWND,
    t: &'static Texts,
    dir: PathBuf,
    desktop: bool,
    remove: bool,
    again: bool,
    busy: bool,
    failed: bool,
    born: std::time::Instant,
    back: Pixmap,
    pix: Pixmap,
    fonts: Fonts,
    k: f32,
    mouse: Option<(f32, f32)>,
    hits: Vec<(crate::gfx::Area, SetupAct)>,
    down: Option<SetupAct>,
}

thread_local!(static WIN: RefCell<Option<Window>> = const { RefCell::new(None) });

fn with<R>(f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    WIN.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.as_mut().map(f)))
}

/// Windows brings the decoder.
fn picture(jpeg: &[u8]) -> windows::core::Result<Option<Pixmap>> {
    unsafe {
        let f: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let s = f.CreateStream()?;
        s.InitializeFromMemory(jpeg)?;
        let frame = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let c = f.CreateFormatConverter()?;
        c.Initialize(&frame, &GUID_WICPixelFormat32bppRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut w, mut h) = (0, 0);
        c.GetSize(&mut w, &mut h)?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        c.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        Ok(IntSize::from_wh(w, h).and_then(|s| Pixmap::from_vec(px, s)))
    }
}

impl Window {
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(self.hwnd, &mut ps);
            let (w, h) = ((SETUP_W * self.k).round() as u32, (SETUP_H * self.k).round() as u32);
            if self.pix.width() != w || self.pix.height() != h {
                self.pix = Pixmap::new(w, h).unwrap();
            }
            let dir = self.dir.to_string_lossy();
            let d = SetupData {
                t: self.t,
                back: &self.back,
                dir: &dir,
                desktop: self.desktop,
                remove: self.remove,
                again: self.again,
                busy: self.busy,
                failed: self.failed,
                mouse: self.mouse,
                spin: self.born.elapsed().as_secs_f32() * 400.0 % 360.0,
            };
            self.hits = view::setup(&mut Canvas::new(&mut self.pix, &mut self.fonts, self.k), &d);
            let mut out = vec![0; self.pix.data().len()];
            app::to_bgra(self.pix.data(), &mut out);
            SetDIBitsToDevice(dc, 0, 0, w, h, 0, 0, 0, h, out.as_ptr() as *const _, &app::header(w as i32, h as i32), DIB_RGB_COLORS);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<SetupAct> {
        self.hits.iter().rev().find(|h| h.0.has(x, y)).map(|h| h.1)
    }

    fn go(&mut self) {
        if self.busy {
            return;
        }
        (self.busy, self.failed) = (true, false);
        let (h, dir, desktop, remove_it) = (self.hwnd.0 as isize, self.dir.clone(), self.desktop, self.remove);
        std::thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let r = if remove_it { remove(&dir) } else { install(&dir, desktop) };
            CoUninitialize();
            let _ = PostMessageW(HWND(h as _), WM_DONE, WPARAM(0), LPARAM(Box::into_raw(Box::new(r)) as isize));
        });
        unsafe {
            SetTimer(self.hwnd, T_SPIN, 15, None);
        }
        self.redraw();
    }

    fn done(&mut self, r: Result<PathBuf, Fault>) {
        self.busy = false;
        unsafe {
            let _ = KillTimer(self.hwnd, T_SPIN);
        }
        match r {
            Ok(exe) => {
                if !self.remove {
                    // The program waits until the version before it is gone.
                    let _ = std::process::Command::new(exe).arg("--updated").current_dir(&self.dir).spawn();
                }
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
            Err(e) => {
                tracing::error!("setup: {e}");
                self.failed = true;
                self.redraw();
            }
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let at = |l: LPARAM| ((l.0 & 0xffff) as i16 as f32, (l.0 >> 16 & 0xffff) as i16 as f32);
    match msg {
        WM_PAINT if with(Window::paint).is_some() => {}
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEMOVE => {
            with(|w| {
                let (x, y) = at(lp);
                let before = w.mouse.and_then(|m| w.hit(m.0, m.1));
                w.mouse = Some((x / w.k, y / w.k));
                if before != w.hit(x / w.k, y / w.k) {
                    w.redraw();
                }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            });
        }
        WM_MOUSELEAVE => {
            with(|w| {
                w.mouse = None;
                w.redraw();
            });
        }
        WM_LBUTTONDOWN => {
            let hit = with(|w| {
                let (x, y) = at(lp);
                w.down = w.hit(x / w.k, y / w.k);
                w.down
            });
            if hit == Some(None) {
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            }
        }
        WM_LBUTTONUP => {
            let act = with(|w| {
                let (x, y) = at(lp);
                w.down.take().filter(|d| Some(*d) == w.hit(x / w.k, y / w.k) && (!w.busy || *d == SetupAct::Minimize))
            });
            match act.flatten() {
                Some(SetupAct::Close) => {
                    let _ = DestroyWindow(hwnd);
                }
                Some(SetupAct::Minimize) => {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
                Some(SetupAct::Folder) => {
                    let now = with(|w| w.dir.clone()).unwrap_or_default();
                    // The chooser opens at the nearest folder that exists.
                    let near = now.ancestors().find(|p| p.is_dir()).map(Path::to_path_buf).unwrap_or_default();
                    if let Some(p) = files::choose_folder(hwnd, &near) {
                        with(|w| {
                            (w.dir, w.failed) = (own_folder(p), false);
                            w.redraw();
                        });
                    }
                }
                Some(SetupAct::Desktop) => {
                    with(|w| {
                        w.desktop = !w.desktop;
                        w.redraw();
                    });
                }
                Some(SetupAct::Go) => {
                    with(Window::go);
                }
                None => {}
            }
        }
        WM_KEYDOWN if wp.0 as u16 == VK_RETURN.0 => {
            with(Window::go);
        }
        WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 && with(|w| w.busy) == Some(false) => {
            let _ = DestroyWindow(hwnd);
        }
        WM_CLOSE => {
            if with(|w| w.busy) != Some(true) {
                let _ = DestroyWindow(hwnd);
            }
        }
        WM_TIMER => {
            with(|w| w.redraw());
        }
        WM_DONE => {
            let r = *Box::from_raw(lp.0 as *mut Result<PathBuf, Fault>);
            with(|w| w.done(r));
        }
        WM_DPICHANGED => {
            with(|w| w.k = (wp.0 & 0xffff) as f32 / 96.0);
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            with(|w| w.redraw());
        }
        WM_SETCURSOR if lp.0 & 0xffff == HTCLIENT as isize => {
            let hand = with(|w| w.mouse.and_then(|m| w.hit(m.0, m.1)).is_some()) == Some(true);
            if let Ok(c) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                SetCursor(c);
            }
            return LRESULT(1);
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

/// Shows the window. With a folder the program is taken away from there.
pub fn run(gone: Option<PathBuf>) -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let inst = GetModuleHandleW(None)?;
        let icon = LoadIconW(inst, PCWSTR(1 as _)).or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let class = w!("BobinaSetup");
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: inst.into(),
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(WS_EX_APPWINDOW, class, w!("Bobina"), WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU, 0, 0, 10, 10, None, None, inst, None)?;
        let k = GetDpiForWindow(hwnd) as f32 / 96.0;
        let (w, h) = ((SETUP_W * k).round() as i32, (SETUP_H * k).round() as i32);
        let mut area = RECT::default();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut area as *mut _ as *mut _), Default::default())?;
        SetWindowPos(hwnd, None, (area.left + area.right - w) / 2, (area.top + area.bottom - h) / 2, w, h, SWP_NOZORDER | SWP_NOACTIVATE)?;
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);

        let back = picture(include_bytes!("../assets/setup.jpg")).ok().flatten().unwrap_or_else(|| Pixmap::new(2, 1).unwrap());
        let now = place();
        let win = Window {
            hwnd,
            t: text::pick(""),
            remove: gone.is_some(),
            again: now.as_ref().is_some_and(|d| d.join(EXE).exists()),
            // A new version does not bring back a link that was deleted.
            desktop: now.is_none() || links()[1].as_ref().is_some_and(|l| l.exists()),
            dir: gone.or(now).unwrap_or_else(usual),
            busy: false,
            failed: false,
            born: std::time::Instant::now(),
            back,
            pix: Pixmap::new(1, 1).unwrap(),
            fonts: Fonts::default(),
            k,
            mouse: None,
            hits: Vec::new(),
            down: None,
        };
        WIN.with(|w| *w.borrow_mut() = Some(win));
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        WIN.with(|w| w.borrow_mut().take());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_gets_its_own_folder() {
        assert_eq!(own_folder("D:\\".into()), PathBuf::from("D:\\Bobina"));
        assert_eq!(own_folder("D:\\Apps\\bobina".into()), PathBuf::from("D:\\Apps\\bobina"));
    }

    #[test]
    fn a_copy_replaces_the_old_file() {
        let d = std::env::temp_dir().join(format!("bobina-copy-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a"), d.join(EXE));
        std::fs::write(&a, "new").unwrap();
        std::fs::write(&b, "old").unwrap();
        copy(&a, &b).unwrap();
        assert_eq!(std::fs::read(&b).unwrap(), b"new");
        assert!(!b.with_extension("new").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_picture_opens() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let p = picture(include_bytes!("../assets/setup.jpg")).unwrap().unwrap();
        assert_eq!((p.width(), p.height()), (1440, 680));
    }
}
