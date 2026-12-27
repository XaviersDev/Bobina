//! Software drawing: shapes by tiny-skia, text by swash. No GPU device is created for the interface,
//! so an open window or panel takes no video memory from the game.

use std::collections::HashMap;
use swash::scale::{Render, ScaleContext, Source};
use swash::shape::ShapeContext;
use swash::zeno::Format;
use swash::{FontRef, GlyphId};
use tiny_skia::{
    FillRule, GradientStop, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, Point,
    RadialGradient, Rect, SpreadMode, Stroke, Transform,
};

static REGULAR: &[u8] = include_bytes!("../assets/inter-regular.ttf");
static MEDIUM: &[u8] = include_bytes!("../assets/inter-medium.ttf");

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub fn mix(self, to: Self, t: f32) -> Self {
        let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Self(f(self.0, to.0), f(self.1, to.1), f(self.2, to.2), f(self.3, to.3))
    }
    /// What can be read on top of this colour.
    pub fn ink(self) -> Self {
        let light = self.0 as u32 * 3 + self.1 as u32 * 6 + self.2 as u32;
        if light > 1650 { BG } else { TEXT }
    }
    pub fn alpha(self, a: f32) -> Self {
        Self(self.0, self.1, self.2, (self.3 as f32 * a.clamp(0.0, 1.0)) as u8)
    }
}

pub const BG: Rgba = Rgba(14, 14, 16, 255);
pub const SHEET: Rgba = Rgba(27, 27, 29, 255);
pub const LINE: Rgba = Rgba(44, 44, 47, 255);
pub const HOVER: Rgba = Rgba(255, 255, 255, 14);
pub const TEXT: Rgba = Rgba(240, 240, 242, 255);
pub const DIM: Rgba = Rgba(140, 141, 146, 255);
pub const FAINT: Rgba = Rgba(88, 89, 94, 255);
pub const RED: Rgba = Rgba(255, 22, 34, 255);

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn mid(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular,
    Medium,
}

struct Glyph {
    left: i32,
    top: i32,
    w: u32,
    h: u32,
    cover: Vec<u8>,
}

/// Shaping and glyph caches, shared by every surface.
#[derive(Default)]
pub struct Fonts {
    shape: ShapeContext,
    scale: ScaleContext,
    glyphs: HashMap<(Weight, GlyphId, u32, u8), Glyph>,
}

