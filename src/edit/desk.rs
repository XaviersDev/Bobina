//! The page on which films are cut: what it holds, what it looks like and what a click on it does.

use super::look::{self, Mark, Shape, Style, What, EMOJI, INKS, SHAPES, STYLES};
use super::play::Player;
use super::source::Source;
use super::write::{Piece, Progress};
use crate::encoder::Gpu;
use crate::gfx::{icon, rounded, Align, Area, Canvas, Fonts, Icon, Rgba, Weight, *};
use crate::text::Texts;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;

pub const W: f32 = 980.0;
pub const H: f32 = 686.0;

const BOX: Area = Area { x: 138.0, y: 52.0, w: 704.0, h: 396.0 };
/// What can be added, one below the other.
const RAIL: Area = Area { x: 8.0, y: 52.0, w: 76.0, h: 58.0 };
/// The middles of the rows below the film: playing, and what can be done with what is chosen.
const PLAY: f32 = 469.0;
const TOOLS: f32 = 510.0;
const RULER: f32 = 535.0;
const LINE_Y: f32 = 557.0;
const LINE_H: f32 = 52.0;
const MARK_H: f32 = 20.0;
const LANES: usize = 3;
const PAD: f32 = 16.0;
/// The slider for the scale of the line.
const SCALE: Area = Area { x: W - 148.0, y: TOOLS - 14.0, w: 96.0, h: 28.0 };
/// Shorter than this nothing is made by dragging, in seconds.
const LEAST: f64 = 0.1;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Plan {
    pub pieces: Vec<Piece>,
    pub marks: Vec<Mark>,
}

pub struct Film {
    pub src: Arc<Source>,
    /// Small pictures by the number of their frame, in order.
    pub stills: Vec<(usize, Pixmap)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    None,
    Piece(usize),
    Mark(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Move,
    Back,
    Save,
    Minimize,
    Close,
    Play,
    Split,
    Before,
    Behind,
    Delete,
    Undo,
    Redo,
    Text,
    Picture,
    Video,
    Stickers,
    Shape(usize),
    Emoji(usize),
    Style(usize),
    Ink(usize),
    /// The scale of the line, by a step or by its slider.
    Wider,
    Closer,
    Scale,
    /// Between the stickers.
    Card,
    View(usize),
    Handle(usize),
    Empty,
    Ruler,
    Piece(usize),
    Left(usize),
    Right(usize),
    Mark(usize),
    Begin(usize),
    End(usize),
}

/// What only the window itself can do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Ask {
    Move,
    Back,
    Save,
    Minimize,
    Close,
    Picture,
    Video,
}

struct Grip {
    what: Do,
    from: (f32, f32),
    /// How things were before.
    was: Plan,
    at: f64,
    moved: bool,
    /// It was chosen before already.
    again: bool,
}

pub struct Desk {
    pub name: String,
    pub films: Vec<Film>,
    pub plan: Plan,
    past: Vec<Plan>,
    next: Vec<Plan>,
    pub at: f64,
    pub playing: bool,
    /// The piece that is running.
    on: usize,
    pub pick: Pick,
    zoom: f64,
    left: f64,
    pub mouse: Option<(f32, f32)>,
    grip: Option<Grip>,
    hits: Vec<(Area, Do)>,
    stickers: bool,
    /// The chosen text is being written.
    writing: bool,
    /// Letters before the caret, and whether the text is one to be replaced by the first key.
    caret: usize,
    fresh: bool,
    typing: bool,
    /// The picture and the film it is from.
    pub picture: Option<(usize, Pixmap)>,
    drawn: Vec<(Mark, u32, Pixmap)>,
    signs: HashMap<(usize, u32), Pixmap>,
    pub saving: Option<Arc<Progress>>,
    pub notice: Option<String>,
    /// To show films with. Without it only the plan can be worked on.
    pub show: Option<(Gpu, HWND, u32)>,
    players: Vec<Option<Player>>,
    pub k: f32,
}

/// The largest area of a shape in the middle of another.
fn fit((w, h): (u32, u32), a: Area) -> Area {
    let k = (a.w / w.max(1) as f32).min(a.h / h.max(1) as f32);
    let (w, h) = (w as f32 * k, h as f32 * k);
    Area::new(a.x + (a.w - w) / 2.0, a.y + (a.h - h) / 2.0, w, h)
}

fn length(films: &[Film], p: &Piece) -> f64 {
    let s = &films[p.src].src;
    s.seconds(p.frames.end) - s.seconds(p.frames.start)
}

/// Takes a stretch of time out from under the marks.
fn shrink(marks: &mut Vec<Mark>, gone: Range<f64>) {
    let go = |t: f64| if t <= gone.start { t } else if t >= gone.end { t - (gone.end - gone.start) } else { gone.start };
    marks.iter_mut().for_each(|m| m.time = go(m.time.start)..go(m.time.end));
    marks.retain(|m| m.time.end - m.time.start > 0.02);
}

fn grow(marks: &mut [Mark], at: f64, by: f64) {
    for m in marks {
        if m.time.start >= at - 1e-6 {
            m.time.start += by;
        }
        if m.time.end > at + 1e-6 {
            m.time.end += by;
        }
    }
}

fn clock(t: f64) -> String {
    let c = (t.max(0.0) * 100.0 + 0.5) as u64;
    format!("{}:{:02}.{:02}", c / 6000, c / 100 % 60, c % 100)
}

impl Desk {
    pub fn new(name: String, src: Source) -> Self {
        let plan = Plan { pieces: vec![Piece { src: 0, frames: 0..src.frames() }], marks: Vec::new() };
        Self {
            name,
            films: vec![Film { src: Arc::new(src), stills: Vec::new() }],
            plan,
            past: Vec::new(),
            next: Vec::new(),
            at: 0.0,
            playing: false,
            on: 0,
            // With its edges to be seen it is clear where to begin.
            pick: Pick::Piece(0),
            zoom: 1.0,
            left: 0.0,
            mouse: None,
            grip: None,
            hits: Vec::new(),
            stickers: false,
            writing: false,
            caret: 0,
            fresh: false,
            typing: false,
            picture: None,
            drawn: Vec::new(),
            signs: HashMap::new(),
            saving: None,
            notice: None,
            show: None,
            players: vec![None],
            k: 1.0,
        }
    }

    // ---- the plan

    pub fn len(&self) -> f64 {
        self.plan.pieces.iter().map(|p| length(&self.films, p)).sum()
    }

    fn start(&self, n: usize) -> f64 {
        self.plan.pieces[..n].iter().map(|p| length(&self.films, p)).sum()
    }

    /// The piece and the frame of its film at a moment.
    fn find(&self, t: f64) -> (usize, usize) {
        let mut begin = 0.0;
        for (n, p) in self.plan.pieces.iter().enumerate() {
            let long = length(&self.films, p);
            if t < begin + long - 1e-6 || n + 1 == self.plan.pieces.len() {
                let s = &self.films[p.src].src;
                let f = s.frame_at(t - begin + s.seconds(p.frames.start) + 1e-6);
                return (n, f.clamp(p.frames.start, p.frames.end - 1));
            }
            begin += long;
        }
        (0, 0)
    }

    fn when(&self, n: usize, frame: usize) -> f64 {
        let p = &self.plan.pieces[n];
        let s = &self.films[p.src].src;
        self.start(n) + s.seconds(frame) - s.seconds(p.frames.start)
    }

    fn keep(&mut self) {
        let now = self.plan.clone();
        self.remember(now);
    }

    fn remember(&mut self, was: Plan) {
        if self.past.last() != Some(&was) {
            self.past.push(was);
            if self.past.len() > 200 {
                self.past.remove(0);
            }
        }
        self.next.clear();
    }

