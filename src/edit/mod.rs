//! Cuts films and puts them together without a loss: what is not touched is copied as it is.

pub mod cut;
pub mod decode;
pub mod desk;
pub mod kitchen;
pub mod look;
pub mod play;
pub mod render;
pub mod source;
pub mod write;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

/// A free name beside a film: "name 2.mp4".
pub fn beside(film: &Path) -> PathBuf {
    let stem = film.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    (2..).map(|n| film.with_file_name(format!("{stem} {n}.mp4"))).find(|p| !p.exists()).unwrap()
}

/// Whether a file can be cut here.
pub fn is_film(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "mov" | "m4v"))
}

pub fn is_picture(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif"))
}
