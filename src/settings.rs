use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const SIZES: [u32; 5] = [0, 720, 1080, 1440, 2160];
pub const RATES: [u32; 6] = [30, 60, 90, 120, 144, 240];
pub const BITRATES: [u32; 9] = [10, 15, 20, 30, 40, 50, 80, 100, 150];
pub const REPLAYS: [u32; 8] = [30, 60, 120, 180, 300, 600, 1200, 1800];

/// What the statistics can show. Players know these names in every language.
pub const LINES: [&str; 5] = ["FPS", "GPU", "CPU", "VRAM", "RAM"];

/// What the interface can be coloured with.
pub const COLORS: [(u8, u8, u8); 7] =
    [(255, 22, 34), (255, 112, 0), (255, 200, 0), (24, 208, 84), (22, 124, 255), (150, 70, 255), (240, 240, 242)];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    Hevc,
    Av1,
}

impl Codec {
    pub const ALL: [Self; 3] = [Self::H264, Self::Hevc, Self::Av1];
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
            Self::Av1 => "AV1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Mp4,
    Mkv,
}

impl Format {
    pub const ALL: [Self; 2] = [Self::Mp4, Self::Mkv];
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4",
            Self::Mkv => "MKV",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Keys {
    pub panel: String,
    pub record: String,
    pub save: String,
    pub shot: String,
    pub mic: String,
    pub replay: String,
    pub stats: String,
}

impl Default for Keys {
    fn default() -> Self {
        // The same as in NVIDIA's overlay, so nothing has to be learnt again. Only the microphone has a handier one.
        Self {
            panel: "Alt+Z".into(),
            record: "Alt+F9".into(),
            save: "Alt+F10".into(),
            shot: "Alt+F1".into(),
            mic: "Alt+M".into(),
            replay: "Alt+Shift+F10".into(),
            stats: "Alt+R".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub display: String,
    /// Name of the graphics card that encodes; empty chooses by itself.
    pub gpu: String,
    /// Height of the video; 0 keeps the size of the screen.
    pub size: u32,
    pub fps: u32,
    /// The ceiling: a calm picture takes less.
    pub mbps: u32,
    pub codec: Codec,
    pub format: Format,
    pub cursor: bool,
    /// Also the frames that DLSS adds, though a game then loses up to a quarter of its own.
    pub dlss: bool,
    pub replay: bool,
    pub replay_sec: u32,
    pub sound: bool,
    pub sound_volume: u32,
    pub mic: bool,
    pub mic_device: String,
    pub mic_name: String,
    pub mic_volume: u32,
    pub separate: bool,
    pub folder: PathBuf,
    /// A folder of its own for every game.
    pub games: bool,
    pub keys: Keys,
    pub autostart: bool,
    pub tray: bool,
    pub beep: bool,
    /// Language code; empty follows Windows.
    pub lang: String,
    /// Index into `COLORS`.
    pub color: usize,
    /// Of the overlay, percent.
    #[serde(rename = "overlay_opacity")]
    pub opacity: u32,
    /// The overlay stands on the right.
    pub right: bool,
    pub gallery: bool,
    pub badges: bool,
    /// Corner of the badges: left/right plus 2 for the bottom.
    pub corner: usize,
    /// Keep the overlay out of recordings.
    pub hide: bool,
    /// Frame rate and load over the game, which lines of it, and the corner.
    pub stats: bool,
    pub lines: [bool; LINES.len()],
    pub stats_corner: usize,
    /// Look for new versions.
    pub updates: bool,
    /// Width and height of the page for cutting, before it is scaled.
    pub desk: (u32, u32),
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            display: String::new(),
            gpu: String::new(),
            size: 0,
            fps: 60,
            mbps: 40,
            codec: Codec::H264,
            format: Format::Mp4,
            cursor: true,
            dlss: true,
            replay: false,
            replay_sec: 120,
            sound: true,
            sound_volume: 100,
            mic: false,
            mic_device: String::new(),
            mic_name: String::new(),
            mic_volume: 100,
            separate: false,
            folder: videos().join("Bobina"),
            games: true,
            keys: Keys::default(),
            autostart: false,
            tray: true,
            beep: true,
            lang: String::new(),
            color: 0,
            opacity: 100,
            right: false,
            gallery: true,
            badges: true,
            corner: 3,
            hide: true,
            stats: false,
            lines: [true; LINES.len()],
            stats_corner: 1,
            updates: true,
            desk: (1180, 730),
        }
    }
}

fn env(name: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Where the program keeps its own things: beside itself if a folder `data` is there, as in the portable version.
pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let find = || std::env::current_exe().ok().and_then(|e| beside(&e)).unwrap_or_else(|| env("LOCALAPPDATA").join("Bobina"));
    DIR.get_or_init(find).clone()
}

fn beside(exe: &Path) -> Option<PathBuf> {
    Some(exe.parent()?.join("data")).filter(|d| d.is_dir())
}

#[cfg(windows)]
fn videos() -> PathBuf {
    use windows::Win32::UI::Shell::{FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().ok();
            windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
            if let Some(s) = s {
                return s.into();
            }
        }
    }
    env("USERPROFILE").join("Videos")
}

