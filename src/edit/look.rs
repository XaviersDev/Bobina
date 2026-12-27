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

#[derive(Clone, Debug)]
pub enum What {
    Text(String),
    Shape(Shape),
    Emoji(&'static str),
    Picture(Arc<Pixmap>),
}

impl PartialEq for What {
    fn eq(&self, o: &Self) -> bool {
        match (self, o) {
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Shape(a), Self::Shape(b)) => a == b,
            (Self::Emoji(a), Self::Emoji(b)) => a == b,
            // Millions of points are not compared one by one.
            (Self::Picture(a), Self::Picture(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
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
    /// How much wider than it would be by itself.
    pub wide: f32,
    /// Clockwise, in degrees.
    pub turn: f32,
}

impl Default for Mark {
    fn default() -> Self {
        Self { what: What::Text(String::new()), time: 0.0..1.0, x: 0.5, y: 0.5, size: 1.0, ink: 0, style: Style::Plain, wide: 1.0, turn: 0.0 }
    }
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
    /// All that decides what is seen of it, but not when.
    pub fn name(&self) -> String {
        let what = match &self.what {
            What::Picture(p) => format!("{:p}", Arc::as_ptr(p)),
            w => format!("{w:?}"),
        };
        format!("{what} {} {} {} {} {:?} {} {}", self.x, self.y, self.size, self.ink, self.style, self.wide, self.turn)
    }

    /// Draws it for a film that is `tall` points high, turned and all.
    pub fn draw(&self, fonts: &mut Fonts, tall: f32) -> Option<Pixmap> {
        self.both(fonts, tall).map(|b| b.0)
    }

    /// The same with the width and the height it had before it was turned.
    pub fn both(&self, fonts: &mut Fonts, tall: f32) -> Option<(Pixmap, (f32, f32))> {
        let p = self.straight(fonts, tall)?;
        let (w, h) = (p.width() as f32, p.height() as f32);
        if self.turn == 0.0 {
            return Some((p, (w, h)));
        }
        let (s, c) = self.turn.to_radians().sin_cos();
        let (nw, nh) = ((w * c.abs() + h * s.abs()).ceil() + 2.0, (w * s.abs() + h * c.abs()).ceil() + 2.0);
        let mut out = Pixmap::new(nw as u32, nh as u32)?;
        let t = Transform::from_translate(-w / 2.0, -h / 2.0).post_rotate(self.turn).post_translate(nw / 2.0, nh / 2.0);
        let q = PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
        out.draw_pixmap(0, 0, p.as_ref(), &q, t, None);
        Some((out, (w, h)))
    }

    /// The same before it is turned.
    pub fn straight(&self, fonts: &mut Fonts, tall: f32) -> Option<Pixmap> {
        let p = self.plain(fonts, tall)?;
        if (self.wide - 1.0).abs() < 1e-4 {
            return Some(p);
        }
        // A picture is made from the original, so that it does not get blurred twice.
        let from = match &self.what {
            What::Picture(o) if o.height() > p.height() => o,
            _ => &p,
        };
        stretched(from, p.width() as f32 * self.wide, p.height() as f32)
    }

    fn plain(&self, fonts: &mut Fonts, tall: f32) -> Option<Pixmap> {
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

    /// The same with its place in the film, both even. What lies outside is left away.
    pub fn sheet(&self, fonts: &mut Fonts, (w, h): (u32, u32)) -> Option<super::render::Sheet> {
        let p = self.draw(fonts, h as f32)?;
        let even = |v: f32| (v / 2.0).round() as i32 * 2;
        let (x, y) = (even(self.x * w as f32 - p.width() as f32 / 2.0), even(self.y * h as f32 - p.height() as f32 / 2.0));
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + p.width() as i32).min(w as i32), (y + p.height() as i32).min(h as i32));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let mut out = Pixmap::new(((x1 - x0) as u32).next_multiple_of(2), ((y1 - y0) as u32).next_multiple_of(2))?;
        out.draw_pixmap(x - x0, y - y0, p.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        Some(super::render::Sheet { time: self.time.clone(), x: x0, y: y0, pix: out })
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
    stretched(from, from.width() as f32 * px / from.height() as f32, px)
}

fn stretched(from: &Pixmap, w: f32, h: f32) -> Option<Pixmap> {
    let (w, h) = (w.round().clamp(1.0, 16_000.0), h.round().clamp(1.0, 16_000.0));
    // Halved until the rest can be done without holes.
    let mut half = None;
    let mut now = from;
    while now.width() as f32 >= w * 2.0 && now.height() as f32 >= h * 2.0 {
        half = Some(halve(now)?);
        now = half.as_ref().unwrap();
    }
    if (now.width() as f32, now.height() as f32) == (w, h) {
        return Some(now.clone());
    }
    let mut p = Pixmap::new(w as u32, h as u32)?;
    let q = PixmapPaint { quality: tiny_skia::FilterQuality::Bicubic, ..Default::default() };
    p.draw_pixmap(0, 0, now.as_ref(), &q, Transform::from_scale(w / now.width() as f32, h / now.height() as f32), None);
    drop(half);
    Some(p)
}

/// Without the empty edges.
fn trimmed(p: Pixmap) -> Option<Pixmap> {
    let (w, h) = (p.width() as usize, p.height() as usize);
    let seen = |x: usize, y: usize| p.data()[(y * w + x) * 4 + 3] > 8;
    let top = (0..h).find(|y| (0..w).any(|x| seen(x, *y)))?;
    let bottom = (0..h).rev().find(|y| (0..w).any(|x| seen(x, *y)))?;
    let left = (0..w).find(|x| (top..=bottom).any(|y| seen(*x, y)))?;
    let right = (0..w).rev().find(|x| (top..=bottom).any(|y| seen(*x, y)))?;
    let mut v = Vec::with_capacity((right - left + 1) * (bottom - top + 1) * 4);
    for y in top..=bottom {
        v.extend_from_slice(&p.data()[(y * w + left) * 4..(y * w + right + 1) * 4]);
    }
    Pixmap::from_vec(v, IntSize::from_wh((right - left + 1) as u32, (bottom - top + 1) as u32)?)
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
    let px = px.clamp(4, 4000);
    // The letters leave some room around them; without it they are as tall as they were asked for.
    let draw = |px: u32| draw_emoji(s, px).map_err(|e| tracing::warn!("sticker: {e}")).ok().and_then(trimmed);
    let first = draw(px + px / 6)?;
    match px as f32 / first.height() as f32 {
        k if (k - 1.0).abs() < 0.03 => Some(first),
        k => draw(((px + px / 6) as f32 * k).round() as u32),
    }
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
        Mark { what, size: 0.1, style, ..Default::default() }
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
        // Turned by a quarter it stands, and stretched it is wider.
        let m = Mark { turn: 90.0, wide: 2.0, ..mark(What::Shape(Shape::Cross), Style::Plain) };
        let (a, b) = (m.straight(&mut f, 1000.0).unwrap(), m.draw(&mut f, 1000.0).unwrap());
        assert_eq!((a.width(), a.height()), (200, 100));
        assert!(b.width().abs_diff(100) <= 3 && b.height().abs_diff(200) <= 3, "{}x{}", b.width(), b.height());
        let empty = mark(What::Text(String::new()), Style::Outline);
        assert!(empty.draw(&mut f, 1080.0).is_some());
    }
}
