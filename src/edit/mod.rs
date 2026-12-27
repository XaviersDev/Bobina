//! Cuts films and puts them together without a loss: what is not touched is copied as it is.

pub mod cut;
pub mod decode;
pub mod desk;
pub mod look;
pub mod play;
pub mod render;
pub mod source;
pub mod write;

#[cfg(test)]
mod tests;

use crate::error::{Error, Result};
use look::Mark;
use source::Source;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use write::{Make, Piece, Progress};

/// The coder is only started if there is something to be made anew: most cuts need it for a moment or not at all.
struct Lazy<'a> {
    card: &'a str,
    like: Arc<Source>,
    marks: &'a [Mark],
    made: Option<render::Maker>,
}

impl Lazy<'_> {
    fn get(&mut self) -> Result<&mut render::Maker> {
        if self.made.is_none() {
            let mut fonts = crate::gfx::Fonts::default();
            let side = (self.like.w, self.like.h);
            let sheets: Vec<_> = self.marks.iter().filter_map(|m| m.sheet(&mut fonts, side)).collect();
            self.made = Some(render::Maker::new(self.card, &self.like, &sheets)?);
        }
        Ok(self.made.as_mut().unwrap())
    }
}

impl Make for Lazy<'_> {
    fn frames(&mut self, s: &Source, frames: Range<usize>, begin: f64, each: &mut dyn FnMut(crate::encoder::EncodedPacket) -> Result<()>) -> Result<()> {
        self.get()?.frames(s, frames, begin, each)
    }
    fn header(&self) -> Vec<u8> {
        self.made.as_ref().map_or(Vec::new(), Make::header)
    }
    fn sound(&mut self, s: &Source, from: f64, to: f64) -> Result<Vec<Vec<u8>>> {
        render::sound(s, from, to)
    }
}

/// Moves the ends of a piece to where nothing has to be made anew. It gets longer by a second at most.
fn loosen(films: &[Arc<Source>], p: &Piece) -> Piece {
    let s = &films[p.src];
    let key = |n: &usize| s.video.samples[s.shown[*n] as usize].clean && s.video.samples[s.shown[*n] as usize].key;
    let start = (0..=p.frames.start).rev().find(key).unwrap_or(0);
    let parts = cut::plan(s, start..p.frames.end, &[]);
    let end = parts.iter().filter(|p| matches!(p, cut::Part::Copy { .. })).map(|p| p.frames().end).max();
    Piece { src: p.src, frames: start..end.unwrap_or(p.frames.end) }
}

/// Writes the film. `card` is the graphics card that was chosen in the settings.
pub fn export(films: &[Arc<Source>], pieces: &[Piece], marks: &[Mark], card: &str, to: &Path, state: &Progress) -> Result<()> {
    let part = to.with_extension("part");
    let first = films[pieces.first().ok_or_else(|| Error::Mux("empty".into()))?.src].clone();
    let over: Vec<Range<f64>> = marks.iter().map(|m| m.time.clone()).collect();
    let alike = pieces.iter().all(|p| write::alike(&first, &films[p.src]));
    let mut lazy = Lazy { card, like: first, marks, made: None };
    let mut r = write::write(films, pieces, &over, &part, Some(&mut lazy), state);
    drop(lazy);
    if let (Err(e @ (Error::Driver(_) | Error::CodecUnsupported(_) | Error::Nvenc { .. } | Error::Win32(_))), true, true) = (&r, marks.is_empty(), alike) {
        // Windows may lack the decoder for HEVC or AV1. A cut at whole pictures needs none.
        tracing::warn!("{e}; cutting at whole pictures");
        let pieces: Vec<Piece> = pieces.iter().map(|p| loosen(films, p)).collect();
        r = write::write(films, &pieces, &[], &part, None, state);
    }
    let r = r.and_then(|_| std::fs::rename(&part, to).map_err(Error::from));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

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