    fn turn(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.past, &mut self.next) } else { (&mut self.next, &mut self.past) };
        while let Some(p) = from.pop() {
            if p != self.plan {
                to.push(std::mem::replace(&mut self.plan, p));
                break;
            }
        }
        self.pick = Pick::None;
        (self.typing, self.writing) = (false, false);
        self.settle();
    }

    /// After every change: nothing may point to what is gone.
    fn settle(&mut self) {
        let len = self.len();
        self.at = self.at.clamp(0.0, len);
        match self.pick {
            Pick::Piece(n) if n >= self.plan.pieces.len() => self.pick = Pick::None,
            Pick::Mark(n) if n >= self.plan.marks.len() => self.pick = Pick::None,
            _ => {}
        }
        self.jump(self.at);
    }

    fn split(&mut self) {
        let (n, f) = self.find(self.at);
        if f == self.plan.pieces[n].frames.start {
            return;
        }
        self.keep();
        let p = &mut self.plan.pieces[n];
        let rest = Piece { src: p.src, frames: f..p.frames.end };
        p.frames.end = f;
        self.plan.pieces.insert(n + 1, rest);
        self.pick = Pick::Piece(n + 1);
        self.settle();
    }

    /// Cuts off what lies in the piece before the line, or behind it.
    fn trim(&mut self, before: bool) {
        let (n, f) = self.find(self.at);
        let r = self.plan.pieces[n].frames.clone();
        let (start, now, end) = (self.start(n), self.when(n, f), self.start(n + 1));
        if f == r.start {
            return;
        }
        self.keep();
        if before {
            self.plan.pieces[n].frames.start = f;
            shrink(&mut self.plan.marks, start..now);
            self.at = start;
        } else {
            self.plan.pieces[n].frames.end = f;
            shrink(&mut self.plan.marks, now..end);
        }
        self.settle();
    }

    fn delete(&mut self) {
        match self.pick {
            Pick::Mark(n) => {
                self.keep();
                self.plan.marks.remove(n);
                self.pick = Pick::None;
            }
            Pick::Piece(n) if self.plan.pieces.len() > 1 => {
                self.keep();
                let gone = self.start(n)..self.start(n + 1);
                self.plan.pieces.remove(n);
                shrink(&mut self.plan.marks, gone.clone());
                self.at = if self.at >= gone.end { self.at - (gone.end - gone.start) } else { self.at.min(gone.start) };
                self.pick = Pick::None;
            }
            _ => return,
        }
        (self.typing, self.writing) = (false, false);
        self.settle();
    }

    fn add(&mut self, what: What, size: f32, t: &Texts) {
        self.keep();
        let len = self.len();
        let from = self.find(self.at);
        let from = self.when(from.0, from.1).min((len - 1.0).max(0.0));
        let text = matches!(what, What::Text(_));
        let m = Mark { what, time: from..(from + 3.0).min(len), x: 0.5, y: 0.5, size, ink: if text { 0 } else { 2 }, style: Style::Outline };
        self.plan.marks.push(m);
        self.pick = Pick::Mark(self.plan.marks.len() - 1);
        self.stickers = false;
        (self.fresh, self.writing) = (text, text);
        self.typing = false;
        self.caret = t.text.chars().count();
        // It has to be seen that it is there.
        self.at = self.at.clamp(from, from + 0.01);
        self.settle();
    }

    pub fn add_picture(&mut self, p: Pixmap, t: &Texts) {
        // Never wider than the film.
        let s = &self.films[self.plan.pieces[0].src].src;
        let most = s.w as f32 / s.h as f32 * p.height() as f32 / p.width() as f32;
        self.add(What::Picture(Arc::new(p)), most.min(0.4), t);
    }

    pub fn add_film(&mut self, src: Source) -> usize {
        self.keep();
        let n = match self.films.iter().position(|f| f.src.path == src.path) {
            Some(n) => n,
            None => {
                self.films.push(Film { src: Arc::new(src), stills: Vec::new() });
                self.players.push(None);
                self.films.len() - 1
            }
        };
        let at = self.len();
        self.plan.pieces.push(Piece { src: n, frames: 0..self.films[n].src.frames() });
        self.pick = Pick::Piece(self.plan.pieces.len() - 1);
        self.zoom = 1.0;
        self.left = 0.0;
        self.jump(at);
        n
    }

    pub fn put_still(&mut self, film: usize, frame: usize, p: Pixmap) {
        let v = &mut self.films[film].stills;
        let at = v.partition_point(|s| s.0 < frame);
        if v.get(at).is_none_or(|s| s.0 != frame) {
            v.insert(at, (frame, p));
        }
    }

    /// How large the small pictures below have to be, in points of the screen.
    pub fn still_size(&self, film: usize) -> (u32, u32) {
        let s = &self.films[film].src;
        let h = (LINE_H * self.k).round();
        (((h * s.w as f32 / s.h as f32).round() as u32).max(2), h as u32)
    }

    /// Lets go of all that is only needed while the page is seen.
    pub fn rest(&mut self) {
        self.playing = false;
        self.show = None;
        self.players.iter_mut().for_each(|p| *p = None);
        self.films.iter_mut().for_each(|f| f.stills = Vec::new());
        (self.drawn, self.signs, self.picture, self.grip, self.mouse) = (Vec::new(), HashMap::new(), None, None, None);
    }

    /// Whether anything was changed since the film was opened.
    pub fn touched(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn gripped(&self) -> Option<Do> {
        self.grip.as_ref().map(|g| g.what)
    }

    /// The marks as times, for the writing of the film.
    pub fn drawn(&self) -> Vec<Mark> {
        let len = self.len();
        let some = |m: &&Mark| m.time.start < len && !matches!(&m.what, What::Text(t) if t.trim().is_empty());
        self.plan.marks.iter().filter(some).cloned().collect()
    }

    // ---- showing it

    fn view(&self) -> Area {
        let s = &self.films[self.plan.pieces[0].src].src;
        fit((s.w, s.h), BOX)
    }

    fn player(&mut self, film: usize) -> Option<&Player> {
        let (gpu, hwnd, msg) = self.show.as_ref()?;
        if self.players[film].is_none() {
            let s = &self.films[film].src;
            let a = fit((s.w, s.h), self.view());
            let size = (((a.w * self.k).round() as u32).max(2), ((a.h * self.k).round() as u32).max(2));
            match Player::new(gpu, &s.path, size, *hwnd, *msg) {
                Ok(p) => self.players[film] = Some(p),
                Err(e) => {
                    tracing::error!("player: {e}");
                    self.show = None;
                }
            }
        }
        self.players[film].as_ref()
    }

    /// Goes to a moment and shows it.
    pub fn jump(&mut self, t: f64) {
        self.at = t.clamp(0.0, self.len());
        let (n, f) = self.find(self.at);
        self.on = n;
        let film = self.plan.pieces[n].src;
        let s = &self.films[film].src;
        // The middle of the frame: at its edge the one beside it might come.
        let to = (s.seconds(f) + s.seconds(f + 1)) / 2.0;
        let playing = self.playing;
        for (i, p) in self.players.iter().enumerate() {
            if let Some(p) = p.as_ref().filter(|_| i != film) {
                p.play(false);
            }
        }
        if let Some(p) = self.player(film) {
            p.seek(to);
            p.play(playing);
        }
    }

    pub fn play(&mut self, on: bool) {
        self.playing = on;
        if on && self.at >= self.len() - 0.02 {
            self.at = 0.0;
        }
        self.jump(self.at);
    }

    /// Something on the page moves by itself.
    pub fn busy(&self) -> bool {
        let film = self.plan.pieces[self.on.min(self.plan.pieces.len() - 1)].src;
        self.playing || self.saving.is_some() || self.players[film].as_ref().is_some_and(|p| p.fault() == 0 && (p.waits.get() || !p.there()))
    }

    /// Takes what the player has. True if there is something new to be seen. An error comes once.
    pub fn tick(&mut self) -> std::result::Result<bool, i32> {
        self.on = self.on.min(self.plan.pieces.len() - 1);
        let film = self.plan.pieces[self.on].src;
        let Some(p) = &self.players[film] else { return Ok(false) };
        if p.fault() != 0 {
            let code = p.fault();
            self.players.iter_mut().for_each(|p| *p = None);
            self.show = None;
            self.playing = false;
            return Err(code);
        }
        p.go();
        let pic = p.picture();
        let mut new = pic.is_some();
        if self.playing && p.there() && !p.waits.get() {
            let now = p.now();
            let piece = self.plan.pieces[self.on].clone();
            let s = self.films[film].src.clone();
            let (from, end) = (s.seconds(piece.frames.start), s.seconds(piece.frames.end));
            let half = (end - s.seconds(piece.frames.end - 1)) / 2.0;
            if now >= end - half {
                match self.plan.pieces.get(self.on + 1).cloned() {
                    None => {
                        self.playing = false;
                        let len = self.len();
                        self.jump(len);
                    }
                    // Cut but not taken apart: it simply runs on.
                    Some(q) if q.src == film && q.frames.start == piece.frames.end => self.on += 1,
                    Some(_) => {
                        let t = self.start(self.on + 1);
                        self.jump(t);
                    }
                }
            } else {
                self.at = self.start(self.on) + (now - from).max(0.0);
            }
            self.follow();
            new = true;
        }
        if let Some(p) = pic {
            self.picture = Some((film, p));
        }
        Ok(new)
    }

    // ---- the line below

    /// Points a second.
    fn pace(&self) -> f64 {
        (W - PAD * 2.0) as f64 / self.len().max(0.5) * self.zoom
    }

    fn x(&self, t: f64) -> f32 {
        PAD + ((t - self.left) * self.pace()) as f32
    }

    fn time(&self, x: f32) -> f64 {
        self.left + (x - PAD) as f64 / self.pace()
    }

    fn bound(&mut self) {
        let seen = (W - PAD * 2.0) as f64 / self.pace();
        self.left = self.left.clamp(0.0, (self.len() - seen).max(0.0));
    }

    fn follow(&mut self) {
        let x = self.x(self.at);
        if x > W - 60.0 || x < PAD {
            self.left = self.at - 60.0 / self.pace();
        }
        self.bound();
    }

    /// The largest scale: ten points for a frame of sixty a second.
    fn most(&self) -> f64 {
        (self.len() * 600.0 / (W - PAD * 2.0) as f64).max(1.0)
    }

    /// Changes the scale so that the moment `t` stays where it is.
    fn scale(&mut self, to: f64, t: f64) {
        let x = self.x(t);
        self.zoom = to.clamp(1.0, self.most());
        self.left = t - (x - PAD) as f64 / self.pace();
        self.bound();
    }

    fn scale_at(&mut self, x: f32) {
        let v = ((x - SCALE.x) / SCALE.w).clamp(0.0, 1.0);
        self.scale(self.most().powf(v as f64), self.at);
    }

    pub fn wheel(&mut self, d: f32, ctrl: bool) {
        let Some((x, y)) = self.mouse else { return };
        if ctrl || y < RULER - 4.0 && y > TOOLS - 20.0 {
            let t = self.time(x);
            self.scale(self.zoom * 1.25f64.powf(d as f64), t);
        } else {
            self.left -= d as f64 * 90.0 / self.pace();
        }
        self.bound();
    }

    /// The rows of the marks, so that none covers another.
    fn lanes(&self) -> Vec<usize> {
        let mut ends = [f64::MIN; LANES];
        let mut order: Vec<usize> = (0..self.plan.marks.len()).collect();
        order.sort_by(|a, b| self.plan.marks[*a].time.start.total_cmp(&self.plan.marks[*b].time.start));
        let mut out = vec![0; order.len()];
        for n in order {
            let m = &self.plan.marks[n];
            let l = (0..LANES).find(|l| ends[*l] <= m.time.start + 1e-6).unwrap_or(LANES - 1);
            ends[l] = ends[l].max(m.time.end);
            out[n] = l;
        }
        out
    }

    // ---- the mouse

    pub fn hit(&self, x: f32, y: f32) -> Option<Do> {
        self.hits.iter().rev().find(|(a, _)| a.has(x, y)).map(|h| h.1)
    }

    fn over(&self, a: Area) -> bool {
        self.grip.is_none() && self.mouse.is_some_and(|(x, y)| a.has(x, y))
    }

    pub fn down(&mut self, x: f32, y: f32) -> Option<Ask> {
        self.mouse = Some((x, y));
        let what = self.hit(x, y)?;
        if self.saving.is_some() && !matches!(what, Do::Save | Do::Move | Do::Minimize | Do::Close) {
            return None;
        }
        if what == Do::Move {
            return Some(Ask::Move);
        }
        if !matches!(what, Do::Shape(_) | Do::Emoji(_) | Do::Card | Do::Stickers) {
            self.stickers = false;
        }
        let at = self.at;
        let again = matches!(what, Do::View(n) if self.pick == Pick::Mark(n));
        self.grip = Some(Grip { what, from: (x, y), was: self.plan.clone(), at, moved: false, again });
        match what {
            Do::Ruler => {
                self.playing = false;
                let t = self.time(x);
                self.jump(t);
            }
            Do::Scale => self.scale_at(x),
            Do::View(n) | Do::Handle(n) | Do::Mark(n) | Do::Begin(n) | Do::End(n) => self.select(Pick::Mark(n)),
            Do::Piece(n) | Do::Left(n) | Do::Right(n) => self.select(Pick::Piece(n)),
            _ => {}
        }
        None
    }

    fn select(&mut self, p: Pick) {
        if self.pick != p {
            self.pick = p;
            self.stickers = false;
            (self.fresh, self.typing, self.writing) = (false, false, false);
        }
    }

    pub fn moved(&mut self, x: f32, y: f32) {
        self.mouse = Some((x, y));
        let Some(g) = &mut self.grip else { return };
        if !g.moved && (x - g.from.0).hypot(y - g.from.1) < 3.0 {
            return;
        }
        g.moved = true;
        let (what, was, from, at) = (g.what, g.was.clone(), g.from, g.at);
        let dt = (x - from.0) as f64 / self.pace();
        let v = self.view();
        match what {
            Do::Ruler => {
                let t = self.time(x);
                self.jump(t);
            }
            Do::Scale => self.scale_at(x),
            Do::View(n) => {
                let (m, w) = (&mut self.plan.marks[n], &was.marks[n]);
                let near = |v: f32| if (v - 0.5).abs() < 0.012 { 0.5 } else { v };
                m.x = near((w.x + (x - from.0) / v.w).clamp(0.0, 1.0));
                m.y = near((w.y + (y - from.1) / v.h).clamp(0.0, 1.0));
            }
            Do::Handle(n) => {
                let w = &was.marks[n];
                let (cx, cy) = (v.x + w.x * v.w, v.y + w.y * v.h);
                let far = |p: (f32, f32)| (p.0 - cx).hypot(p.1 - cy).max(4.0);
                self.plan.marks[n].size = (w.size * far((x, y)) / far(from)).clamp(0.02, 1.5);
            }
            Do::Mark(n) | Do::Begin(n) | Do::End(n) => {
                let len = self.len();
                let w = was.marks[n].time.clone();
                let near = 7.0 / self.pace();
                let snap = |t: f64| if (t - at).abs() < near { at } else { t };
                let t = &mut self.plan.marks[n].time;
                *t = match what {
                    Do::Begin(_) => snap(w.start + dt).clamp(0.0, w.end - LEAST)..w.end,
                    Do::End(_) => w.start..snap(w.end + dt).clamp(w.start + LEAST, len),
                    _ => {
                        let long = w.end - w.start;
                        let a = snap(w.start + dt).clamp(0.0, (len - long).max(0.0));
                        a..a + long
                    }
                };
            }
            Do::Left(n) | Do::Right(n) => {
                self.plan = was;
                let p = self.plan.pieces[n].clone();
                let s = self.films[p.src].src.clone();
                let begin = self.start(n);
                let old = length(&self.films, &p);
                if what == Do::Left(n) {
                    let f = s.frame_at((s.seconds(p.frames.start) + dt).max(0.0)).min(p.frames.end - 1);
                    self.plan.pieces[n].frames.start = f;
                    let new = length(&self.films, &self.plan.pieces[n]);
                    if new < old { shrink(&mut self.plan.marks, begin..begin + old - new) } else { grow(&mut self.plan.marks, begin, new - old) }
                    self.playing = false;
                    self.jump(begin);
                } else {
                    let f = (s.frame_at((s.seconds(p.frames.end) + dt).max(0.0)) + (dt > 0.0) as usize).clamp(p.frames.start + 1, s.frames());
                    self.plan.pieces[n].frames.end = f;
                    let new = length(&self.films, &self.plan.pieces[n]);
                    if new < old { shrink(&mut self.plan.marks, begin + new..begin + old) } else { grow(&mut self.plan.marks, begin + old, new - old) }
                    self.playing = false;
                    let t = self.when(n, f - 1);
                    self.jump(t);
                }
            }
            Do::Piece(n) => {
                // To where its middle would lie among the others.
                let mid = self.time(x);
                self.plan = was;
                let p = self.plan.pieces.remove(n);
                let mut to = 0;
                let mut begin = 0.0;
                for q in &self.plan.pieces {
                    let long = length(&self.films, q);
                    if mid < begin + long / 2.0 {
                        break;
                    }
                    begin += long;
                    to += 1;
                }
                self.plan.pieces.insert(to, p);
                self.pick = Pick::Piece(to);
            }
            _ => {}
        }
    }

    /// Whether this mark is a text that is being written.
    pub fn writes(&self, n: usize) -> bool {
        self.writing && self.pick == Pick::Mark(n)
    }

    /// Puts the caret where the text was clicked.
    fn write_at(&mut self, n: usize, x: f32, y: f32) {
        let v = self.view();
        let m = &self.plan.marks[n];
        if !matches!(m.what, What::Text(_)) {
            return;
        }
        let mut fonts = Fonts::default();
        let Some(p) = m.draw(&mut fonts, v.h) else { return };
        let (left, top) = (v.x + m.x * v.w - p.width() as f32 / 2.0, v.y + m.y * v.h - p.height() as f32 / 2.0);
        self.caret = m.letters(&mut fonts, v.h, (x - left, y - top));
        (self.writing, self.fresh) = (true, false);
    }

    pub fn up(&mut self, x: f32, y: f32, t: &Texts) -> Option<Ask> {
        self.mouse = Some((x, y));
        let g = self.grip.take()?;
        if self.plan != g.was {
            let moved = matches!(g.what, Do::Piece(_));
            self.remember(g.was);
            if moved {
                self.jump(self.at);
            }
        } else if let (Do::View(n), false, true) = (g.what, g.moved, g.again) {
            // As everywhere: a second click on a text is for writing in it.
            self.write_at(n, x, y);
        } else if let (Do::Piece(_), false) = (g.what, g.moved) {
            self.playing = false;
            let t = self.time(x);
            self.jump(t);
        }
        // A button counts only if it was pressed on the same thing.
        if self.hit(x, y) != Some(g.what) {
            return None;
        }
        self.press(g.what, t)
    }

    fn press(&mut self, d: Do, t: &Texts) -> Option<Ask> {
        match d {
            Do::Back => return Some(Ask::Back),
            Do::Save => return Some(Ask::Save),
            Do::Minimize => return Some(Ask::Minimize),
            Do::Close => return Some(Ask::Close),
            Do::Picture => return Some(Ask::Picture),
            Do::Video => return Some(Ask::Video),
            Do::Play => self.play(!self.playing),
            Do::Split => self.split(),
            Do::Before => self.trim(true),
            Do::Behind => self.trim(false),
            Do::Delete => self.delete(),
            Do::Undo => self.turn(true),
            Do::Redo => self.turn(false),
            Do::Wider => self.scale(self.zoom / 1.5, self.at),
            Do::Closer => self.scale(self.zoom * 1.5, self.at),
            Do::Text => self.add(What::Text(t.text.into()), 0.09, t),
            Do::Stickers => self.stickers = !self.stickers,
            Do::Shape(n) => self.add(What::Shape(SHAPES[n]), if SHAPES[n] == Shape::Arrow { 0.16 } else { 0.28 }, t),
            Do::Emoji(n) => self.add(What::Emoji(EMOJI[n]), 0.22, t),
            Do::Style(n) | Do::Ink(n) => {
                if let Pick::Mark(m) = self.pick {
                    self.keep();
                    match d {
                        Do::Style(_) => self.plan.marks[m].style = STYLES[n],
                        _ => self.plan.marks[m].ink = n,
                    }
                }
            }
            Do::Empty => self.select(Pick::None),
            _ => {}
        }
        None
    }

    // ---- the keyboard

    fn words(&self) -> Option<(usize, &String)> {
        let Pick::Mark(n) = self.pick else { return None };
        if !self.writing {
            return None;
        }
        match &self.plan.marks.get(n)?.what {
            What::Text(t) => Some((n, t)),
            _ => None,
        }
    }

    /// Replaces the letters `cut` by `new`.
    fn write(&mut self, cut: Range<usize>, new: &str) {
        let Some((n, t)) = self.words() else { return };
        let mut v: Vec<char> = t.chars().collect();
        let cut = if std::mem::take(&mut self.fresh) { 0..v.len() } else { cut.start.min(v.len())..cut.end.min(v.len()) };
        // All that is typed in one go is taken back in one.
        if !self.typing {
            self.keep();
            self.typing = true;
        }
        let at = cut.start + new.chars().count();
        v.splice(cut, new.chars());
        self.plan.marks[n].what = What::Text(v.into_iter().collect());
        self.caret = at;
    }

    pub fn letter(&mut self, s: &str) -> bool {
        if self.words().is_none() || self.saving.is_some() {
            return false;
        }
        self.write(self.caret..self.caret, s);
        true
    }

    /// Keys by their number in Windows. True if it was used.
    pub fn key(&mut self, vk: u16, ctrl: bool, shift: bool, t: &Texts) -> (bool, Option<Ask>) {
        if self.saving.is_some() {
            return (false, None);
        }
        let step = {
            let (n, f) = self.find(self.at);
            let s = &self.films[self.plan.pieces[n].src].src;
            s.seconds(f + 1) - s.seconds(f)
        };
        let letter = |c: char| ctrl && vk == c as u16;
        if letter('Z') {
            self.turn(!shift);
        } else if letter('Y') {
            self.turn(false);
        } else if letter('S') {
            return (true, Some(Ask::Save));
        } else if vk == 0x1B {
            // Escape
            if self.stickers {
                self.stickers = false;
            } else if self.writing {
                (self.writing, self.fresh, self.typing) = (false, false, false);
            } else {
                self.select(Pick::None);
            }
        } else if let Some(n) = self.words().filter(|_| !ctrl).map(|w| w.1.chars().count()) {
            self.caret = self.caret.min(n);
            let c = self.caret;
            match vk {
                0x08 if c > 0 || self.fresh => self.write(c.saturating_sub(1)..c, ""),
                0x2E => self.write(c..c + 1, ""),
                0x0D => self.write(c..c, "\n"),
                0x25 => (self.caret, self.fresh) = (c.saturating_sub(1), false),
                0x27 => (self.caret, self.fresh) = ((c + 1).min(n), false),
                0x24 => (self.caret, self.fresh) = (0, false),
                0x23 => (self.caret, self.fresh) = (n, false),
                _ => return (false, None),
            }
        } else {
            match vk {
                0x20 => self.play(!self.playing),
                0x53 => self.split(),                    // S
                0x51 | 0xDB => self.trim(true),          // Q [
                0x57 | 0xDD => self.trim(false),         // W ]
                0x2E | 0x08 => self.delete(),
                0x25 | 0x27 => {
                    self.playing = false;
                    let by = if shift { 1.0 } else { step };
                    let (n, f) = self.find(self.at);
                    let now = self.when(n, f);
                    self.jump(if vk == 0x25 { now - by + 1e-4 } else { now + by + 1e-4 });
                    self.follow();
                }
                0x24 => self.jump(0.0),
                0x23 => self.jump(self.len()),
                _ => return (false, None),
            }
            self.follow();
        }
        let _ = t;
        (true, None)
    }

    // ---- what it looks like

    pub fn draw(&mut self, c: &mut Canvas, t: &Texts, hot: Rgba) {
        self.hits.clear();
        self.k = c.k;
        c.clear(BG);
        self.hits.push((Area::new(0.0, 0.0, W, H), Do::Empty));
        self.hits.push((Area::new(0.0, 0.0, W, 50.0), Do::Move));
        self.top(c, t, hot);
        self.film(c, hot);
        self.tools(c, t);
        self.line(c, hot);
        self.rail(c, t);
        if let Some(n) = &self.notice {
            let w = c.width(n, Weight::Medium, 13.0) + 36.0;
            let v = Area::new(BOX.mid().0 - w / 2.0, BOX.bottom() - 52.0, w, 36.0);
            c.round(v, 18.0, Rgba(52, 52, 56, 255));
            c.text(n, v.mid().0, v.y + 22.5, 13.0, Weight::Medium, Align::Center, TEXT);
        }
    }

    fn sign(&mut self, c: &mut Canvas, i: Icon, a: Area, size: f32, on: bool, act: Do) {
        let (x, y) = a.mid();
        let hover = on && self.over(a);
        if hover {
            c.round(a, 8.0, HOVER);
        }
        icon(c, i, x, y, size, if !on { LINE } else if hover { TEXT } else { DIM });
        if on {
            self.hits.push((a, act));
        }
    }

    fn top(&mut self, c: &mut Canvas, t: &Texts, hot: Rgba) {
        self.sign(c, Icon::Back, Area::new(10.0, 10.0, 32.0, 32.0), 19.0, true, Do::Back);
        self.sign(c, Icon::Minimize, Area::new(W - 74.0, 10.0, 32.0, 32.0), 17.0, true, Do::Minimize);
        self.sign(c, Icon::Close, Area::new(W - 42.0, 10.0, 32.0, 32.0), 17.0, true, Do::Close);
        let w = c.width(t.save, Weight::Medium, 13.5).max(56.0) + 32.0;
        let a = Area::new(W - 88.0 - w, 10.0, w, 32.0);
        c.text_fit(&self.name.clone(), 52.0, 31.0, 14.0, Weight::Medium, Align::Left, TEXT, a.x - 80.0);
        if let Some(p) = &self.saving {
            let done = p.done.load(Ordering::Relaxed) as f32 / 1000.0;
            c.round(a, 16.0, LINE);
            c.round(Area::new(a.x, a.y, (a.w * done).max(32.0), a.h), 16.0, hot.alpha(0.55));
            let label = if self.over(a) { t.cancel.to_string() } else { format!("{}%", (done * 100.0) as u32) };
            c.text(&label, a.mid().0, a.y + 21.0, 13.5, Weight::Medium, Align::Center, TEXT);
        } else {
            c.round(a, 16.0, if self.over(a) { hot.mix(TEXT, 0.12) } else { hot });
            c.text(t.save, a.mid().0, a.y + 21.0, 13.5, Weight::Medium, Align::Center, hot.ink());
        }
        self.hits.push((a, Do::Save));
    }

    fn film(&mut self, c: &mut Canvas, hot: Rgba) {
        let v = self.view();
        c.rect(v, Rgba(0, 0, 0, 255));
        if let Some((film, p)) = &self.picture {
            let s = &self.films[*film].src;
            let a = fit((s.w, s.h), v);
            // A point more: the edges of the picture are rounded.
            c.stamp(p, Area::new(a.x, a.y, a.w + 1.0, a.h + 1.0));
        }
        let tall = v.h * c.k;
        let len = self.len();
        let now = self.at.min(len - 0.001);
        // Pictures of marks that are no longer there.
        let marks = std::mem::take(&mut self.plan.marks);
        self.drawn.retain(|d| marks.iter().any(|m| same(m, &d.0)));
        let mut guide = (false, false);
        for (n, m) in marks.iter().enumerate() {
            if !m.time.contains(&now) {
                continue;
            }
            let key = tall as u32;
            if !self.drawn.iter().any(|d| d.1 == key && same(m, &d.0)) {
                if let Some(p) = m.draw(c.fonts, tall) {
                    self.drawn.push((m.clone(), key, p));
                }
            }
            let Some((_, _, p)) = self.drawn.iter().find(|d| d.1 == key && same(m, &d.0)) else { continue };
            let (w, h) = (p.width() as f32 / c.k, p.height() as f32 / c.k);
            let a = Area::new(v.x + m.x * v.w - w / 2.0, v.y + m.y * v.h - h / 2.0, w, h);
            c.lay(p, a.x, a.y, v);
            // What is small has to be caught too.
            let grab = Area::new(a.x - 6.0, a.y - 6.0, a.w + 12.0, a.h + 12.0);
            self.hits.push((within(grab, v), Do::View(n)));
            if self.pick == Pick::Mark(n) {
                if matches!(self.grip, Some(Grip { what: Do::View(_), moved: true, .. })) {
                    guide = (m.x == 0.5, m.y == 0.5);
                }
                if self.writing {
                    if self.fresh {
                        c.round(a, 3.0, Rgba(255, 255, 255, 56));
                    } else if let Some((x, y, h)) = m.caret(c.fonts, tall, self.caret) {
                        c.rect(within(Area::new(a.x + x / c.k - 1.0, a.y + y / c.k, 2.0, h / c.k), v), hot);
                    }
                }
                let e = Area::new(a.x - 4.0, a.y - 4.0, a.w + 8.0, a.h + 8.0);
                if let Some(p) = rounded(e, [4.0; 4]) {
                    c.stroke(&p, 1.5, TEXT);
                }
                c.disc(e.right(), e.bottom(), 6.5, TEXT);
                c.disc(e.right(), e.bottom(), 4.0, hot);
                self.hits.push((Area::new(e.right() - 11.0, e.bottom() - 11.0, 22.0, 22.0), Do::Handle(n)));
            }
        }
        self.plan.marks = marks;
        if guide.0 {
            c.rect(Area::new(v.mid().0 - 0.5, v.y, 1.0, v.h), hot);
        }
        if guide.1 {
            c.rect(Area::new(v.x, v.mid().1 - 0.5, v.w, 1.0), hot);
        }
    }

    /// What can be added, always in the same place.
    fn rail(&mut self, c: &mut Canvas, t: &Texts) {
        let adds = [(Icon::Files, t.video, Do::Video), (Icon::Text, t.text, Do::Text), (Icon::Smile, t.sticker, Do::Stickers), (Icon::Picture, t.picture, Do::Picture)];
        for (n, (i, name, act)) in adds.into_iter().enumerate() {
            let a = Area::new(RAIL.x, RAIL.y + n as f32 * (RAIL.h + 4.0), RAIL.w, RAIL.h);
            let on = act == Do::Stickers && self.stickers;
            let hover = self.over(a);
            if on || hover {
                c.round(a, 12.0, if on { LINE } else { SHEET });
            }
            let col = if on || hover { TEXT } else { DIM };
            icon(c, i, a.mid().0, a.y + 22.0, 21.0, col);
            let w = c.width(name, Weight::Regular, 11.5);
            let size = 11.5 * ((a.w - 4.0) / w).min(1.0);
            c.text(name, a.mid().0, a.y + 47.0, size, Weight::Regular, Align::Center, col);
            self.hits.push((a, act));
        }
        if self.stickers {
            self.card(c);
        }
    }

    fn card(&mut self, c: &mut Canvas) {
        const SIZE: f32 = 36.0;
        let rows = (SHAPES.len() + EMOJI.len()).div_ceil(6) as f32;
        let a = Area::new(RAIL.right() + 6.0, RAIL.y, SIZE * 6.0 + 16.0, SIZE * rows + 16.0);
        c.round(a, 14.0, Rgba(38, 38, 42, 255));
        self.hits.push((a, Do::Card));
        for n in 0..SHAPES.len() + EMOJI.len() {
            let a = Area::new(a.x + 8.0 + (n % 6) as f32 * SIZE, a.y + 8.0 + (n / 6) as f32 * SIZE, SIZE, SIZE);
            if self.over(a) {
                c.round(a, 8.0, Rgba(66, 66, 72, 255));
            }
            let px = (25.0 * c.k).round() as u32;
            let p = self.signs.entry((n, px)).or_insert_with(|| {
                let m = match SHAPES.get(n) {
                    Some(s) => Mark { what: What::Shape(*s), time: 0.0..1.0, x: 0.0, y: 0.0, size: 1.0, ink: 2, style: Style::Plain },
                    None => return look::emoji(EMOJI[n - SHAPES.len()], px).unwrap_or_else(|| Pixmap::new(1, 1).unwrap()),
                };
                m.draw(c.fonts, px as f32 * 0.8).unwrap_or_else(|| Pixmap::new(1, 1).unwrap())
            });
            let (w, h) = (p.width() as f32 / c.k, p.height() as f32 / c.k);
            c.lay(p, a.mid().0 - w / 2.0, a.mid().1 - h / 2.0, a);
            self.hits.push((a, if n < SHAPES.len() { Do::Shape(n) } else { Do::Emoji(n - SHAPES.len()) }));
        }
    }

    /// A button with its name. Returns where the next one may begin.
    fn chip(&mut self, c: &mut Canvas, x: f32, i: Icon, name: &str, on: bool, act: Do) -> f32 {
        let a = Area::new(x, TOOLS - 16.0, c.width(name, Weight::Medium, 13.0) + 45.0, 32.0);
        if on && self.over(a) {
            c.round(a, 9.0, SHEET);
        }
        let col = if on { TEXT } else { FAINT };
        icon(c, i, a.x + 20.0, TOOLS, 17.0, col);
        c.text(name, a.x + 34.0, TOOLS + 4.5, 13.0, Weight::Medium, Align::Left, col);
        if on {
            self.hits.push((a, act));
        }
        a.right() + 4.0
    }

    fn tools(&mut self, c: &mut Canvas, t: &Texts) {
        let mid = BOX.mid().0;
        let a = Area::new(mid - 18.0, PLAY - 17.0, 36.0, 34.0);
        if self.over(a) {
            c.round(a, 9.0, SHEET);
        }
        icon(c, if self.playing { Icon::Pause } else { Icon::Play }, mid, PLAY, 23.0, TEXT);
        self.hits.push((a, Do::Play));
        let w = c.text(&clock(self.at), BOX.x, PLAY + 5.0, 13.0, Weight::Medium, Align::Left, TEXT);
        c.text(&clock(self.len()), BOX.x + w + 8.0, PLAY + 5.0, 13.0, Weight::Regular, Align::Left, DIM);
        c.rect(Area::new(0.0, PLAY + 20.0, W, 1.0), LINE);

        let y = TOOLS - 16.0;
        self.sign(c, Icon::Undo, Area::new(10.0, y, 32.0, 32.0), 18.0, !self.past.is_empty(), Do::Undo);
        self.sign(c, Icon::Redo, Area::new(44.0, y, 32.0, 32.0), 18.0, !self.next.is_empty(), Do::Redo);
        c.rect(Area::new(85.0, TOOLS - 9.0, 1.0, 18.0), LINE);
        let mut x = 94.0;
        // Only what fits to that which is chosen.
        if let Pick::Mark(n) = self.pick {
            let m = self.plan.marks[n].clone();
            if matches!(m.what, What::Text(_)) {
                x = self.styles(c, &m, x + 4.0) + 10.0;
            }
            if matches!(m.what, What::Text(_) | What::Shape(_)) {
                x = self.inks(c, &m, x) + 6.0;
            }
            self.chip(c, x, Icon::Trash, t.delete, true, Do::Delete);
        } else {
            let (n, f) = self.find(self.at);
            let inside = f > self.plan.pieces[n].frames.start;
            x = self.chip(c, x, Icon::Split, t.split, inside, Do::Split);
            if let Pick::Piece(p) = self.pick {
                x = self.chip(c, x, Icon::Before, t.trim_left, inside && p == n, Do::Before);
                x = self.chip(c, x, Icon::Behind, t.trim_right, inside && p == n, Do::Behind);
                if self.plan.pieces.len() > 1 {
                    self.chip(c, x, Icon::Trash, t.delete, true, Do::Delete);
                }
            }
        }

        let most = self.most();
        self.sign(c, Icon::Minimize, Area::new(SCALE.x - 36.0, y + 2.0, 28.0, 28.0), 15.0, self.zoom > 1.0, Do::Wider);
        self.sign(c, Icon::Plus, Area::new(SCALE.right() + 8.0, y + 2.0, 28.0, 28.0), 15.0, self.zoom < most, Do::Closer);
        let v = if most > 1.0 { (self.zoom.ln() / most.ln()) as f32 } else { 0.0 };
        c.round(Area::new(SCALE.x, TOOLS - 1.0, SCALE.w, 2.0), 1.0, LINE);
        c.disc(SCALE.x + SCALE.w * v, TOOLS, 6.0, TEXT);
        self.hits.push((Area::new(SCALE.x - 6.0, SCALE.y, SCALE.w + 12.0, SCALE.h), Do::Scale));
    }

    fn styles(&mut self, c: &mut Canvas, m: &Mark, mut x: f32) -> f32 {
        for (i, style) in STYLES.into_iter().enumerate() {
            let a = Area::new(x, TOOLS - 16.0, 46.0, 32.0);
            if m.style == style || self.over(a) {
                c.round(a, 9.0, if m.style == style { LINE } else { SHEET });
            }
            let look = Mark { what: What::Text("Aa".into()), style, size: 1.0, ..m.clone() };
            if let Some(p) = look.draw(c.fonts, 19.0 * c.k) {
                let (w, h) = (p.width() as f32 / c.k, p.height() as f32 / c.k);
                c.lay(&p, a.mid().0 - w / 2.0, a.mid().1 - h / 2.0, a);
            }
            self.hits.push((a, Do::Style(i)));
            x += 50.0;
        }
        x
    }

    fn inks(&mut self, c: &mut Canvas, m: &Mark, mut x: f32) -> f32 {
        for (i, ink) in INKS.into_iter().enumerate() {
            let mid = x + 13.0;
            let r = if i == m.ink { 6.5 } else { 8.5 };
            c.disc(mid, TOOLS, r, ink);
            if i == 1 {
                c.ring(mid, TOOLS, r, 1.0, FAINT);
            }
            if i == m.ink {
                c.ring(mid, TOOLS, 9.8, 1.5, TEXT);
            }
            self.hits.push((Area::new(x, TOOLS - 14.0, 26.0, 28.0), Do::Ink(i)));
            x += 26.0;
        }
        x
    }

    fn line(&mut self, c: &mut Canvas, hot: Rgba) {
        self.bound();
        let len = self.len();
        self.hits.push((Area::new(0.0, RULER - 2.0, W, 22.0), Do::Ruler));
        // Marks of time, at least 70 points apart.
        let step = [0.1, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0].into_iter().find(|s| s * self.pace() >= 70.0).unwrap_or(3600.0);
        let mut n = (self.left / step).floor().max(0.0) as u64;
        while n as f64 * step <= len + 1e-6 && self.x(n as f64 * step) < W {
            let (v, x) = (n as f64 * step, self.x(n as f64 * step));
            let s = if step < 1.0 { format!("{}:{:04.1}", v as u64 / 60, v % 60.0) } else { crate::text::clock(v.round() as u64) };
            c.rect(Area::new(x, RULER + 2.0, 1.0, 12.0), LINE);
            if x + 5.0 + c.width(&s, Weight::Regular, 10.5) < W - 4.0 {
                c.text(&s, x + 5.0, RULER + 13.0, 10.5, Weight::Regular, Align::Left, FAINT);
            }
            n += 1;
        }

        let mut begin = 0.0;
        for (n, p) in self.plan.pieces.clone().into_iter().enumerate() {
            let long = length(&self.films, &p);
            let (x0, x1) = (self.x(begin), self.x(begin + long));
            begin += long;
            if x1 < 0.0 || x0 > W {
                continue;
            }
            let a = Area::new(x0 + 1.0, LINE_Y, (x1 - x0 - 2.0).max(1.0), LINE_H);
            c.rect(within(a, Area::new(0.0, 0.0, W, H)), SHEET);
            let f = &self.films[p.src];
            let wide = LINE_H * f.src.w as f32 / f.src.h as f32;
            let first = ((-a.x / wide).floor().max(0.0)) as usize;
            for i in first.. {
                let x = a.x + i as f32 * wide;
                if x >= a.right() || x > W || f.stills.is_empty() {
                    break;
                }
                let t = f.src.seconds(p.frames.start) + (x + wide / 2.0 - a.x).min(a.w) as f64 / self.pace();
                let at = f.src.frame_at(t);
                let k = f.stills.partition_point(|s| s.0 <= at).max(1) - 1;
                // The next picture begins on the same point, without a gap from rounding.
                c.stamp(&f.stills[k].1, Area::new(x, a.y, (wide + 1.0).min(a.right() - x), a.h));
            }
            c.corners(a, 6.0, BG);
            self.hits.push((a, Do::Piece(n)));
            let on = self.pick == Pick::Piece(n);
            if on {
                if let Some(p) = rounded(Area::new(a.x + 1.0, a.y + 1.0, a.w - 2.0, a.h - 2.0), [5.0; 4]) {
                    c.stroke(&p, 2.0, TEXT);
                }
            }
            // Short pieces keep some room to be caught in the middle.
            let edge = (a.w / 4.0).min(9.0);
            for (x, act) in [(a.x, Do::Left(n)), (a.right() - edge, Do::Right(n))] {
                let g = Area::new(x, a.y, edge, a.h);
                if on && a.w > 26.0 {
                    let left = act == Do::Left(n);
                    c.round(Area::new(if left { a.x } else { a.right() - 8.0 }, a.y, 8.0, a.h), 4.0, TEXT);
                    c.round(Area::new(if left { a.x + 3.0 } else { a.right() - 5.0 }, a.mid().1 - 8.0, 2.0, 16.0), 1.0, BG);
                }
                self.hits.push((g, act));
            }
        }

        for (n, l) in self.lanes().into_iter().enumerate() {
            let m = &self.plan.marks[n];
            let (x0, x1) = (self.x(m.time.start), self.x(m.time.end.min(len)));
            if x1 < 0.0 || x0 > W || x1 - x0 < 0.5 {
                continue;
            }
            let a = Area::new(x0 + 1.0, LINE_Y + LINE_H + 5.0 + l as f32 * (MARK_H + 2.0), (x1 - x0 - 2.0).max(3.0), MARK_H);
            let on = self.pick == Pick::Mark(n);
            c.round(a, 5.0, if on { TEXT } else { Rgba(62, 62, 67, 255) });
            let ink = if on { BG } else { TEXT };
            let i = match &m.what {
                What::Text(_) => Icon::Text,
                What::Picture(_) => Icon::Picture,
                _ => Icon::Smile,
            };
            if a.w > 24.0 {
                icon(c, i, a.x + 13.0, a.mid().1, 12.0, ink);
            }
            if let What::Text(s) = &m.what {
                if a.w > 44.0 {
                    c.text_fit(&s.replace('\n', " "), a.x + 24.0, a.y + 14.0, 11.0, Weight::Medium, Align::Left, ink, a.w - 32.0);
                }
            }
            let edge = (a.w / 4.0).min(8.0);
            self.hits.push((a, Do::Mark(n)));
            self.hits.push((Area::new(a.x - 2.0, a.y, edge + 2.0, a.h), Do::Begin(n)));
            self.hits.push((Area::new(a.right() - edge, a.y, edge + 2.0, a.h), Do::End(n)));
        }

        let x = self.x(self.at);
        if (0.0..W).contains(&x) {
            // Down to the lowest mark, so that it can be seen what it meets.
            let rows = self.lanes().into_iter().max().map_or(0.0, |l| (l + 1) as f32 * (MARK_H + 2.0) + 2.0);
            c.rect(Area::new(x - 1.0, RULER + 6.0, 2.0, LINE_Y + LINE_H + 4.0 + rows - RULER - 6.0), hot);
            c.round(Area::new(x - 5.0, RULER, 10.0, 12.0), 3.0, hot);
            self.hits.push((Area::new(x - 7.0, RULER - 3.0, 14.0, 20.0), Do::Ruler));
        }
        // Where in the whole the visible part lies.
        if self.zoom > 1.001 {
            let all = (W - PAD * 2.0) as f64;
            let w = (all / self.zoom).max(24.0);
            let part = self.left / (len - len / self.zoom).max(1e-9);
            c.round(Area::new(PAD + ((all - w) * part.clamp(0.0, 1.0)) as f32, H - 6.0, w as f32, 3.0), 1.5, LINE);
        }
    }
}

