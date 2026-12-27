//! Texts, stickers and pictures that lie over a film: what they are and how they are drawn, in any size.

use crate::error::{Error, Result};
use crate::gfx::{rounded, Area, Fonts, Rgba, Weight};
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use tiny_skia::{FillRule, IntSize, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapPaint, Stroke, Transform};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shape {
    Arrow,
    Ring,
    Frame,
    Cross,
    Check,
}

pub const SHAPES: [Shape; 5] = [Shape::Arrow, Shape::Ring, Shape::Frame, Shape::Cross, Shape::Check];

pub const EMOJI: [&str; 49] = [
    "😂", "🤣", "😭", "💀", "🤡", "😎", "🥶", "🥵", "😱", "😡", "😈", "🤔", "😏", "🙄", "😳", "🤯", "🥴", "👀", "👻", "💩", "🐸", "👑", "🔥",
    "💯", "💥", "⚡", "✨", "⭐", "🎉", "🏆", "🎯", "🎮", "❤️", "💔", "👍", "👎", "🙏", "🤝", "👏", "👉", "👈", "👇", "👆", "❗", "❓", "⚠️", "🚫",
    "💰", "🚗",
];

#[derive(Clone, PartialEq, Debug)]
pub enum What {
    Text(String),
    Shape(Shape),
    Emoji(&'static str),
    Picture(Arc<Pixmap>),
}

/// How a text stands out from the film.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Style {
    Outline,
    Plate,
    Plain,
}

pub const STYLES: [Style; 3] = [Style::Outline, Style::Plate, Style::Plain];

pub const INKS: [Rgba; 7] = [
    Rgba(255, 255, 255, 255),
    Rgba(16, 16, 18, 255),
    Rgba(255, 22, 34, 255),
    Rgba(255, 214, 10, 255),
    Rgba(48, 209, 88, 255),
    Rgba(64, 156, 255, 255),
    Rgba(255, 105, 200, 255),
];

#[derive(Clone, PartialEq, Debug)]
pub struct Mark {
    pub what: What,
    /// In seconds of the new film.
    pub time: Range<f64>,
    /// The middle, as parts of the width and the height.
    pub x: f32,
    pub y: f32,
    /// Height of a line or of the picture, as a part of the height of the film.
    pub size: f32,
    pub ink: usize,
    pub style: Style,
}

fn paint(c: Rgba) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c.0, c.1, c.2, c.3);
    p.anti_alias = true;
    p
}

fn round(width: f32) -> Stroke {
    Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() }
}

impl Mark {
    /// Draws it for a film that is `tall` points high.
    pub fn draw(&self, fonts: &mut Fonts, tall: f32) -> Option<Pixmap> {
        let px = (self.size * tall).max(2.0);
        let ink = INKS[self.ink.min(INKS.len() - 1)];
        match &self.what {
            What::Text(t) => text(fonts, t, px, ink, self.style),
            What::Shape(s) => shape(*s, px, ink),
            What::Emoji(e) => emoji(e, px.round() as u32),
            What::Picture(p) => scaled(p, px),
        }
    }

    /// Where the caret stands behind so many letters: its place in the picture of the text and its height.
    pub fn caret(&self, fonts: &mut Fonts, tall: f32, letters: usize) -> Option<(f32, f32, f32)> {
        let What::Text(t) = &self.what else { return None };
        let f = Frame::new(fonts, t, (self.size * tall).max(2.0), self.style);
        let mut left = letters;
        for (n, (line, width)) in t.split('\n').zip(&f.widths).enumerate() {
            let count = line.chars().count();
            if left <= count {
                let head: String = line.chars().take(left).collect();
                let x = (f.w - width) / 2.0 + fonts.outline(&head, Weight::Medium, f.size).1;
                return Some((x, f.my + f.px * n as f32, f.px));
            }
            left -= count + 1;
        }
        None
    }