#[cfg(not(windows))]
fn videos() -> PathBuf {
    env("HOME")
}

impl Settings {
    /// Width and height of the video for a screen of `w` x `h`. Encoders need even numbers.
    pub fn output(&self, w: u32, h: u32) -> (u32, u32) {
        if self.size == 0 || h == 0 || self.size >= h {
            return ((w & !1).max(160), (h & !1).max(120));
        }
        let ow = (w as u64 * self.size as u64 / h as u64) as u32;
        ((ow & !1).max(160), self.size & !1)
    }

    /// H.264 encoders stop at 4096 pixels.
    pub fn codec_for(&self, w: u32, h: u32) -> Codec {
        if self.codec == Codec::H264 && (w > 4096 || h > 4096) {
            Codec::Hevc
        } else {
            self.codec
        }
    }

    fn checked(mut self) -> Self {
        self.fps = self.fps.clamp(15, 240);
        self.mbps = self.mbps.clamp(4, 200);
        self.replay_sec = self.replay_sec.clamp(15, 1800);
        self.sound_volume = self.sound_volume.min(100);
        self.mic_volume = self.mic_volume.min(100);
        self.opacity = self.opacity.clamp(30, 100);
        self.corner = self.corner.min(3);
        self.stats_corner = self.stats_corner.min(3);
        if self.color >= COLORS.len() {
            self.color = 0;
        }
        if self.size != 0 {
            self.size = self.size.clamp(240, 4320);
        }
        // Up to version 0.3 this was what it came with.
        if self.keys.mic == "Ctrl+Alt+Num-" && !crate::view::KeyId::ALL.iter().any(|k| self.keys.get(*k) == "Alt+M") {
            self.keys.mic = "Alt+M".into();
        }
        if self.folder.as_os_str().is_empty() {
            self.folder = Self::default().folder;
        }
        self
    }

    pub fn load(path: &Path) -> Self {
        let read = |p: &Path| serde_json::from_slice::<Self>(&std::fs::read(p).ok()?).ok();
        read(path)
            .or_else(|| read(&path.with_extension("bak")))
            .unwrap_or_default()
            .checked()
    }

    /// Written aside and swapped in, so a power cut leaves either the old or the new file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        drop(f);
        if path.exists() {
            let _ = std::fs::copy(path, path.with_extension("bak"));
        }
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portable_version_keeps_its_things_beside_itself() {
        let d = std::env::temp_dir().join(format!("bobina-beside-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(beside(&d.join("bobina.exe")), None);
        std::fs::create_dir(d.join("data")).unwrap();
        assert_eq!(beside(&d.join("bobina.exe")), Some(d.join("data")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn output_keeps_shape_and_never_enlarges() {
        let mut s = Settings { size: 1080, ..Default::default() };
        assert_eq!(s.output(2560, 1440), (1920, 1080));
        assert_eq!(s.output(3440, 1440), (2580, 1080));
        assert_eq!(s.output(1280, 960), (1280, 960));
        s.size = 0;
        assert_eq!(s.output(1366, 767), (1366, 766));
    }

    #[test]
    fn a_broken_file_falls_back_to_the_copy() {
        let d = std::env::temp_dir().join(format!("bobina-set-{}", std::process::id()));
        let p = d.join("settings.json");
        let s = Settings { fps: 120, ..Default::default() };
        s.save(&p).unwrap();
        s.save(&p).unwrap();
        std::fs::write(&p, b"{\"fps\":").unwrap();
        assert_eq!(Settings::load(&p).fps, 120);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn wild_values_are_brought_into_range() {
        let s: Settings = serde_json::from_str(r#"{"fps":9000,"mbps":0,"sound_volume":500}"#).unwrap();
        let s = s.checked();
        assert_eq!((s.fps, s.mbps, s.sound_volume), (240, 4, 100));
    }

    #[test]
    fn wide_h264_becomes_hevc() {
        let s = Settings::default();
        assert_eq!(s.codec_for(5120, 1440), Codec::Hevc);
        assert_eq!(s.codec_for(3840, 2160), Codec::H264);
    }
}