fn within(a: Area, v: Area) -> Area {
    let (x0, y0) = (a.x.max(v.x), a.y.max(v.y));
    Area::new(x0, y0, (a.right().min(v.right()) - x0).max(0.0), (a.bottom().min(v.bottom()) - y0).max(0.0))
}

/// Whether two marks look the same, wherever they are.
fn same(a: &Mark, b: &Mark) -> bool {
    let what = match (&a.what, &b.what) {
        (What::Picture(a), What::Picture(b)) => Arc::ptr_eq(a, b),
        (a, b) => a == b,
    };
    what && a.size == b.size && a.ink == b.ink && a.style == b.style
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::cut::tests::film;

    fn desk() -> Desk {
        let order: Vec<i64> = (0..600).collect();
        Desk::new("a".into(), film(&order, &[0, 60, 120, 180, 240, 300, 360, 420, 480, 540]))
    }

    fn texts() -> &'static Texts {
        crate::text::pick("en")
    }

    #[test]
    fn pieces_are_cut_taken_out_and_brought_back() {
        let mut d = desk();
        assert_eq!(d.len(), 10.0);
        d.jump(2.0);
        d.split();
        d.jump(4.0);
        d.split();
        assert_eq!(d.plan.pieces.iter().map(|p| p.frames.clone()).collect::<Vec<_>>(), [0..120, 120..240, 240..600]);
        d.add(What::Text("a".into()), 0.1, texts());
        assert_eq!(d.plan.marks[0].time, 4.0..7.0);
        d.pick = Pick::Piece(1);
        d.delete();
        assert_eq!((d.len(), d.plan.marks[0].time.clone()), (8.0, 2.0..5.0));
        assert!((d.at - 2.0).abs() < 0.02);
        // The frame that is shown now is the one behind the gap.
        assert_eq!(d.find(2.0), (1, 240));
        d.turn(true);
        assert_eq!((d.plan.pieces.len(), d.plan.marks[0].time.clone()), (3, 4.0..7.0));
        d.turn(false);
        assert_eq!(d.plan.pieces.len(), 2);
        // Nothing is chosen, so nothing goes. And the last one stays.
        d.delete();
        assert_eq!(d.plan.pieces.len(), 2);
        d.pick = Pick::Piece(1);
        d.delete();
        d.pick = Pick::Piece(0);
        d.delete();
        assert_eq!(d.plan.pieces.len(), 1);
    }

    #[test]
    fn both_sides_of_the_line_can_be_cut_off() {
        let mut d = desk();
        d.jump(3.0);
        d.trim(true);
        assert_eq!((d.plan.pieces[0].frames.clone(), d.at), (180..600, 0.0));
        d.jump(1.0);
        d.trim(false);
        assert_eq!(d.plan.pieces[0].frames, 180..240);
        assert_eq!(d.len(), 1.0);
    }

    #[test]
    fn edges_and_marks_are_dragged() {
        let mut d = desk();
        let mut pix = Pixmap::new(W as u32, H as u32).unwrap();
        let mut fonts = Fonts::default();
        let mut draw = |d: &mut Desk| d.draw(&mut Canvas::new(&mut pix, &mut fonts, 1.0), texts(), RED);
        draw(&mut d);
        let y = LINE_Y + 20.0;
        // The left edge by a tenth of the whole.
        let (a, b) = (d.x(0.0) + 3.0, d.x(1.0) + 3.0);
        d.down(a, y);
        d.moved(b, y);
        d.up(b, y, texts());
        assert_eq!(d.plan.pieces[0].frames, 60..600);
        draw(&mut d);
        // And back out again.
        let a = d.x(0.0) + 3.0;
        d.down(a, y);
        d.moved(a - 40.0, y);
        d.up(a - 40.0, y, texts());
        assert!(d.plan.pieces[0].frames.start < 60);
        d.turn(true);
        d.turn(true);
        assert_eq!(d.plan.pieces[0].frames, 0..600);
        d.add(What::Shape(Shape::Ring), 0.3, texts());
        draw(&mut d);
        let v = d.view();
        d.down(v.mid().0, v.mid().1);
        d.moved(v.mid().0 + v.w / 4.0, v.mid().1);
        d.up(v.mid().0 + v.w / 4.0, v.mid().1, texts());
        assert!((d.plan.marks[0].x - 0.75).abs() < 0.01 && d.plan.marks[0].y == 0.5);
    }

    #[test]
    fn typing_replaces_the_first_text() {
        let mut d = desk();
        d.press(Do::Text, texts());
        for c in ["H", "i"] {
            assert!(d.letter(c));
        }
        d.key(0x0D, false, false, texts());
        d.letter("x");
        d.key(0x25, false, false, texts());
        d.key(0x08, false, false, texts());
        assert_eq!(d.plan.marks[0].what, What::Text("Hix".into()));
        // All of it is one step.
        d.turn(true);
        assert_eq!(d.plan.marks[0].what, What::Text(texts().text.into()));
    }

    #[test]
    fn a_second_click_on_a_text_is_for_writing() {
        let mut d = desk();
        let mut pix = Pixmap::new(W as u32, H as u32).unwrap();
        let mut fonts = Fonts::default();
        let mut draw = |d: &mut Desk| d.draw(&mut Canvas::new(&mut pix, &mut fonts, 1.0), texts(), RED);
        d.press(Do::Text, texts());
        d.letter("abc");
        draw(&mut d);
        // Beside it: nothing is chosen any more.
        d.down(300.0, 80.0);
        d.up(300.0, 80.0, texts());
        assert_eq!(d.pick, Pick::None);
        let (x, y) = d.view().mid();
        for writing in [false, true] {
            draw(&mut d);
            d.down(x, y);
            d.up(x, y, texts());
            assert_eq!((d.pick, d.writing), (Pick::Mark(0), writing));
        }
        // Without writing the keys are for the film.
        d.key(0x1B, false, false, texts());
        assert!(!d.letter("x"));
        d.key(0x2E, false, false, texts());
        assert!(d.plan.marks.is_empty());
    }

    /// With BOBINA_VIEW set, leaves pictures of the page there.
    #[test]
    fn pictures_of_the_page() {
        let Some(to) = std::env::var_os("BOBINA_VIEW").filter(|d| !d.is_empty()).map(std::path::PathBuf::from) else { return };
        let mut fonts = Fonts::default();
        let mut d = desk();
        let s = d.films[0].src.clone();
        let mut s = Arc::try_unwrap(s).unwrap_or_else(|a| Source { path: a.path.clone(), codec: a.codec, w: 1920, h: 1080, header: vec![], prefix: 4, video: a.video.clone(), sound: vec![], shown: a.shown.clone(), rank: a.rank.clone() });
        (s.w, s.h) = (1920, 1080);
        d.films[0].src = Arc::new(s);
        d.name = "2026-12-27 07-31-50".into();
        let back = to.join("back.png");
        if let Ok(p) = Pixmap::load_png(&back) {
            let part = |w: u32, h: u32| {
                let mut o = Pixmap::new(w, h).unwrap();
                let q = tiny_skia::PixmapPaint { quality: tiny_skia::FilterQuality::Bilinear, ..Default::default() };
                o.draw_pixmap(0, 0, p.as_ref(), &q, tiny_skia::Transform::from_scale(w as f32 / p.width() as f32, h as f32 / p.height() as f32), None);
                o
            };
            d.k = 1.25;
            let (w, h) = d.still_size(0);
            for n in 0..10 {
                d.put_still(0, n * 60, part(w, h));
            }
            let v = d.view();
            d.picture = Some((0, part((v.w * 1.25).round() as u32, (v.h * 1.25).round() as u32)));
        }
        for lang in ["ru", "de"] {
            let t = crate::text::pick(lang);
            let mut shot = |d: &mut Desk, name: &str| {
                let mut p = Pixmap::new((W * 1.25) as u32, (H * 1.25) as u32).unwrap();
                d.draw(&mut Canvas::new(&mut p, &mut fonts, 1.25), t, RED);
                p.save_png(to.join(format!("{lang} {name}.png"))).unwrap();
            };
            d.plan.marks.clear();
            d.pick = Pick::Piece(0);
            shot(&mut d, "1 empty");
            d.jump(3.0);
            d.split();
            d.jump(6.5);
            d.split();
            shot(&mut d, "2 split");
            d.pick = Pick::None;
            d.stickers = true;
            shot(&mut d, "3 stickers");
            d.press(Do::Shape(0), t);
            d.plan.marks[0].x = 0.3;
            d.press(Do::Text, t);
            d.letter("Бабка погналась за Джейсоном");
            d.plan.marks[1].time.end = 9.0;
            shot(&mut d, "4 text");
            d.pick = Pick::Mark(0);
            shot(&mut d, "5 arrow");
            d.pick = Pick::None;
            shot(&mut d, "6 none");
        }
    }
}