    /// The other way round: how many letters stand before a place in the picture.
    pub fn letters(&self, fonts: &mut Fonts, tall: f32, (x, y): (f32, f32)) -> usize {
        let What::Text(t) = &self.what else { return 0 };
        let f = Frame::new(fonts, t, (self.size * tall).max(2.0), self.style);
        let row = (((y - f.my) / f.px).max(0.0) as usize).min(f.widths.len() - 1);
        let lines: Vec<&str> = t.split('\n').collect();
        let before: usize = lines[..row].iter().map(|l| l.chars().count() + 1).sum();
        let from = (f.w - f.widths[row]) / 2.0;
        let far = |n: &usize, fonts: &mut Fonts| {
            let head: String = lines[row].chars().take(*n).collect();
            (from + fonts.outline(&head, Weight::Medium, f.size).1 - x).abs()
        };
        let mut best = (f32::MAX, 0);
        for n in 0..=lines[row].chars().count() {
            let d = far(&n, fonts);
            if d < best.0 {
                best = (d, n);
            }
        }
        before + best.1
    }

    /// The same with its place in the film, both even.
    pub fn sheet(&self, fonts: &mut Fonts, (w, h): (u32, u32)) -> Option<super::render::Sheet> {
        let p = self.draw(fonts, h as f32)?;
        let (x, y) = (self.x * w as f32 - p.width() as f32 / 2.0, self.y * h as f32 - p.height() as f32 / 2.0);
        let even = |v: f32| (v / 2.0).round() as i32 * 2;
        let mut out = Pixmap::new(p.width().next_multiple_of(2), p.height().next_multiple_of(2))?;
        out.draw_pixmap(0, 0, p.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        Some(super::render::Sheet { time: self.time.clone(), x: even(x), y: even(y), pix: out })
    }
}

/// The measures of a text.
struct Frame {
    /// Height of a line and of its letters.
    px: f32,
    size: f32,
    widths: Vec<f32>,
    my: f32,
    w: f32,
    h: f32,
}

impl Frame {
    fn new(fonts: &mut Fonts, t: &str, px: f32, style: Style) -> Self {
        let size = px * 0.82;
        let widths: Vec<f32> = t.split('\n').map(|l| fonts.outline(l, Weight::Medium, size).1).collect();
        let wide = widths.iter().copied().fold(0.0, f32::max);
        // Room for the edge around the letters or the plate behind them.
        let (mx, my) = if style == Style::Plate { (px * 0.34, px * 0.16) } else { (px * 0.14, px * 0.1) };
        let (w, h) = ((wide + mx * 2.0).ceil().max(px * 0.3), (px * widths.len() as f32 + my * 2.0).ceil());
        Self { px, size, widths, my, w, h }
    }
}

fn text(fonts: &mut Fonts, t: &str, px: f32, ink: Rgba, style: Style) -> Option<Pixmap> {
    let Frame { size, my, w, h, .. } = Frame::new(fonts, t, px, style);
    let lines: Vec<_> = t.split('\n').map(|l| fonts.outline(l, Weight::Medium, size)).collect();
    let mut p = Pixmap::new(w.min(16_000.0) as u32, h.min(16_000.0) as u32)?;
    let mut col = ink;
    if style == Style::Plate {
        p.fill_path(&rounded(Area::new(0.0, 0.0, w, h), [px * 0.2; 4])?, &paint(ink), FillRule::Winding, Transform::identity(), None);
        col = ink.ink();
    }
    for pass in 0..2 {
        for (n, (path, width)) in lines.iter().enumerate() {
            let Some(path) = path else { continue };
            let t = Transform::from_translate((w - width) / 2.0, my + px * (n as f32 + 0.5) + size * 0.36);
            if pass == 0 {
                if style == Style::Outline {
                    p.stroke_path(path, &paint(if ink.ink() == crate::gfx::BG { Rgba(0, 0, 0, 255) } else { Rgba(255, 255, 255, 255) }), &round(size * 0.17), t, None);
                }
            } else {
                p.fill_path(path, &paint(col), FillRule::Winding, t, None);
                // The letters of the interface are a little thin for a film.
                p.stroke_path(path, &paint(col), &round(size * 0.035), t, None);
            }
        }
    }
    Some(p)
}

fn shape(s: Shape, px: f32, ink: Rgba) -> Option<Pixmap> {
    // On a field of 100 by 100, longer for the ones that lie.
    let (w, line) = match s {
        Shape::Arrow => (150.0, 15.0),
        Shape::Ring | Shape::Frame => (150.0, 9.0),
        _ => (100.0, 17.0),
    };
    let mut b = PathBuilder::new();
    match s {
        Shape::Arrow => {
            b.move_to(14.0, 50.0);
            b.line_to(134.0, 50.0);
            b.move_to(96.0, 14.0);
            b.line_to(135.0, 50.0);
            b.line_to(96.0, 86.0);
        }
        Shape::Ring => b.push_oval(tiny_skia::Rect::from_ltrb(10.0, 10.0, 140.0, 90.0)?),
        Shape::Frame => b.push_path(&rounded(Area::new(10.0, 10.0, 130.0, 80.0), [9.0; 4])?),
        Shape::Cross => {
            b.move_to(18.0, 18.0);
            b.line_to(82.0, 82.0);
            b.move_to(82.0, 18.0);
            b.line_to(18.0, 82.0);
        }
        Shape::Check => {
            b.move_to(14.0, 54.0);
            b.line_to(40.0, 80.0);
            b.line_to(86.0, 22.0);
        }
    }
    let path = b.finish()?;
    let k = px / 100.0;
    let mut p = Pixmap::new((w * k).ceil() as u32, px.ceil() as u32)?;
    let t = Transform::from_scale(k, k);
    let edge = if ink.ink() == crate::gfx::BG { Rgba(0, 0, 0, 150) } else { Rgba(0, 0, 0, 110) };
    p.stroke_path(&path, &paint(edge), &round(line + 6.0), t, None);
    p.stroke_path(&path, &paint(ink), &round(line), t, None);
    Some(p)
}

/// A picture in another height.
pub fn scaled(from: &Pixmap, px: f32) -> Option<Pixmap> {
    let k = px / from.height() as f32;
    let (w, h) = ((from.width() as f32 * k).round().clamp(1.0, 16_000.0), px.round().max(1.0));
    // Halved until the rest can be done without holes.
    let mut half = None;
    let mut now = from;
    while now.width() as f32 >= w * 2.0 && now.height() as f32 >= h * 2.0 {
        half = Some(halve(now)?);
        now = half.as_ref().unwrap();
    }
    let mut p = Pixmap::new(w as u32, h as u32)?;
    let q = PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
    p.draw_pixmap(0, 0, now.as_ref(), &q, Transform::from_scale(w / now.width() as f32, h / now.height() as f32), None);
    drop(half);
    Some(p)
}

fn halve(p: &Pixmap) -> Option<Pixmap> {
    let (w, h) = (p.width() / 2, p.height() / 2);
    let (row, d) = (p.width() as usize * 4, p.data());
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h as usize {
        for x in 0..w as usize {
            let i = y * 2 * row + x * 8;
            out.extend((0..4).map(|n| ((d[i + n] as u32 + d[i + 4 + n] as u32 + d[i + row + n] as u32 + d[i + row + 4 + n] as u32 + 2) / 4) as u8));
        }
    }
    Pixmap::from_vec(out, IntSize::from_wh(w, h)?)
}

/// What Windows needs to draw. Setting it up takes longer than all the drawing.
struct Tools {
    wic: IWICImagingFactory,
    d2d: ID2D1Factory,
    dw: IDWriteFactory,
}

impl Tools {
    fn get() -> Result<Rc<Self>> {
        thread_local!(static KEPT: std::cell::RefCell<Option<Rc<Tools>>> = const { std::cell::RefCell::new(None) });
        if let Some(t) = KEPT.with(|k| k.borrow().clone()) {
            return Ok(t);
        }
        let t = Rc::new(unsafe {
            Self {
                wic: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
                d2d: D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                dw: DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?,
            }
        });
        KEPT.with(|k| *k.borrow_mut() = Some(t.clone()));
        Ok(t)
    }
}

/// Windows draws these, as only its own font has them in colour.
pub fn emoji(s: &str, px: u32) -> Option<Pixmap> {
    draw_emoji(s, px.clamp(4, 4000)).map_err(|e| tracing::warn!("sticker: {e}")).ok()
}

fn draw_emoji(s: &str, px: u32) -> Result<Pixmap> {
    let tools = Tools::get()?;
    unsafe {
        // A little larger: some stick out of their field.
        let side = px + px / 4;
        let bmp = tools.wic.CreateBitmap(side, px, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let rt = tools.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
        let size = px as f32 * 0.74;
        let f = tools.dw.CreateTextFormat(w!("Segoe UI Emoji"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
        f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        let white = rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
        let t: Vec<u16> = s.encode_utf16().collect();
        rt.BeginDraw();
        rt.Clear(None);
        let r = D2D_RECT_F { left: 0.0, top: 0.0, right: side as f32, bottom: px as f32 };
        rt.DrawText(&t, &f, &r, &white, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, DWRITE_MEASURING_MODE_NATURAL);
        rt.EndDraw(None, None)?;
        let mut v = vec![0; (side * px * 4) as usize];
        bmp.CopyPixels(std::ptr::null(), side * 4, &mut v)?;
        v.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
        IntSize::from_wh(side, px).and_then(|s| Pixmap::from_vec(v, s)).ok_or_else(|| Error::Driver("no picture".into()))
    }
}

/// Any picture Windows can read.
pub fn picture(path: &Path) -> Result<Pixmap> {
    unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let d = wic.CreateDecoderFromFilename(&HSTRING::from(path.as_os_str()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let f = d.GetFrame(0)?;
        let c = wic.CreateFormatConverter()?;
        c.Initialize(&f, &GUID_WICPixelFormat32bppPRGBA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let (mut w, mut h) = (0, 0);
        c.GetSize(&mut w, &mut h)?;
        let bad = || Error::Unreadable("picture".into());
        if w == 0 || h == 0 || w as u64 * h as u64 > 200_000_000 {
            return Err(bad());
        }
        let mut v = vec![0; w as usize * h as usize * 4];
        c.CopyPixels(std::ptr::null(), w * 4, &mut v)?;
        Pixmap::from_vec(v, IntSize::from_wh(w, h).ok_or_else(bad)?).ok_or_else(bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mark(what: What, style: Style) -> Mark {
        Mark { what, time: 0.0..1.0, x: 0.5, y: 0.5, size: 0.1, ink: 0, style }
    }

    #[test]
    fn the_caret_finds_its_letter() {
        let mut f = Fonts::default();
        let m = mark(What::Text("Привет\n\nhey you".into()), Style::Plate);
        for n in 0..=15 {
            let (x, y, h) = m.caret(&mut f, 1080.0, n).unwrap();
            assert_eq!(m.letters(&mut f, 1080.0, (x, y + h / 2.0)), n);
        }
        assert!(m.caret(&mut f, 1080.0, 16).is_none());
    }

    #[test]
    fn every_kind_leaves_something() {
        let mut f = Fonts::default();
        let mut all = vec![mark(What::Text("Привет\nhey".into()), Style::Outline), mark(What::Text("a".into()), Style::Plate)];
        all.extend(SHAPES.map(|s| mark(What::Shape(s), Style::Plain)));
        let mut p = Pixmap::new(301, 200).unwrap();
        p.fill(tiny_skia::Color::from_rgba8(10, 200, 30, 255));
        all.push(mark(What::Picture(Arc::new(p)), Style::Plain));
        for m in all {
            let s = m.sheet(&mut f, (1920, 1080)).unwrap();
            assert!(s.pix.data().iter().any(|b| *b > 100), "{m:?}");
            assert!(s.x % 2 == 0 && s.y % 2 == 0 && s.pix.width() % 2 == 0 && s.pix.height() % 2 == 0);
            // In the middle, up to the rounding.
            assert!((s.x + s.pix.width() as i32 / 2 - 960).abs() <= 2 && (s.y + s.pix.height() as i32 / 2 - 540).abs() <= 2);
        }
        let empty = mark(What::Text(String::new()), Style::Outline);
        assert!(empty.draw(&mut f, 1080.0).is_some());
    }
}
