use crate::text::Texts;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no suitable graphics card")]
    NoGpu,
    #[error("encoder unavailable: {0}")]
    Driver(String),
    #[error("NVENC error {code}: {message}")]
    Nvenc { code: i32, message: String },
    #[error("codec {0} unsupported")]
    CodecUnsupported(&'static str),
    #[error("capture: {0}")]
    Capture(String),
    /// The screen changed its mode, a secure desktop came up or the image moved to another path.
    #[error("the screen image has to be opened again")]
    Lost,
    #[error("audio encoder: {0}")]
    AudioEncoder(String),
    #[error("container: {0}")]
    Mux(String),
    /// A film that this program cannot work with.
    #[error("cannot be read: {0}")]
    Unreadable(String),
    #[error("stopped")]
    Stopped,
    #[error("disk full")]
    DiskFull,
    #[error("replay is empty")]
    NoReplay,
    #[error("windows: {0}")]
    Win32(#[from] windows::core::Error),
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
}

impl Error {
    pub fn text(&self, t: &Texts) -> &'static str {
        match self {
            Self::NoGpu => t.e_gpu,
            Self::Driver(_) => t.e_driver,
            Self::CodecUnsupported(_) => t.e_codec,
            Self::Capture(_) | Self::Lost => t.e_screen,
            Self::DiskFull => t.e_disk,
            Self::NoReplay => t.no_replay,
            Self::Unreadable(_) => t.e_read,
            // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL
            Self::Io(e) if matches!(e.raw_os_error(), Some(112 | 39)) => t.e_disk,
            Self::Io(_) | Self::Mux(_) => t.e_write,
            _ => t.e_other,
        }
    }
}