impl Fonts {
    fn face(w: Weight) -> FontRef<'static> {
        let data = match w {
            Weight::Regular => REGULAR,
            Weight::Medium => MEDIUM,
        };
        FontRef::from_index(data, 0).expect("embedded font")
    }

    fn run(&mut self, text: &str, w: Weight, px: f32) -> (Vec<(GlyphId, f32)>, f32) {
        let mut s = self
            .shape
            .builder(Self::face(w))
            .size(px)
            .features(&[("tnum", 1)])
            .build();
        s.add_str(text);
        let (mut out, mut x) = (Vec::with_capacity(text.len()), 0.0);
        s.shape_with(|c| {
            for g in c.glyphs {
                out.push((g.id, x + g.x));
                x += g.advance;
            }
        });
        (out, x)
    }

    pub fn width(&mut self, text: &str, w: Weight, px: f32) -> f32 {
        self.run(text, w, px).1
    }

    /// The shape of a line of text that begins at (0, 0) on its baseline, and its width.
    pub fn outline(&mut self, text: &str, w: Weight, px: f32) -> (Option<Path>, f32) {
        let (run, width) = self.run(text, w, px);
        let mut p = PathBuilder::new();
        let mut s = self.scale.builder(Self::face(w)).size(px).hint(false).build();
        for (id, x) in run {
            let Some(o) = s.scale_outline(id) else { continue };
            use swash::zeno::{Command, PathData};
            for c in o.path().commands() {
                match c {
                    Command::MoveTo(a) => p.move_to(x + a.x, -a.y),
                    Command::LineTo(a) => p.line_to(x + a.x, -a.y),
                    Command::QuadTo(a, b) => p.quad_to(x + a.x, -a.y, x + b.x, -b.y),
                    Command::CurveTo(a, b, c) => p.cubic_to(x + a.x, -a.y, x + b.x, -b.y, x + c.x, -c.y),
                    Command::Close => p.close(),
                }
            }
        }
        (p.finish(), width)
    }

    fn glyph(&mut self, w: Weight, id: GlyphId, px: f32, sub: u8) -> &Glyph {
        // Sizes come from a handful of styles and scales, but a resize can still add up.
        if self.glyphs.len() > 2000 {
            self.glyphs.clear();
        }
        let scale = &mut self.scale;
        self.glyphs.entry((w, id, px.to_bits(), sub)).or_insert_with(|| {
            let mut s = scale.builder(Self::face(w)).size(px).hint(false).build();
            let img = Render::new(&[Source::Outline])
                .format(Format::Alpha)
                .offset(swash::zeno::Vector::new(sub as f32 / 4.0, 0.0))
                .render(&mut s, id);
            match img {
                Some(i) => Glyph {
                    left: i.placement.left,
                    top: i.placement.top,
                    w: i.placement.width,
                    h: i.placement.height,
                    cover: i.data,
                },
                None => Glyph { left: 0, top: 0, w: 0, h: 0, cover: Vec::new() },
            }
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub struct Canvas<'a> {
    pub pix: &'a mut Pixmap,
    pub fonts: &'a mut Fonts,
    /// Device pixels per logical unit.
    pub k: f32,
    clip: Option<Area>,
}

impl<'a> Canvas<'a> {
    pub fn new(pix: &'a mut Pixmap, fonts: &'a mut Fonts, k: f32) -> Self {
        Self { pix, fonts, k, clip: None }
    }

    pub fn clear(&mut self, c: Rgba) {
        self.pix.fill(tiny_skia::Color::from_rgba8(c.0, c.1, c.2, c.3));
    }

    /// Limits drawing to whole rows; lists scroll only up and down.
    pub fn clip(&mut self, a: Option<Area>) {
        self.clip = a;
    }

    fn hidden(&self, top: f32, bottom: f32) -> bool {
        self.clip.is_some_and(|c| bottom <= c.y || top >= c.bottom())
    }

    fn t(&self) -> Transform {
        Transform::from_scale(self.k, self.k)
    }

    fn mask(&self) -> Option<tiny_skia::Mask> {
        let c = self.clip?;
        let mut m = tiny_skia::Mask::new(self.pix.width(), self.pix.height())?;
        let r = Rect::from_xywh(c.x, c.y, c.w.max(0.1), c.h.max(0.1))?;
        m.fill_path(&PathBuilder::from_rect(r), FillRule::Winding, false, self.t());
        Some(m)
    }

    fn crosses(&self, top: f32, bottom: f32) -> bool {
        self.clip.is_some_and(|c| top < c.y || bottom > c.bottom())
    }

    fn paint(c: Rgba) -> Paint<'static> {
        let mut p = Paint::default();
        p.set_color_rgba8(c.0, c.1, c.2, c.3);
        p.anti_alias = true;
        p
    }

    pub fn fill(&mut self, path: &Path, c: Rgba) {
        let b = path.bounds();
        if self.hidden(b.top(), b.bottom()) {
            return;
        }
        let m = if self.crosses(b.top(), b.bottom()) { self.mask() } else { None };
        let t = self.t();
        self.pix.fill_path(path, &Self::paint(c), FillRule::EvenOdd, t, m.as_ref());
    }

    pub fn stroke(&mut self, path: &Path, w: f32, c: Rgba) {
        let b = path.bounds();
        if self.hidden(b.top() - w, b.bottom() + w) {
            return;
        }
        let m = if self.crosses(b.top() - w, b.bottom() + w) { self.mask() } else { None };
        let s = Stroke { width: w, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Default::default() };
        let t = self.t();
        self.pix.stroke_path(path, &Self::paint(c), &s, t, m.as_ref());
    }

    pub fn rect(&mut self, a: Area, c: Rgba) {
        if let Some(r) = Rect::from_xywh(a.x, a.y, a.w, a.h) {
            self.fill(&PathBuilder::from_rect(r), c);
        }
    }

    pub fn round(&mut self, a: Area, r: f32, c: Rgba) {
        if let Some(p) = rounded(a, [r; 4]) {
            self.fill(&p, c);
        }
    }

    /// Fills the area between some points.
    pub fn fill_all(&mut self, pts: &[(f32, f32)], c: Rgba) {
        let mut p = PathBuilder::new();
        for (n, (x, y)) in pts.iter().enumerate() {
            if n == 0 { p.move_to(*x, *y) } else { p.line_to(*x, *y) }
        }
        p.close();
        if let Some(p) = p.finish() {
            self.fill(&p, c);
        }
    }

    pub fn disc(&mut self, x: f32, y: f32, r: f32, c: Rgba) {
        if let Some(p) = PathBuilder::from_circle(x, y, r) {
            self.fill(&p, c);
        }
    }

    pub fn ring(&mut self, x: f32, y: f32, r: f32, w: f32, c: Rgba) {
        if let Some(p) = PathBuilder::from_circle(x, y, r) {
            self.stroke(&p, w, c);
        }
    }

    pub fn line(&mut self, pts: &[(f32, f32)], w: f32, c: Rgba) {
        if let Some(p) = polyline(pts) {
            self.stroke(&p, w, c);
        }
    }

    /// A soft disc that fades out between `from` and `to`.
    pub fn glow(&mut self, x: f32, y: f32, from: f32, to: f32, c: Rgba) {
        let stop = |p: f32, a: f32| {
            GradientStop::new(p, tiny_skia::Color::from_rgba8(c.0, c.1, c.2, (c.3 as f32 * a) as u8))
        };
        let f = (from / to).clamp(0.0, 0.99);
        let at = |t: f32| f + (1.0 - f) * t;
        let shader = RadialGradient::new(
            Point::from_xy(x, y),
            0.0,
            Point::from_xy(x, y),
            to,
            vec![stop(0.0, 1.0), stop(f, 1.0), stop(at(0.25), 0.5), stop(at(0.55), 0.16), stop(1.0, 0.0)],
            SpreadMode::Pad,
            Transform::identity(),
        );
        let (Some(shader), Some(path)) = (shader, PathBuilder::from_circle(x, y, to)) else { return };
        let p = Paint { shader, anti_alias: true, ..Default::default() };
        let t = self.t();
        self.pix.fill_path(&path, &p, FillRule::Winding, t, None);
    }

    /// Fills the area with the middle of the picture, with round corners.
    pub fn cover(&mut self, img: &Pixmap, a: Area, r: f32) {
        if self.hidden(a.y, a.bottom()) {
            return;
        }
        let (iw, ih) = (img.width() as f32, img.height() as f32);
        let s = (a.w / iw).max(a.h / ih);
        let (x, y) = (a.x + (a.w - iw * s) / 2.0, a.y + (a.h - ih * s) / 2.0);
        let m = if self.crosses(a.y, a.bottom()) { self.mask() } else { None };
        let shader = tiny_skia::Pattern::new(
            img.as_ref(),
            SpreadMode::Pad,
            tiny_skia::FilterQuality::Bilinear,
            1.0,
            Transform::from_row(s, 0.0, 0.0, s, x, y),
        );
        let Some(path) = rounded(a, [r; 4]) else { return };
        let p = Paint { shader, anti_alias: true, ..Default::default() };
        let t = self.t();
        self.pix.fill_path(&path, &p, FillRule::Winding, t, m.as_ref());
    }

    /// Fills the area with a picture that may have another size.
    pub fn pull(&mut self, img: &Pixmap, a: Area) {
        let (x0, y0) = ((a.x * self.k).round() as i32, (a.y * self.k).round() as i32);
        let (w, h) = ((a.right() * self.k).round() as i32 - x0, (a.bottom() * self.k).round() as i32 - y0);
        let (iw, ih) = (img.width() as i32, img.height() as i32);
        // Only what is off by more than the rounding of its edges.
        if (iw - w).abs() <= 1 && (ih - h).abs() <= 1 {
            return self.stamp(img, a);
        }
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let from: Vec<(usize, usize)> = (x0.max(0)..(x0 + w).min(pw)).map(|x| (x as usize * 4, ((x - x0) * iw / w) as usize * 4)).collect();
        let (src, dst) = (img.data(), self.pix.data_mut());
        for y in y0.max(0)..(y0 + h).min(ph) {
            let (a, b) = ((y * pw) as usize * 4, (((y - y0) * ih / h) * iw) as usize * 4);
            for (to, at) in &from {
                dst[a + to..a + to + 4].copy_from_slice(&src[b + at..b + at + 4]);
            }
        }
    }

    /// Puts a picture point for point on its place, as much of it as lies within `a`.
    pub fn stamp(&mut self, img: &Pixmap, a: Area) {
        let (x0, y0) = ((a.x * self.k).round() as i32, (a.y * self.k).round() as i32);
        let (x1, y1) = ((a.right() * self.k).round() as i32, (a.bottom() * self.k).round() as i32);
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let (l, r) = (x0.max(0), x1.min(pw).min(x0 + img.width() as i32));
        if r <= l {
            return;
        }
        let row = img.width() as usize * 4;
        for y in y0.max(0)..y1.min(ph).min(y0 + img.height() as i32) {
            let from = (y - y0) as usize * row + (l - x0) as usize * 4;
            let to = (y * pw + l) as usize * 4;
            let n = (r - l) as usize * 4;
            self.pix.data_mut()[to..to + n].copy_from_slice(&img.data()[from..from + n]);
        }
    }

    /// Lays a picture with see-through parts over what is there, only within `a`.
    pub fn lay(&mut self, img: &Pixmap, x: f32, y: f32, within: Area) {
        let (x0, y0) = ((x * self.k).round() as i32, (y * self.k).round() as i32);
        let of = |v: f32| (v * self.k).round() as i32;
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let (l, r) = (x0.max(of(within.x)).max(0), (x0 + img.width() as i32).min(of(within.right())).min(pw));
        let (t, b) = (y0.max(of(within.y)).max(0), (y0 + img.height() as i32).min(of(within.bottom())).min(ph));
        let (src, w) = (img.data(), img.width() as i32);
        for y in t..b {
            for x in l..r {
                let i = (((y - y0) * w + x - x0) * 4) as usize;
                let a = src[i + 3] as u32;
                if a == 0 {
                    continue;
                }
                let o = ((y * pw + x) * 4) as usize;
                let d = &mut self.pix.data_mut()[o..o + 4];
                for n in 0..4 {
                    d[n] = (src[i + n] as u32 + (d[n] as u32 * (255 - a) + 127) / 255).min(255) as u8;
                }
            }
        }
    }

    /// Paints over what sticks out of round corners.
    pub fn corners(&mut self, a: Area, r: f32, c: Rgba) {
        let mut p = PathBuilder::new();
        if let (Some(rect), Some(inner)) = (Rect::from_xywh(a.x, a.y, a.w, a.h), rounded(a, [r; 4])) {
            p.push_rect(rect);
            p.push_path(&inner);
            if let Some(p) = p.finish() {
                self.fill(&p, c);
            }
        }
    }

    pub fn width(&mut self, text: &str, w: Weight, size: f32) -> f32 {
        let k = self.k;
        self.fonts.width(text, w, size * k) / k
    }

    /// Draws one line. `y` is the baseline. Returns the width.
    pub fn text(&mut self, text: &str, x: f32, y: f32, size: f32, w: Weight, a: Align, c: Rgba) -> f32 {
        let px = size * self.k;
        let (run, width) = self.fonts.run(text, w, px);
        if self.hidden(y - size, y + size * 0.4) {
            return width / self.k;
        }
        let start = x * self.k
            - match a {
                Align::Left => 0.0,
                Align::Center => width / 2.0,
                Align::Right => width,
            };
        let base = (y * self.k).round() as i32;
        let (pw, ph) = (self.pix.width() as i32, self.pix.height() as i32);
        let (top, bottom) = match self.clip {
            Some(c) => (((c.y * self.k) as i32).max(0), ((c.bottom() * self.k) as i32).min(ph)),
            None => (0, ph),
        };
        for (id, gx) in run {
            let fx = start + gx;
            let ix = fx.floor();
            let sub = ((fx - ix) * 4.0) as u8 & 3;
            let g = self.fonts.glyph(w, id, px, sub);
            let (ox, oy) = (ix as i32 + g.left, base - g.top);
            let buf = self.pix.data_mut();
            for row in 0..g.h as i32 {
                let py = oy + row;
                if py < top || py >= bottom {
                    continue;
                }
                for col in 0..g.w as i32 {
                    let pxx = ox + col;
                    if pxx < 0 || pxx >= pw {
                        continue;
                    }
                    let cov = g.cover[(row as u32 * g.w + col as u32) as usize] as u32 * c.3 as u32 / 255;
                    if cov == 0 {
                        continue;
                    }
                    let i = ((py * pw + pxx) * 4) as usize;
                    // The buffer holds premultiplied colour.
                    for (n, v) in [c.0, c.1, c.2, 255].into_iter().enumerate() {
                        let d = buf[i + n] as u32;
                        buf[i + n] = ((v as u32 * cov + d * (255 - cov) + 127) / 255) as u8;
                    }
                }
            }
        }
        width / self.k
    }

    /// Like `text`, but shortened with an ellipsis to fit `max`.
    pub fn text_fit(&mut self, text: &str, x: f32, y: f32, size: f32, w: Weight, a: Align, c: Rgba, max: f32) -> f32 {
        if self.width(text, w, size) <= max {
            return self.text(text, x, y, size, w, a, c);
        }
        let mut cut: Vec<char> = text.chars().collect();
        while cut.pop().is_some() {
            let s: String = cut.iter().collect::<String>().trim_end().to_string() + "…";
            if self.width(&s, w, size) <= max {
                return self.text(&s, x, y, size, w, a, c);
            }
        }
        0.0
    }
}

pub fn rounded(a: Area, r: [f32; 4]) -> Option<Path> {
    let m = (a.w.min(a.h) / 2.0).max(0.0);
    let [tl, tr, br, bl] = r.map(|v| v.min(m));
    const K: f32 = 0.447_715; // 1 - 0.552285, the distance of a control point from the corner
    let mut p = PathBuilder::new();
    let (x0, y0, x1, y1) = (a.x, a.y, a.right(), a.bottom());
    p.move_to(x0 + tl, y0);
    p.line_to(x1 - tr, y0);
    p.cubic_to(x1 - tr * K, y0, x1, y0 + tr * K, x1, y0 + tr);
    p.line_to(x1, y1 - br);
    p.cubic_to(x1, y1 - br * K, x1 - br * K, y1, x1 - br, y1);
    p.line_to(x0 + bl, y1);
    p.cubic_to(x0 + bl * K, y1, x0, y1 - bl * K, x0, y1 - bl);
    p.line_to(x0, y0 + tl);
    p.cubic_to(x0, y0 + tl * K, x0 + tl * K, y0, x0 + tl, y0);
    p.close();
    p.finish()
}

pub fn polyline(pts: &[(f32, f32)]) -> Option<Path> {
    let mut p = PathBuilder::new();
    for (i, (x, y)) in pts.iter().enumerate() {
        if i == 0 {
            p.move_to(*x, *y)
        } else {
            p.line_to(*x, *y)
        }
    }
    p.finish()
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Icon {
    Home,
    Files,
    Settings,
    Close,
    Minimize,
    Right,
    Down,
    Replay,
    Save,
    Shot,
    Mic,
    MicOff,
    Folder,
    Trash,
    Play,
    Picture,
    Stats,
    Back,
    Pencil,
    Full,
    Turn,
    Split,
    Before,
    Behind,
    Pause,
    Undo,
    Redo,
    Plus,
    Text,
    Smile,
}

/// Line icons on a 24 unit grid, centred on (x, y).
pub fn icon(c: &mut Canvas, i: Icon, x: f32, y: f32, size: f32, col: Rgba) {
    let s = size / 24.0;
    let w = 1.7 * s;
    let p = |px: f32, py: f32| (x + (px - 12.0) * s, y + (py - 12.0) * s);
    let l = |c: &mut Canvas, pts: &[(f32, f32)]| {
        let v: Vec<_> = pts.iter().map(|(a, b)| p(*a, *b)).collect();
        c.line(&v, w, col)
    };
    let boxed = |c: &mut Canvas, bx: f32, by: f32, bw: f32, bh: f32, r: f32| {
        let (ax, ay) = p(bx, by);
        if let Some(path) = rounded(Area::new(ax, ay, bw * s, bh * s), [r * s; 4]) {
            c.stroke(&path, w, col)
        }
    };
    let arc = |c: &mut Canvas, cx: f32, cy: f32, r: f32, from: f32, to: f32| {
        let n = 28;
        let v: Vec<_> = (0..=n)
            .map(|k| {
                let a = (from + (to - from) * k as f32 / n as f32).to_radians();
                p(cx + r * a.cos(), cy + r * a.sin())
            })
            .collect();
        c.line(&v, w, col)
    };
    match i {
        Icon::Home => {
            l(c, &[(9.5, 20.0), (4.0, 20.0), (4.0, 10.0), (12.0, 3.5), (20.0, 10.0), (20.0, 20.0), (14.5, 20.0), (14.5, 14.0), (9.5, 14.0), (9.5, 20.0)]);
        }
        Icon::Files => {
            boxed(c, 3.0, 5.0, 18.0, 14.0, 2.6);
            l(c, &[(10.2, 9.2), (14.6, 12.0), (10.2, 14.8), (10.2, 9.2)]);
        }
        Icon::Settings => {
            l(c, &[(3.5, 7.5), (12.6, 7.5)]);
            l(c, &[(18.0, 7.5), (20.5, 7.5)]);
            l(c, &[(3.5, 16.5), (6.0, 16.5)]);
            l(c, &[(11.4, 16.5), (20.5, 16.5)]);
            arc(c, 15.3, 7.5, 2.7, 0.0, 360.0);
            arc(c, 8.7, 16.5, 2.7, 0.0, 360.0);
        }
        Icon::Close => {
            l(c, &[(6.5, 6.5), (17.5, 17.5)]);
            l(c, &[(17.5, 6.5), (6.5, 17.5)]);
        }
        Icon::Minimize => l(c, &[(6.0, 12.0), (18.0, 12.0)]),
        Icon::Right => l(c, &[(9.5, 6.0), (15.5, 12.0), (9.5, 18.0)]),
        Icon::Down => l(c, &[(6.0, 9.5), (12.0, 15.5), (18.0, 9.5)]),
        Icon::Replay => {
            arc(c, 12.0, 12.0, 8.0, -60.0, 235.0);
            l(c, &[(16.4, 9.0), (16.0, 5.1), (19.8, 4.4)]);
            l(c, &[(12.0, 8.0), (12.0, 12.4), (15.0, 14.0)]);
        }
        Icon::Save => {
            l(c, &[(12.0, 4.0), (12.0, 15.0)]);
            l(c, &[(7.5, 10.7), (12.0, 15.2), (16.5, 10.7)]);
            l(c, &[(4.5, 16.0), (4.5, 20.0), (19.5, 20.0), (19.5, 16.0)]);
        }
        Icon::Shot => {
            l(c, &[(8.0, 6.5), (9.4, 4.5), (14.6, 4.5), (16.0, 6.5)]);
            boxed(c, 3.0, 6.5, 18.0, 13.0, 2.6);
            arc(c, 12.0, 13.0, 3.4, 0.0, 360.0);
        }
        Icon::Mic | Icon::MicOff => {
            boxed(c, 9.0, 3.0, 6.0, 11.0, 3.0);
            arc(c, 12.0, 11.0, 6.6, 0.0, 180.0);
            l(c, &[(12.0, 17.6), (12.0, 21.0)]);
            if i == Icon::MicOff {
                l(c, &[(4.0, 4.0), (20.0, 20.0)]);
            }
        }
        Icon::Folder => {
            l(c, &[(3.5, 18.5), (3.5, 5.5), (9.4, 5.5), (11.6, 8.0), (20.5, 8.0), (20.5, 18.5), (3.5, 18.5)]);
        }
        Icon::Picture => {
            boxed(c, 3.0, 4.5, 18.0, 15.0, 2.6);
            l(c, &[(3.6, 16.4), (9.0, 11.2), (13.2, 15.2), (15.8, 13.0), (20.4, 16.8)]);
            arc(c, 15.6, 8.8, 1.3, 0.0, 360.0);
        }
        Icon::Stats => {
            l(c, &[(4.0, 20.0), (20.0, 20.0)]);
            l(c, &[(6.5, 16.0), (6.5, 12.0)]);
            l(c, &[(12.0, 16.0), (12.0, 4.5)]);
            l(c, &[(17.5, 16.0), (17.5, 8.5)]);
        }
        Icon::Back => l(c, &[(14.5, 6.0), (8.5, 12.0), (14.5, 18.0)]),
        Icon::Pencil => {
            l(c, &[(4.5, 19.5), (5.5, 15.0), (16.0, 4.5), (19.5, 8.0), (9.0, 18.5), (4.5, 19.5), (5.5, 15.0)]);
            l(c, &[(13.5, 7.0), (17.0, 10.5)]);
        }
        Icon::Full => boxed(c, 5.0, 5.0, 14.0, 14.0, 2.0),
        Icon::Turn => {
            arc(c, 12.0, 12.0, 7.5, -20.0, 270.0);
            l(c, &[(12.0, 1.0), (15.8, 4.5), (12.0, 8.0)]);
        }
        Icon::Split => {
            l(c, &[(12.0, 3.5), (12.0, 20.5)]);
            l(c, &[(8.5, 7.0), (4.0, 7.0), (4.0, 17.0), (8.5, 17.0)]);
            l(c, &[(15.5, 7.0), (20.0, 7.0), (20.0, 17.0), (15.5, 17.0)]);
        }
        Icon::Before => {
            l(c, &[(9.0, 3.5), (9.0, 20.5)]);
            l(c, &[(12.5, 7.0), (20.0, 7.0), (20.0, 17.0), (12.5, 17.0)]);
        }
        Icon::Behind => {
            l(c, &[(15.0, 3.5), (15.0, 20.5)]);
            l(c, &[(11.5, 7.0), (4.0, 7.0), (4.0, 17.0), (11.5, 17.0)]);
        }
        Icon::Pause => {
            l(c, &[(9.0, 6.5), (9.0, 17.5)]);
            l(c, &[(15.0, 6.5), (15.0, 17.5)]);
        }
        Icon::Undo => {
            l(c, &[(8.5, 5.0), (4.5, 9.0), (8.5, 13.0)]);
            l(c, &[(4.5, 9.0), (14.0, 9.0)]);
            arc(c, 14.0, 13.5, 4.5, -90.0, 90.0);
            l(c, &[(14.0, 18.0), (9.0, 18.0)]);
        }
        Icon::Redo => {
            l(c, &[(15.5, 5.0), (19.5, 9.0), (15.5, 13.0)]);
            l(c, &[(19.5, 9.0), (10.0, 9.0)]);
            arc(c, 10.0, 13.5, 4.5, 90.0, 270.0);
            l(c, &[(10.0, 18.0), (15.0, 18.0)]);
        }
        Icon::Plus => {
            l(c, &[(12.0, 5.0), (12.0, 19.0)]);
            l(c, &[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::Text => {
            l(c, &[(5.0, 8.0), (5.0, 5.0), (19.0, 5.0), (19.0, 8.0)]);
            l(c, &[(12.0, 5.0), (12.0, 19.0)]);
            l(c, &[(9.5, 19.0), (14.5, 19.0)]);
        }
        Icon::Smile => {
            arc(c, 12.0, 12.0, 8.5, 0.0, 360.0);
            arc(c, 12.0, 12.5, 4.3, 20.0, 160.0);
            arc(c, 9.0, 9.7, 0.6, 0.0, 360.0);
            arc(c, 15.0, 9.7, 0.6, 0.0, 360.0);
        }
        Icon::Trash => {
            l(c, &[(4.5, 7.0), (19.5, 7.0)]);
            l(c, &[(9.0, 7.0), (9.0, 4.5), (15.0, 4.5), (15.0, 7.0)]);
            l(c, &[(6.5, 7.0), (7.3, 20.0), (16.7, 20.0), (17.5, 7.0)]);
        }
        Icon::Play => {
            let v: Vec<_> = [(9.0, 7.0), (17.0, 12.0), (9.0, 17.0), (9.0, 7.0)].iter().map(|(a, b)| p(*a, *b)).collect();
            if let Some(path) = polyline(&v) {
                c.fill(&path, col);
                c.stroke(&path, w, col);
            }
        }
    }
}

/// Something is being done: a turning arc.
pub fn spinner(c: &mut Canvas, x: f32, y: f32, r: f32, turn: f32, col: Rgba) {
    let v: Vec<_> = (0..=24)
        .map(|n| {
            let a = (turn + 260.0 * n as f32 / 24.0).to_radians();
            (x + r * a.cos(), y + r * a.sin())
        })
        .collect();
    c.line(&v, 1.7, col);
}

/// The mark: a film reel. `turn` rotates it, in degrees.
pub fn reel(c: &mut Canvas, x: f32, y: f32, r: f32, turn: f32, col: Rgba) {
    let w = (r * 0.115).max(1.1);
    c.ring(x, y, r - w / 2.0, w, col);
    c.disc(x, y, r * 0.1, col);
    for k in 0..3 {
        let a = (turn + 120.0 * k as f32 - 90.0).to_radians();
        c.ring(x + a.cos() * r * 0.5, y + a.sin() * r * 0.5, r * 0.215, w, col);
    }
}
