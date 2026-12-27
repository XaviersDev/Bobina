//! The page on which films are cut: what it holds, what it looks like and what a click on it does.

use super::look::{self, Mark, Shape, Style, What, EMOJI, INKS, SHAPES, STYLES};
use super::kitchen::Order;
use super::play::{Screen, View};
use super::source::Source;
use super::write::{Piece, Place, Progress};
use crate::gfx::{icon, rounded, Align, Area, Canvas, Fonts, Icon, Rgba, Weight, *};
use crate::text::Texts;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tiny_skia::Pixmap;

/// How large the page is at first, and at least.
pub const W: f32 = 1180.0;
pub const H: f32 = 730.0;
pub const LEAST_W: f32 = 960.0;
pub const LEAST_H: f32 = 600.0;

const LEFT: Area = Area { x: 6.0, y: 40.0, w: 290.0, h: 410.0 };
/// Height of the heads of the two at the sides.
const HEAD: f32 = 46.0;
const NAME_H: f32 = 16.0;
const LINE_H: f32 = 62.0;
const MARK_H: f32 = 21.0;
const PAD: f32 = 20.0;
/// One of the things on the left.
const CELL: Area = Area { x: LEFT.x + 12.0, y: LEFT.y + HEAD + 12.0, w: 129.0, h: 73.0 };

/// Where everything is: four sheets with narrow gaps between them. What can be added, the film, what is chosen, and
/// the line.
#[derive(Clone, Copy)]
struct Room {
    w: f32,
    h: f32,
    left: Area,
    film: Area,
    right: Area,
    low: Area,
    /// Where the film itself may be.
    frame: Area,
    /// The middles of the rows with buttons.
    play: f32,
    tools: f32,
    ruler: f32,
    line: f32,
    lanes: usize,
}

impl Room {
    fn new(w: f32, h: f32) -> Self {
        let deep = 269.0 + ((h - H) * 0.3).clamp(-46.0, 138.0);
        let lanes = ((deep - 176.5) / (MARK_H + 2.0)) as usize;
        let low = Area::new(6.0, h - 6.0 - deep, w - 12.0, deep);
        let tall = low.y - 5.0 - LEFT.y;
        let right = Area::new(w - 214.0, LEFT.y, 208.0, tall);
        let film = Area::new(LEFT.right() + 5.0, LEFT.y, right.x - LEFT.right() - 10.0, tall);
        let frame = Area::new(film.x + 6.0, film.y + 6.0, film.w - 12.0, film.h - 46.0);
        let line = low.y + 68.0 + lanes as f32 * (MARK_H + 2.0);
        Self { w, h, left: Area { h: tall, ..LEFT }, film, right, low, frame, play: film.bottom() - 20.0, tools: low.y + 17.0, ruler: low.y + 37.0, line, lanes }
    }

    /// The slider for the scale of the line.
    fn scale(&self) -> Area {
        Area::new(self.w - 154.0, self.tools - 14.0, 100.0, 28.0)
    }
}

const BASE: Rgba = Rgba(7, 7, 8, 255);
const PANEL: Rgba = Rgba(24, 24, 26, 255);
const TOP: Rgba = Rgba(33, 33, 36, 255);
const KEY: Rgba = Rgba(46, 46, 50, 255);
const TRACK: Rgba = Rgba(30, 30, 33, 255);

/// The shapes the film can get. The first one stands for the one it has.
const RATIOS: [(u32, u32); 6] = [(0, 0), (16, 9), (9, 16), (1, 1), (4, 5), (4, 3)];

/// How far a film can be enlarged.
const ZOOM: f32 = 6.0;

/// Shorter than this nothing is made by dragging, in seconds.
const LEAST: f64 = 0.1;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Plan {
    pub pieces: Vec<Piece>,
    pub marks: Vec<Mark>,
    /// One of the shapes.
    pub ratio: usize,
}

/// A mark as it lies on the page: its middle, half of its width and height, and how it is turned.
#[derive(Clone, Copy)]
struct Held {
    mid: (f32, f32),
    half: (f32, f32),
    turn: f32,
}

impl Held {
    /// A place given from its middle along its own sides.
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let (s, c) = self.turn.to_radians().sin_cos();
        (self.mid.0 + x * c - y * s, self.mid.1 + x * s + y * c)
    }

    fn back(&self, p: (f32, f32)) -> (f32, f32) {
        let (s, c) = self.turn.to_radians().sin_cos();
        let (x, y) = (p.0 - self.mid.0, p.1 - self.mid.1);
        (x * c + y * s, y * c - x * s)
    }

    fn corners(&self, by: f32) -> [(f32, f32); 4] {
        let (w, h) = (self.half.0 + by, self.half.1 + by);
        [self.at(-w, -h), self.at(w, -h), self.at(w, h), self.at(-w, h)]
    }
}

pub struct Film {
    pub src: Arc<Source>,
    /// Small pictures by the number of their frame, in order.
    pub stills: Vec<(usize, Pixmap)>,
    /// The first of them, larger.
    cover: Option<(usize, Pixmap)>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    None,
    Piece(usize),
    Mark(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Media,
    Text,
    Stickers,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    Move,
    Back,
    Save,
    Minimize,
    Full,
    Close,
    Play,
    Split,
    Before,
    Behind,
    Delete,
    Undo,
    Redo,
    Tab(Tab),
    Import,
    /// One of the films, one of the pictures, or a text of one of the looks.
    Film(usize),
    Picture(usize),
    Text(usize),
    Shape(usize),
    Emoji(usize),
    Style(usize),
    Ink(usize),
    Size,
    Angle,
    Zoom,
    /// The list of shapes, one of them, and what closes it.
    Ratios,
    Ratio(usize),
    Shut,
    /// The scale of the line, by a step or by its slider.
    Wider,
    Closer,
    Scale,
    View(usize),
    Handle(usize),
    /// The middle of a side: left, right, top, bottom.
    Side(usize, u8),
    Turn(usize),
    /// The film itself within the picture.
    Shift(usize),
    Empty,
    /// A sheet at the side, where there is nothing to press.
    Sheet,
    Ruler,
    /// An empty place beside the line.
    Lane,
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
    Full,
    Close,
    /// Films or pictures.
    Import,
}

#[derive(PartialEq)]
enum Drag {
    Turn,
    Else,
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
    held: Option<Held>,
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
    tab: Tab,
    room: Room,
    /// Pictures that were brought in, each with a small one and one that is as large as the page needs it.
    pictures: Vec<(Arc<Pixmap>, Pixmap, Arc<Pixmap>)>,
    /// Where the sliders are.
    bars: Vec<(Do, Area)>,
    /// The list of shapes is open.
    list: bool,
    /// The marks that are seen.
    held: Vec<(usize, Held)>,
    /// The side on which the grip for turning is.
    arm: usize,
    /// The chosen text is being written.
    writing: bool,
    /// Letters before the caret, and whether the text is one to be replaced by the first key.
    caret: usize,
    fresh: bool,
    typing: bool,
    pub picture: Option<Pixmap>,
    drawn: Vec<(Mark, u32, Pixmap, (f32, f32))>,
    signs: HashMap<(usize, u32), Pixmap>,
    pub saving: Option<Arc<Progress>>,
    pub notice: Option<String>,
    /// To show films with. Without it only the plan can be worked on.
    pub screen: Option<Screen>,
    /// What it was asked for last, and the piece that it has ready to go on with.
    view: Option<View>,
    ahead: Option<usize>,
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
        let plan = Plan { pieces: vec![Piece { frames: 0..src.frames(), ..Default::default() }], ..Default::default() };
        Self {
            name,
            films: vec![Film { src: Arc::new(src), stills: Vec::new(), cover: None }],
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
            tab: Tab::Media,
            pictures: Vec::new(),
            room: Room::new(W, H),
            bars: Vec::new(),
            list: false,
            held: Vec::new(),
            arm: 0,
            writing: false,
            caret: 0,
            fresh: false,
            typing: false,
            picture: None,
            drawn: Vec::new(),
            signs: HashMap::new(),
            saving: None,
            notice: None,
            screen: None,
            view: None,
            ahead: None,
            k: 1.0,
        }
    }

    pub fn resize(&mut self, w: f32, h: f32) {
        self.room = Room::new(w.max(LEAST_W), h.max(LEAST_H));
        self.bound();
    }

    pub fn side(&self) -> (f32, f32) {
        (self.room.w, self.room.h)
    }

    // ---- the plan

    /// Width and height of the new film in points.
    fn size(&self) -> (u32, u32) {
        let s = &self.films[self.plan.pieces[0].src].src;
        match RATIOS[self.plan.ratio] {
            (0, _) => (s.w, s.h),
            (a, b) => {
                let short = s.w.min(s.h);
                let long = |l: u32, k: u32| (short * l / k) & !1;
                if a > b { (long(a, b), short & !1) } else { (short & !1, long(b, a)) }
            }
        }
    }

    /// How a film lies in the picture at first: in another shape it fills all of it.
    fn place(&self, film: usize) -> Place {
        let s = &self.films[film].src;
        let zoom = if self.plan.ratio == 0 { 1.0 } else { Place::full((s.w, s.h), self.size()).min(ZOOM) };
        Place { zoom, ..Default::default() }
    }

    /// Keeps the film from being pushed out of the picture.
    fn hold(&mut self, n: usize) {
        let to = self.size();
        let to = (to.0 as f32, to.1 as f32);
        let p = &mut self.plan.pieces[n];
        let s = &self.films[p.src].src;
        let [_, _, w, h] = p.place.rect((s.w, s.h), to);
        let (x, y) = ((w - to.0).abs() / 2.0 / to.0, (h - to.1).abs() / 2.0 / to.1);
        let snap = |v: f32, most: f32| if v.abs() < 0.012 || most < 0.001 { 0.0 } else { v.clamp(-most, most) };
        (p.place.x, p.place.y) = (snap(p.place.x, x), snap(p.place.y, y));
    }

    fn shape(&mut self, n: usize) {
        self.list = false;
        if self.plan.ratio == n {
            return;
        }
        self.keep();
        let wide = |s: (u32, u32)| s.0 as f32 / s.1 as f32;
        let old = wide(self.size());
        self.plan.ratio = n;
        // Texts and stickers stay as wide as they were beside the picture.
        let k = wide(self.size()) / old;
        self.plan.marks.iter_mut().for_each(|m| m.size *= k);
        for i in 0..self.plan.pieces.len() {
            self.plan.pieces[i].place = self.place(self.plan.pieces[i].src);
        }
        self.picture = None;
        self.settle();
    }

    /// All that is needed to write the film.
    pub fn order(&self, card: &str) -> Order {
        Order { films: self.films.iter().map(|f| f.src.clone()).collect(), pieces: self.plan.pieces.clone(), marks: self.drawn(), side: self.size(), card: card.into() }
    }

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
        let rest = Piece { frames: f..p.frames.end, ..p.clone() };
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

    fn add(&mut self, what: What, size: f32, (style, ink): (Style, usize)) {
        self.keep();
        let len = self.len();
        let from = self.find(self.at);
        let from = self.when(from.0, from.1).min((len - 1.0).max(0.0));
        let text = matches!(what, What::Text(_));
        self.caret = if let What::Text(t) = &what { t.chars().count() } else { 0 };
        let m = Mark { what, time: from..(from + 3.0).min(len), x: 0.5, y: 0.5, size, ink, style, ..Default::default() };
        self.plan.marks.push(m);
        self.pick = Pick::Mark(self.plan.marks.len() - 1);
        (self.fresh, self.writing) = (text, text);
        self.typing = false;
        // It has to be seen that it is there.
        self.at = self.at.clamp(from, from + 0.01);
        self.settle();
    }

    /// Takes a picture in and lays it over the film.
    pub fn add_picture(&mut self, p: Pixmap) {
        let (w, h) = (p.width() as f32, p.height() as f32);
        let small = look::scaled(&p, (CELL.h * self.k).min(CELL.w * self.k * h / w)).unwrap_or_else(|| p.clone());
        let k = 1200.0 / w.max(h);
        let seen = if k < 0.8 { look::scaled(&p, h * k) } else { None };
        let p = Arc::new(p);
        self.pictures.push((p.clone(), small, seen.map_or(p, Arc::new)));
        self.lay_picture(self.pictures.len() - 1);
    }

    fn lay_picture(&mut self, n: usize) {
        let p = self.pictures[n].0.clone();
        // Never wider than the film.
        let s = self.size();
        let most = s.0 as f32 / s.1 as f32 * p.height() as f32 / p.width() as f32;
        self.add(What::Picture(p), most.min(0.4), (Style::Plain, 0));
    }

    pub fn add_film(&mut self, src: Source) -> usize {
        let n = match self.films.iter().position(|f| f.src.path == src.path) {
            Some(n) => n,
            None => {
                self.films.push(Film { src: Arc::new(src), stills: Vec::new(), cover: None });
                self.films.len() - 1
            }
        };
        self.join(n);
        n
    }

    /// Puts a film behind all others.
    fn join(&mut self, n: usize) {
        self.keep();
        let at = self.len();
        self.plan.pieces.push(Piece { src: n, frames: 0..self.films[n].src.frames(), place: self.place(n) });
        self.pick = Pick::Piece(self.plan.pieces.len() - 1);
        self.zoom = 1.0;
        self.left = 0.0;
        self.jump(at);
    }

    pub fn put_still(&mut self, film: usize, frame: usize, p: Pixmap) {
        let small = look::scaled(&p, ((LINE_H - NAME_H) * self.k).round());
        let f = &mut self.films[film];
        let at = f.stills.partition_point(|s| s.0 < frame);
        if let Some(small) = small.filter(|_| f.stills.get(at).is_none_or(|s| s.0 != frame)) {
            f.stills.insert(at, (frame, small));
        }
        if f.cover.as_ref().is_none_or(|c| c.0 > frame) {
            f.cover = Some((frame, p));
        }
    }

    /// How large the small pictures have to be, in points of the screen.
    pub fn still_size(&self, film: usize) -> (u32, u32) {
        let s = &self.films[film].src;
        let h = (CELL.h * self.k).round().min(CELL.w * self.k * s.h as f32 / s.w as f32);
        (((h * s.w as f32 / s.h as f32).round() as u32).max(2), (h as u32).max(2))
    }

    /// Lets go of all that is only needed while the page is seen.
    pub fn rest(&mut self) {
        self.playing = false;
        (self.screen, self.view, self.ahead) = (None, None, None);
        self.films.iter_mut().for_each(|f| f.stills = Vec::new());
        (self.drawn, self.signs, self.picture, self.grip, self.mouse) = (Vec::new(), HashMap::new(), None, None, None);
    }

    /// The player goes, what is seen stays.
    pub fn sleep(&mut self) {
        self.playing = false;
        (self.screen, self.ahead) = (None, None);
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
        fit(self.size(), self.room.frame)
    }

    /// What is to be seen of a piece.
    fn look(&self, n: usize) -> View {
        let (a, p) = (self.view(), &self.plan.pieces[n]);
        let s = &self.films[p.src].src;
        let size = (((a.w * self.k).round() as u32).max(2), ((a.h * self.k).round() as u32).max(2));
        View { size, film: (s.w, s.h), place: p.place }
    }

    /// The middle of a frame: at its edge the one beside it might come.
    fn aim(&self, film: usize, f: usize) -> f64 {
        let s = &self.films[film].src;
        (s.seconds(f) + s.seconds(f + 1)) / 2.0
    }

    /// Goes to a moment and shows it.
    pub fn jump(&mut self, t: f64) {
        self.at = t.clamp(0.0, self.len());
        let (n, f) = self.find(self.at);
        let film = self.plan.pieces[n].src;
        let (to, view) = (self.aim(film, f), self.look(n));
        (self.on, self.view, self.ahead) = (n, Some(view), None);
        if let Some(s) = &mut self.screen {
            s.show(&self.films[film].src.path, to, self.playing, view);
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
        self.playing || self.saving.is_some()
    }

    /// Whether what was asked for is seen.
    pub fn there(&self) -> bool {
        self.screen.as_ref().is_none_or(|s| s.there())
    }

    /// Takes what the player has. True if there is something new to be seen. An error comes once.
    pub fn tick(&mut self) -> std::result::Result<bool, i32> {
        let Some(s) = &self.screen else { return Ok(false) };
        if s.fault() != 0 {
            let code = s.fault();
            (self.screen, self.playing) = (None, false);
            return Err(code);
        }
        let (there, now) = (s.there(), s.now());
        let mut new = false;
        if let Some(p) = s.picture() {
            self.picture = Some(p);
            new = true;
        }
        if self.playing && there {
            self.on = self.on.min(self.plan.pieces.len() - 1);
            let piece = self.plan.pieces[self.on].clone();
            let s = self.films[piece.src].src.clone();
            let (from, end) = (s.seconds(piece.frames.start), s.seconds(piece.frames.end));
            let half = (end - s.seconds(piece.frames.end - 1)) / 2.0;
            // Cut but not taken apart: it simply runs on.
            let next = self.plan.pieces.get(self.on + 1).cloned();
            let goes = next.as_ref().is_some_and(|q| q.src == piece.src && q.frames.start == piece.frames.end && q.place == piece.place);
            if now >= end - half {
                new = true;
                if next.is_none() {
                    self.playing = false;
                    let len = self.len();
                    self.jump(len);
                } else if goes {
                    self.on += 1;
                } else {
                    let t = self.start(self.on + 1);
                    self.jump(t);
                }
            } else {
                self.at = self.start(self.on) + (now - from).max(0.0);
                if let (Some(q), false, None) = (next, goes, self.ahead) {
                    self.ahead = Some(self.on + 1);
                    let to = self.aim(q.src, q.frames.start);
                    if let Some(s) = &self.screen {
                        s.next(&self.films[q.src].src.path, to);
                    }
                }
            }
            self.follow();
        }
        Ok(new)
    }

    // ---- the line below

    /// Points a second.
    fn pace(&self) -> f64 {
        (self.room.w - PAD * 2.0) as f64 / self.len().max(0.5) * self.zoom
    }

    fn x(&self, t: f64) -> f32 {
        PAD + ((t - self.left) * self.pace()) as f32
    }

    fn time(&self, x: f32) -> f64 {
        self.left + (x - PAD) as f64 / self.pace()
    }

    fn bound(&mut self) {
        let seen = (self.room.w - PAD * 2.0) as f64 / self.pace();
        self.left = self.left.clamp(0.0, (self.len() - seen).max(0.0));
    }

    fn follow(&mut self) {
        let x = self.x(self.at);
        if x > self.room.w - 60.0 || x < PAD {
            self.left = self.at - 60.0 / self.pace();
        }
        self.bound();
    }

    /// The largest scale: ten points for a frame of sixty a second.
    fn most(&self) -> f64 {
        (self.len() * 600.0 / (self.room.w - PAD * 2.0) as f64).max(1.0)
    }

    /// Changes the scale so that the moment `t` stays where it is.
    fn scale(&mut self, to: f64, t: f64) {
        let x = self.x(t);
        self.zoom = to.clamp(1.0, self.most());
        self.left = t - (x - PAD) as f64 / self.pace();
        self.bound();
    }

    fn scale_at(&mut self, x: f32) {
        let v = ((x - self.room.scale().x) / self.room.scale().w).clamp(0.0, 1.0);
        self.scale(self.most().powf(v as f64), self.at);
    }

    pub fn wheel(&mut self, d: f32, ctrl: bool) {
        let Some((x, y)) = self.mouse.filter(|m| m.1 > self.room.low.y) else { return };
        if ctrl || y < self.room.ruler - 4.0 && y > self.room.tools - 20.0 {
            let t = self.time(x);
            self.scale(self.zoom * 1.25f64.powf(d as f64), t);
        } else {
            self.left -= d as f64 * 90.0 / self.pace();
        }
        self.bound();
    }

    /// The rows of the marks, so that none covers another.
    fn lanes(&self) -> Vec<usize> {
        let mut ends = vec![f64::MIN; self.room.lanes];
        let mut order: Vec<usize> = (0..self.plan.marks.len()).collect();
        order.sort_by(|a, b| self.plan.marks[*a].time.start.total_cmp(&self.plan.marks[*b].time.start));
        let mut out = vec![0; order.len()];
        for n in order {
            let m = &self.plan.marks[n];
            let l = (0..ends.len()).find(|l| ends[*l] <= m.time.start + 1e-6).unwrap_or(ends.len() - 1);
            ends[l] = ends[l].max(m.time.end);
            out[n] = l;
        }
        out
    }

    // ---- the mouse

    pub fn hit(&self, x: f32, y: f32) -> Option<Do> {
        // What is turned is not as large as the area around it.
        let on = |d: &Do| match d {
            Do::View(n) => self.held.iter().find(|h| h.0 == *n).is_none_or(|h| {
                let (a, b) = h.1.back((x, y));
                a.abs() <= h.1.half.0 + 6.0 && b.abs() <= h.1.half.1 + 6.0
            }),
            _ => true,
        };
        self.hits.iter().rev().find(|(a, d)| a.has(x, y) && on(d)).map(|h| h.1)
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
        let at = self.at;
        let again = matches!(what, Do::View(n) if self.pick == Pick::Mark(n));
        let held = match what {
            Do::View(n) | Do::Handle(n) | Do::Side(n, _) | Do::Turn(n) => self.held.iter().find(|h| h.0 == n).map(|h| h.1),
            _ => None,
        };
        self.grip = Some(Grip { what, from: (x, y), was: self.plan.clone(), at, moved: false, again, held });
        match what {
            Do::Ruler => {
                self.playing = false;
                let t = self.time(x);
                self.jump(t);
            }
            Do::Lane => {
                self.select(Pick::None);
                self.playing = false;
                let t = self.time(x);
                self.jump(t);
            }
            Do::Scale => self.scale_at(x),
            Do::Size | Do::Angle | Do::Zoom => self.slide(what, x),
            Do::Shift(n) => self.select(Pick::Piece(n)),
            Do::View(n) | Do::Handle(n) | Do::Side(n, _) | Do::Turn(n) | Do::Mark(n) | Do::Begin(n) | Do::End(n) => self.select(Pick::Mark(n)),
            Do::Piece(n) | Do::Left(n) | Do::Right(n) => self.select(Pick::Piece(n)),
            _ => {}
        }
        None
    }

    fn select(&mut self, p: Pick) {
        if self.pick != p {
            self.pick = p;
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
        let (what, was, from, at, held) = (g.what, g.was.clone(), g.from, g.at, g.held);
        let dt = (x - from.0) as f64 / self.pace();
        let v = self.view();
        match what {
            Do::Ruler | Do::Lane => {
                let t = self.time(x);
                self.jump(t);
            }
            Do::Size | Do::Angle | Do::Zoom => self.slide(what, x),
            Do::Shift(n) => {
                let (p, w) = (&mut self.plan.pieces[n].place, &was.pieces[n].place);
                (p.x, p.y) = (w.x + (x - from.0) / v.w, w.y + (y - from.1) / v.h);
                self.hold(n);
            }
            Do::Scale => self.scale_at(x),
            Do::View(n) => {
                let (m, w) = (&mut self.plan.marks[n], &was.marks[n]);
                let near = |v: f32| if (v - 0.5).abs() < 0.012 { 0.5 } else { v };
                m.x = near((w.x + (x - from.0) / v.w).clamp(0.0, 1.0));
                m.y = near((w.y + (y - from.1) / v.h).clamp(0.0, 1.0));
            }
            Do::Handle(n) => {
                let Some(o) = held else { return };
                let far = |p: (f32, f32)| (p.0 - o.mid.0).hypot(p.1 - o.mid.1).max(4.0);
                self.plan.marks[n].size = (was.marks[n].size * far((x, y)) / far(from)).clamp(0.01, 4.0);
            }
            Do::Turn(n) => {
                let Some(o) = held else { return };
                let angle = |p: (f32, f32)| (p.1 - o.mid.1).atan2(p.0 - o.mid.0).to_degrees();
                self.plan.marks[n].turn = straight(was.marks[n].turn + angle((x, y)) - angle(from), 4.0);
            }
            Do::Side(n, side) => {
                let Some(o) = held else { return };
                let w = &was.marks[n];
                let (a, b) = (o.back(from), o.back((x, y)));
                let across = side < 2;
                let sign = if side % 2 == 0 { -1.0 } else { 1.0 };
                let (old, by) = if across { (o.half.0 * 2.0, b.0 - a.0) } else { (o.half.1 * 2.0, b.1 - a.1) };
                let mut k = (old + by * sign).max(6.0) / old.max(1.0);
                let m = &mut self.plan.marks[n];
                if across {
                    m.wide = (w.wide * k).clamp(0.05, 20.0);
                    k = m.wide / w.wide;
                } else {
                    m.size = (w.size * k).clamp(0.01, 4.0);
                    k = m.size / w.size;
                    m.wide = w.wide / k;
                }
                // The other side stays where it is.
                let go = old * (k - 1.0) / 2.0 * sign;
                let mid = if across { o.at(go, 0.0) } else { o.at(0.0, go) };
                (m.x, m.y) = (w.x + (mid.0 - o.mid.0) / v.w, w.y + (mid.1 - o.mid.1) / v.h);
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

    fn slide(&mut self, what: Do, x: f32) {
        let Some(a) = self.bars.iter().find(|b| b.0 == what).map(|b| b.1) else { return };
        let v = ((x - a.x) / a.w).clamp(0.0, 1.0);
        match (what, self.pick) {
            (Do::Size, Pick::Mark(n)) => self.plan.marks[n].size = 0.02 + 0.98 * v * v,
            (Do::Angle, Pick::Mark(n)) => self.plan.marks[n].turn = straight(v * 360.0 - 180.0, 5.0),
            (Do::Zoom, _) => {
                let n = if let Pick::Piece(n) = self.pick { n } else { self.find(self.at).0 };
                let s = &self.films[self.plan.pieces[n].src].src;
                let full = Place::full((s.w, s.h), self.size());
                let z = ZOOM.powf(v);
                self.plan.pieces[n].place.zoom = if (z / full - 1.0).abs() < 0.03 { full } else if z < 1.03 { 1.0 } else { z };
                self.hold(n);
            }
            _ => {}
        }
    }

    /// The way in which something can be dragged there: 0 is across, then clockwise in steps of 45 degrees.
    pub fn slant(&self, d: Do) -> usize {
        let turn = |n: usize| self.held.iter().find(|h| h.0 == n).map_or(0.0, |h| h.1.turn);
        let a = match d {
            Do::Side(n, side) => turn(n) + if side < 2 { 0.0 } else { 90.0 },
            Do::Handle(n) => match (self.held.iter().find(|h| h.0 == n), self.mouse) {
                (Some(h), Some(m)) => (m.1 - h.1.mid.1).atan2(m.0 - h.1.mid.0).to_degrees(),
                _ => 45.0,
            },
            _ => 0.0,
        };
        // Whatever its shape is, a corner is a corner.
        let a = if matches!(d, Do::Handle(n) if turn(n) == 0.0) { if a.rem_euclid(180.0) < 90.0 { 45.0 } else { 135.0 } } else { a };
        (a.rem_euclid(180.0) / 45.0).round() as usize % 4
    }

    /// Whether the film is larger or smaller than the picture, so that it can be moved in it.
    pub fn moves(&self, n: usize) -> bool {
        let p = &self.plan.pieces[n.min(self.plan.pieces.len() - 1)];
        let s = &self.films[p.src].src;
        let to = self.size();
        let [_, _, w, h] = p.place.rect((s.w, s.h), (to.0 as f32, to.1 as f32));
        (w - to.0 as f32).abs() > 1.0 || (h - to.1 as f32).abs() > 1.0
    }

    /// Whether this mark is a text that is being written.
    pub fn writes(&self, n: usize) -> bool {
        self.writing && self.pick == Pick::Mark(n)
    }

    /// Puts the caret where the text was clicked.
    fn write_at(&mut self, n: usize, x: f32, y: f32) {
        let v = self.view();
        let Some(h) = self.held.iter().find(|h| h.0 == n).map(|h| h.1) else { return };
        let m = &self.plan.marks[n];
        if !matches!(m.what, What::Text(_)) {
            return;
        }
        let mut fonts = Fonts::default();
        let (x, y) = h.back((x, y));
        self.caret = m.letters(&mut fonts, v.h, ((x + h.half.0) / m.wide, y + h.half.1));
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
        } else if let (Do::Piece(_) | Do::Mark(_), false) = (g.what, g.moved) {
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
            Do::Full => return Some(Ask::Full),
            Do::Close => return Some(Ask::Close),
            Do::Ratios => self.list = true,
            Do::Ratio(n) => self.shape(n),
            Do::Shut => self.list = false,
            Do::Import => return Some(Ask::Import),
            Do::Tab(t) => self.tab = t,
            Do::Film(n) => self.join(n),
            Do::Picture(n) => self.lay_picture(n),
            Do::Play => self.play(!self.playing),
            Do::Split => self.split(),
            Do::Before => self.trim(true),
            Do::Behind => self.trim(false),
            Do::Delete => self.delete(),
            Do::Undo => self.turn(true),
            Do::Redo => self.turn(false),
            Do::Wider => self.scale(self.zoom / 1.5, self.at),
            Do::Closer => self.scale(self.zoom * 1.5, self.at),
            Do::Text(n) => self.add(What::Text(t.text.into()), 0.09, (STYLES[n], 0)),
            Do::Shape(n) => self.add(What::Shape(SHAPES[n]), if SHAPES[n] == Shape::Arrow { 0.16 } else { 0.28 }, (Style::Plain, 2)),
            Do::Emoji(n) => self.add(What::Emoji(EMOJI[n]), 0.22, (Style::Plain, 0)),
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
            if self.list {
                self.list = false;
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
                0x57 | 0xDD => self.trim(false),         // self.room.w ]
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
        self.bars.clear();
        self.k = c.k;
        let m = self.room;
        self.on = self.on.min(self.plan.pieces.len() - 1);
        let look = self.look(self.on);
        if self.view.is_some_and(|v| v != look) {
            self.view = Some(look);
            if let Some(s) = &self.screen {
                s.view(look);
            }
        }
        c.clear(BASE);
        self.hits.push((Area::new(0.0, 0.0, m.w, m.h), Do::Empty));
        self.hits.push((Area::new(0.0, 0.0, m.w, LEFT.y), Do::Move));
        for a in [m.left, m.film, m.right, m.low] {
            c.round(a, 6.0, PANEL);
        }
        for a in [m.left, m.right] {
            if let Some(p) = rounded(Area::new(a.x, a.y, a.w, HEAD), [6.0, 6.0, 0.0, 0.0]) {
                c.fill(&p, TOP);
            }
        }
        self.hits.extend([(m.left, Do::Sheet), (m.right, Do::Sheet)]);
        self.top(c, t, hot);
        self.film(c, hot);
        self.shelf(c, t, hot);
        self.chosen(c, t, hot);
        self.line(c, hot);
        self.tools(c, t, hot);
        self.ratios(c, t, hot);
        if let Some(n) = &self.notice {
            let w = c.width(n, Weight::Medium, 12.0) + 28.0;
            let v = Area::new(m.frame.mid().0 - w / 2.0, m.frame.bottom() - 44.0, w, 30.0);
            c.round(v, 6.0, KEY);
            c.text(n, v.mid().0, v.y + 19.0, 12.0, Weight::Medium, Align::Center, TEXT);
        }
    }

    fn sign(&mut self, c: &mut Canvas, i: Icon, a: Area, size: f32, on: bool, act: Do) {
        let (x, y) = a.mid();
        let hover = on && self.over(a);
        if hover {
            c.round(a, 5.0, KEY);
        }
        icon(c, i, x, y, size, if !on { Rgba(66, 66, 71, 255) } else if hover { TEXT } else { Rgba(190, 190, 195, 255) });
        if on {
            self.hits.push((a, act));
        }
    }

    fn top(&mut self, c: &mut Canvas, t: &Texts, hot: Rgba) {
        self.sign(c, Icon::Back, Area::new(8.0, 6.0, 28.0, 28.0), 16.0, true, Do::Back);
        self.sign(c, Icon::Minimize, Area::new(self.room.w - 96.0, 6.0, 28.0, 28.0), 14.0, true, Do::Minimize);
        self.sign(c, Icon::Full, Area::new(self.room.w - 66.0, 6.0, 28.0, 28.0), 14.0, true, Do::Full);
        self.sign(c, Icon::Close, Area::new(self.room.w - 36.0, 6.0, 28.0, 28.0), 14.0, true, Do::Close);
        c.text_fit(&self.name.clone(), self.room.w / 2.0, 24.5, 12.0, Weight::Medium, Align::Center, TEXT, 420.0);
        let w = c.width(t.save, Weight::Medium, 12.0).max(44.0) + 26.0;
        let a = Area::new(self.room.w - 110.0 - w, 7.0, w, 26.0);
        if let Some(p) = &self.saving {
            let done = p.done.load(Ordering::Relaxed) as f32 / 1000.0;
            c.round(a, 5.0, KEY);
            c.round(Area::new(a.x, a.y, (a.w * done).max(10.0), a.h), 5.0, hot.alpha(0.55));
            let label = if self.over(a) { t.cancel.to_string() } else { format!("{}%", (done * 100.0) as u32) };
            c.text(&label, a.mid().0, a.y + 17.2, 12.0, Weight::Medium, Align::Center, TEXT);
        } else {
            c.round(a, 5.0, if self.over(a) { hot.mix(TEXT, 0.12) } else { hot });
            c.text(t.save, a.mid().0, a.y + 17.2, 12.0, Weight::Medium, Align::Center, hot.ink());
        }
        self.hits.push((a, Do::Save));
    }

    fn film(&mut self, c: &mut Canvas, hot: Rgba) {
        let v = self.view();
        c.rect(v, Rgba(0, 0, 0, 255));
        if let Some(p) = &self.picture {
            // While the window is pulled, the one in the new size is yet to come.
            c.pull(p, v);
        }
        self.hits.push((v, Do::Shift(self.on)));
        let tall = v.h * c.k;
        let len = self.len();
        let now = self.at.min(len - 0.001);
        let marks = std::mem::take(&mut self.plan.marks);
        // Pictures of marks that are no longer there.
        self.drawn.retain(|d| marks.iter().any(|m| same(m, &d.0)));
        self.held.clear();
        let mut guide = (false, false);
        let mut top = None;
        for (n, m) in marks.iter().enumerate() {
            if !m.time.contains(&now) {
                continue;
            }
            let key = tall as u32;
            if !self.drawn.iter().any(|d| d.1 == key && same(m, &d.0)) {
                let mut quick = m.clone();
                if let What::Picture(p) = &m.what {
                    if let Some(x) = self.pictures.iter().find(|x| Arc::ptr_eq(&x.0, p)) {
                        quick.what = What::Picture(x.2.clone());
                    }
                }
                if let Some((p, size)) = quick.both(c.fonts, tall) {
                    self.drawn.push((m.clone(), key, p, size));
                }
            }
            let Some((_, _, p, size)) = self.drawn.iter().find(|d| d.1 == key && same(m, &d.0)) else { continue };
            let (w, h) = (p.width() as f32 / c.k, p.height() as f32 / c.k);
            let o = Held { mid: (v.x + m.x * v.w, v.y + m.y * v.h), half: (size.0 / c.k / 2.0, size.1 / c.k / 2.0), turn: m.turn };
            let a = Area::new(o.mid.0 - w / 2.0, o.mid.1 - h / 2.0, w, h);
            c.lay(p, a.x, a.y, v);
            self.held.push((n, o));
            // What is small has to be caught too.
            let grab = Area::new(a.x - 6.0, a.y - 6.0, a.w + 12.0, a.h + 12.0);
            self.hits.push((within(grab, v), Do::View(n)));
            if self.pick == Pick::Mark(n) {
                top = Some((n, o));
                if matches!(self.grip, Some(Grip { what: Do::View(_), moved: true, .. })) {
                    guide = (m.x == 0.5, m.y == 0.5);
                }
                if self.writing {
                    if self.fresh {
                        c.fill_all(&o.corners(0.0), Rgba(255, 255, 255, 56));
                    } else if let Some((x, y, h)) = m.caret(c.fonts, tall, self.caret) {
                        let (x, y) = (x / c.k * m.wide - o.half.0, y / c.k - o.half.1);
                        c.line(&[o.at(x, y), o.at(x, y + h / c.k)], 2.0, hot);
                    }
                }
            }
        }
        self.plan.marks = marks;
        if guide.0 {
            c.rect(Area::new(v.mid().0 - 0.5, v.y, 1.0, v.h), hot);
        }
        if guide.1 {
            c.rect(Area::new(v.x, v.mid().1 - 0.5, v.w, 1.0), hot);
        }
        // Above everything, so that nothing takes its grips away.
        if let Some((n, o)) = top {
            self.grips(c, n, o);
        }
    }

    /// The frame around the chosen mark and what it can be changed by.
    fn grips(&mut self, c: &mut Canvas, n: usize, o: Held) {
        const BY: f32 = 3.0;
        let room = self.room.film;
        let e = o.corners(BY);
        let inside = |p: &(f32, f32)| room.has(p.0, p.1);
        let shut = [e[0], e[1], e[2], e[3], e[0], e[1]];
        if e.iter().all(inside) {
            c.line(&shut, 1.4, TEXT);
        } else {
            // It is larger than the film: only what lies on its sheet is drawn.
            for w in shut[..5].windows(2) {
                if let Some((a, b)) = cut(w[0], w[1], room) {
                    c.line(&[a, b], 1.4, TEXT);
                }
            }
        }
        let (w, h) = (o.half.0 + BY, o.half.1 + BY);
        let mut hits = Vec::new();
        for (side, at, along, long) in [(0u8, (-w, 0.0), (0.0, 1.0), h), (1, (w, 0.0), (0.0, 1.0), h), (2, (0.0, -h), (1.0, 0.0), w), (3, (0.0, h), (1.0, 0.0), w)] {
            let p = o.at(at.0, at.1);
            if long < 15.0 || !inside(&p) {
                continue;
            }
            let l = 6.0;
            c.line(&[o.at(at.0 - along.0 * l, at.1 - along.1 * l), o.at(at.0 + along.0 * l, at.1 + along.1 * l)], 4.5, TEXT);
            hits.push((Area::new(p.0 - 9.0, p.1 - 9.0, 18.0, 18.0), Do::Side(n, side)));
        }
        for p in e.iter().filter(|p| inside(p)) {
            c.disc(p.0, p.1, 5.0, TEXT);
            hits.push((Area::new(p.0 - 9.0, p.1 - 9.0, 18.0, 18.0), Do::Handle(n)));
        }
        let arms = [o.at(0.0, h + 22.0), o.at(0.0, -h - 22.0), o.at(w + 22.0, 0.0), o.at(-w - 22.0, 0.0)];
        let fits = |p: &(f32, f32)| p.0 > room.x + 14.0 && p.0 < room.right() - 14.0 && p.1 > room.y + 14.0 && p.1 < self.room.play - 28.0;
        if !matches!(self.grip, Some(Grip { what: Do::Turn(_) | Do::View(_), .. })) || !fits(&arms[self.arm]) {
            self.arm = arms.iter().position(fits).unwrap_or(0);
        }
        let p = if fits(&arms[self.arm]) { arms[self.arm] } else { o.at(0.0, 0.0) };
        if fits(&p) && self.drags() != Some(Drag::Else) {
            let a = Area::new(p.0 - 11.0, p.1 - 11.0, 22.0, 22.0);
            let on = self.over(a) || self.drags() == Some(Drag::Turn);
            c.disc(p.0, p.1, 10.0, if on { TEXT } else { KEY });
            icon(c, Icon::Turn, p.0, p.1, 13.0, if on { BASE } else { TEXT });
            hits.push((a, Do::Turn(n)));
        }
        self.hits.extend(hits);
        if self.drags() == Some(Drag::Turn) {
            let s = format!("{}°", self.plan.marks[n].turn.round());
            let w = c.width(&s, Weight::Medium, 11.0) + 12.0;
            c.round(Area::new(o.mid.0 - w / 2.0, o.mid.1 - 10.0, w, 20.0), 4.0, Rgba(0, 0, 0, 170));
            c.text(&s, o.mid.0, o.mid.1 + 4.0, 11.0, Weight::Medium, Align::Center, TEXT);
        }
    }

    fn drags(&self) -> Option<Drag> {
        self.grip.as_ref().filter(|g| g.moved).map(|g| if matches!(g.what, Do::Turn(_)) { Drag::Turn } else { Drag::Else })
    }

    /// What can be added.
    fn shelf(&mut self, c: &mut Canvas, t: &Texts, hot: Rgba) {
        let mut x = LEFT.x + 6.0;
        for (tab, i, name) in [(Tab::Media, Icon::Files, t.media), (Tab::Text, Icon::Text, t.text), (Tab::Stickers, Icon::Smile, t.stickers)] {
            let a = Area::new(x, LEFT.y, (c.width(name, Weight::Regular, 11.0) + 18.0).max(58.0), HEAD);
            let col = if self.tab == tab { hot } else if self.over(a) { TEXT } else { Rgba(190, 190, 195, 255) };
            icon(c, i, a.mid().0, a.y + 16.0, 17.0, col);
            c.text(name, a.mid().0, a.y + 37.0, 11.0, Weight::Regular, Align::Center, col);
            self.hits.push((a, Do::Tab(tab)));
            x = a.right();
        }
        match self.tab {
            Tab::Media => self.media(c, t),
            Tab::Text => {
                for (n, style) in STYLES.into_iter().enumerate() {
                    let a = cell(n, CELL.y, 0.0);
                    c.round(a, 5.0, if self.over(a) { KEY } else { TOP });
                    let m = Mark { what: What::Text("Aa".into()), style, ..Default::default() };
                    if let Some(p) = m.draw(c.fonts, 32.0 * c.k) {
                        middle(c, &p, a);
                    }
                    self.hits.push((a, Do::Text(n)));
                }
            }
            Tab::Stickers => self.stickers(c),
        }
    }

    fn media(&mut self, c: &mut Canvas, t: &Texts) {
        let w = c.width(t.import, Weight::Medium, 11.5) + 38.0;
        let a = Area::new(CELL.x, CELL.y - 3.0, w, 26.0);
        c.round(a, 5.0, if self.over(a) { Rgba(62, 62, 67, 255) } else { KEY });
        icon(c, Icon::Plus, a.x + 14.0, a.mid().1, 13.0, TEXT);
        c.text(t.import, a.x + 26.0, a.y + 17.0, 11.5, Weight::Medium, Align::Left, TEXT);
        self.hits.push((a, Do::Import));
        let all = self.films.len() + self.pictures.len();
        // What does not fit any more is the oldest.
        let most = ((self.room.left.h - HEAD - 45.0) / (CELL.h + 27.0)) as usize * 2;
        for (place, n) in (all.saturating_sub(most)..all).enumerate() {
            let a = cell(place, CELL.y + 33.0, 19.0);
            c.round(a, 5.0, Rgba(0, 0, 0, 255));
            let hover = self.over(a);
            if let Some(f) = self.films.get(n) {
                if let Some((_, p)) = &f.cover {
                    middle(c, p, a);
                }
                let long = crate::text::clock((f.src.seconds(f.src.frames()) - f.src.seconds(0)).round() as u64);
                let w = c.width(&long, Weight::Medium, 10.0) + 8.0;
                c.round(Area::new(a.right() - w - 4.0, a.y + 4.0, w, 15.0), 3.0, Rgba(0, 0, 0, 150));
                c.text(&long, a.right() - w, a.y + 15.0, 10.0, Weight::Medium, Align::Left, TEXT);
                let name = f.src.path.file_name().unwrap_or_default().to_string_lossy();
                c.text_fit(&name, a.x + 1.0, a.bottom() + 13.0, 10.5, Weight::Regular, Align::Left, DIM, a.w);
                self.hits.push((a, Do::Film(n)));
            } else {
                middle(c, &self.pictures[n - self.films.len()].1, a);
                self.hits.push((a, Do::Picture(n - self.films.len())));
            }
            c.corners(a, 5.0, PANEL);
            if hover {
                let (x, y) = (a.right() - 14.0, a.bottom() - 14.0);
                c.disc(x, y, 9.0, TEXT);
                icon(c, Icon::Plus, x, y, 12.0, BASE);
            }
        }
    }

    fn stickers(&mut self, c: &mut Canvas) {
        const SIDE: f32 = 33.5;
        for n in 0..SHAPES.len() + EMOJI.len() {
            let a = Area::new(LEFT.x + 11.0 + (n % 8) as f32 * SIDE, CELL.y - 4.0 + (n / 8) as f32 * SIDE, SIDE, SIDE);
            if self.over(a) {
                c.round(a, 5.0, KEY);
            }
            let px = (23.0 * c.k).round() as u32;
            let p = self.signs.entry((n, px)).or_insert_with(|| {
                let m = match SHAPES.get(n) {
                    Some(s) => Mark { what: What::Shape(*s), ink: 2, ..Default::default() },
                    None => return look::emoji(EMOJI[n - SHAPES.len()], px).unwrap_or_else(|| Pixmap::new(1, 1).unwrap()),
                };
                m.draw(c.fonts, px as f32 * 0.78).unwrap_or_else(|| Pixmap::new(1, 1).unwrap())
            });
            middle(c, p, a);
            self.hits.push((a, if n < SHAPES.len() { Do::Shape(n) } else { Do::Emoji(n - SHAPES.len()) }));
        }
    }

    /// What is chosen, and what can be changed about it.
    fn chosen(&mut self, c: &mut Canvas, t: &Texts, hot: Rgba) {
        let right = self.room.right;
        let (x, w) = (right.x + 14.0, right.w - 28.0);
        let mut y = right.y + HEAD + 12.0;
        let head = |c: &mut Canvas, s: &str| {
            c.text_fit(s, x, right.y + 27.5, 12.0, Weight::Medium, Align::Left, TEXT, w);
        };
        let Pick::Mark(n) = self.pick else {
            let at = if let Pick::Piece(n) = self.pick { n } else { self.find(self.at).0 };
            let s = &self.films[self.plan.pieces[at].src].src;
            head(c, t.video);
            for (name, value) in [(t.size, format!("{}x{}", s.w, s.h)), (t.rate, s.fps().to_string()), (t.codec, s.codec.label().to_string())] {
                let v = c.width(&value, Weight::Regular, 11.5);
                c.text_fit(name, x, y + 12.0, 11.5, Weight::Regular, Align::Left, DIM, w - v - 10.0);
                c.text(&value, x + w, y + 12.0, 11.5, Weight::Regular, Align::Right, TEXT);
                y += 25.0;
            }
            let z = self.plan.pieces[at].place.zoom;
            self.bar(c, t.scale, &format!("{}%", (z * 100.0).round()), z.max(1.0).ln() / ZOOM.ln(), y + 9.0, Do::Zoom, hot);
            return;
        };
        let m = self.plan.marks[n].clone();
        head(c, match m.what {
            What::Text(_) => t.text,
            What::Picture(_) => t.picture,
            _ => t.sticker,
        });
        if matches!(m.what, What::Text(_)) {
            for (i, style) in STYLES.into_iter().enumerate() {
                let a = Area::new(x + i as f32 * 62.0, y, 56.0, 36.0);
                c.round(a, 5.0, if self.over(a) { KEY } else { TOP });
                let look = Mark { what: What::Text("Aa".into()), style, ink: m.ink, ..Default::default() };
                if let Some(p) = look.draw(c.fonts, 19.0 * c.k) {
                    middle(c, &p, a);
                }
                if m.style == style {
                    if let Some(p) = rounded(Area::new(a.x + 0.7, a.y + 0.7, a.w - 1.4, a.h - 1.4), [4.5; 4]) {
                        c.stroke(&p, 1.4, hot);
                    }
                }
                self.hits.push((a, Do::Style(i)));
            }
            y += 52.0;
        }
        if matches!(m.what, What::Text(_) | What::Shape(_)) {
            c.text(t.color, x, y + 10.0, 11.5, Weight::Regular, Align::Left, DIM);
            y += 20.0;
            for (i, ink) in INKS.into_iter().enumerate() {
                let a = Area::new(x + i as f32 * 26.3, y, 22.0, 22.0);
                c.round(a, 4.0, ink);
                let on = i == m.ink;
                if on || i == 1 {
                    if let Some(p) = rounded(Area::new(a.x - if on { 2.0 } else { 0.0 }, a.y - if on { 2.0 } else { 0.0 }, a.w + if on { 4.0 } else { 0.0 }, a.h + if on { 4.0 } else { 0.0 }), [5.0; 4]) {
                        c.stroke(&p, if on { 1.4 } else { 1.0 }, if on { TEXT } else { FAINT });
                    }
                }
                self.hits.push((Area::new(a.x - 2.0, a.y - 3.0, 26.3, 28.0), Do::Ink(i)));
            }
            y += 38.0;
        }
        self.bar(c, t.size, &format!("{}%", (m.size * 100.0).round()), ((m.size - 0.02) / 0.98).clamp(0.0, 1.0).sqrt(), y, Do::Size, hot);
        self.bar(c, t.turn, &format!("{}°", m.turn.round()), (m.turn + 180.0) / 360.0, y + 48.0, Do::Angle, hot);
    }

    fn bar(&mut self, c: &mut Canvas, name: &str, value: &str, v: f32, y: f32, act: Do, hot: Rgba) {
        let (x, w) = (self.room.right.x + 14.0, self.room.right.w - 28.0);
        c.text(name, x, y + 10.0, 11.5, Weight::Regular, Align::Left, DIM);
        c.text(value, x + w, y + 10.0, 11.5, Weight::Regular, Align::Right, TEXT);
        let mid = y + 27.0;
        let a = Area::new(x + 5.0, mid - 12.0, w - 10.0, 24.0);
        let v = v.clamp(0.0, 1.0) * a.w;
        // One that goes to both sides begins in the middle.
        let from = if act == Do::Angle { a.w / 2.0 } else { 0.0 };
        c.round(Area::new(a.x, mid - 1.0, a.w, 2.0), 1.0, KEY);
        c.round(Area::new(a.x + from.min(v), mid - 1.0, (v - from).abs().max(0.5), 2.0), 1.0, hot);
        c.disc(a.x + v, mid, 5.5, TEXT);
        self.bars.push((act, a));
        self.hits.push((Area::new(x, mid - 12.0, w, 24.0), act));
    }

    /// The name of a shape.
    fn ratio(n: usize, t: &Texts) -> String {
        match RATIOS[n] {
            (0, _) => t.original.into(),
            (a, b) => format!("{a}:{b}"),
        }
    }

    fn ratios(&mut self, c: &mut Canvas, t: &Texts, hot: Rgba) {
        let m = self.room;
        let name = Self::ratio(self.plan.ratio, t);
        let w = c.width(&name, Weight::Medium, 11.5) + 40.0;
        let a = Area::new(m.frame.right() - w, m.play - 13.0, w, 26.0);
        let on = self.over(a) || self.list;
        if on {
            c.round(a, 5.0, KEY);
        }
        let col = if on { TEXT } else { Rgba(190, 190, 195, 255) };
        c.text(&name, a.x + 10.0, a.y + 17.0, 11.5, Weight::Medium, Align::Left, col);
        icon(c, Icon::Down, a.right() - 15.0, a.mid().1, 13.0, col);
        self.hits.push((a, Do::Ratios));
        if !self.list {
            return;
        }
        self.hits.push((Area::new(0.0, 0.0, m.w, m.h), Do::Shut));
        const ROW: f32 = 28.0;
        let wide = RATIOS.iter().enumerate().map(|(n, _)| c.width(&Self::ratio(n, t), Weight::Medium, 11.5)).fold(0.0, f32::max) + 58.0;
        let tall = ROW * RATIOS.len() as f32 + 8.0;
        let p = Area::new(m.frame.right() - wide, a.y - 5.0 - tall, wide, tall);
        c.round(p, 7.0, Rgba(40, 40, 44, 255));
        for (n, (rw, rh)) in RATIOS.into_iter().enumerate() {
            let r = Area::new(p.x + 4.0, p.y + 4.0 + n as f32 * ROW, p.w - 8.0, ROW);
            if self.over(r) {
                c.round(r, 5.0, Rgba(62, 62, 67, 255));
            }
            let s = &self.films[self.plan.pieces[0].src].src;
            let col = if n == self.plan.ratio { hot } else { TEXT };
            let f = fit(if rw == 0 { (s.w, s.h) } else { (rw, rh) }, Area::new(r.x + 9.0, r.mid().1 - 8.0, 16.0, 16.0));
            if let Some(p) = rounded(f, [1.5; 4]) {
                c.stroke(&p, 1.3, col);
            }
            c.text(&Self::ratio(n, t), r.x + 36.0, r.y + 18.0, 11.5, Weight::Medium, Align::Left, col);
            self.hits.push((r, Do::Ratio(n)));
        }
    }

    fn tools(&mut self, c: &mut Canvas, _: &Texts, hot: Rgba) {
        let mid = self.room.frame.mid().0;
        let a = Area::new(mid - 15.0, self.room.play - 15.0, 30.0, 30.0);
        if self.over(a) {
            c.round(a, 5.0, KEY);
        }
        icon(c, if self.playing { Icon::Pause } else { Icon::Play }, mid, self.room.play, 18.0, TEXT);
        self.hits.push((a, Do::Play));
        let w = c.text(&clock(self.at), self.room.frame.x + 6.0, self.room.play + 4.0, 11.5, Weight::Medium, Align::Left, hot);
        c.text(&clock(self.len()), self.room.frame.x + w + 16.0, self.room.play + 4.0, 11.5, Weight::Regular, Align::Left, DIM);

        let (n, f) = self.find(self.at);
        let inside = f > self.plan.pieces[n].frames.start;
        // The two that cut off are for the piece under the line, unless another one is chosen.
        let trim = inside && (self.pick == Pick::None || self.pick == Pick::Piece(n));
        let gone = match self.pick {
            Pick::Mark(_) => true,
            Pick::Piece(_) => self.plan.pieces.len() > 1,
            Pick::None => false,
        };
        let mut x = self.room.low.x + 8.0;
        for (i, on, act, gap) in [
            (Icon::Undo, !self.past.is_empty(), Do::Undo, 0.0),
            (Icon::Redo, !self.next.is_empty(), Do::Redo, 10.0),
            (Icon::Split, inside, Do::Split, 0.0),
            (Icon::Before, trim, Do::Before, 0.0),
            (Icon::Behind, trim, Do::Behind, 0.0),
            (Icon::Trash, gone, Do::Delete, 0.0),
        ] {
            self.sign(c, i, Area::new(x, self.room.tools - 13.0, 28.0, 26.0), 16.0, on, act);
            x += 32.0 + gap;
        }
        let most = self.most();
        self.sign(c, Icon::Minimize, Area::new(self.room.scale().x - 34.0, self.room.tools - 12.0, 24.0, 24.0), 13.0, self.zoom > 1.0, Do::Wider);
        self.sign(c, Icon::Plus, Area::new(self.room.scale().right() + 10.0, self.room.tools - 12.0, 24.0, 24.0), 13.0, self.zoom < most, Do::Closer);
        let v = if most > 1.0 { (self.zoom.ln() / most.ln()) as f32 } else { 0.0 };
        c.round(Area::new(self.room.scale().x, self.room.tools - 1.0, self.room.scale().w, 2.0), 1.0, KEY);
        c.disc(self.room.scale().x + self.room.scale().w * v, self.room.tools, 5.0, TEXT);
        self.hits.push((Area::new(self.room.scale().x - 6.0, self.room.scale().y, self.room.scale().w + 12.0, self.room.scale().h), Do::Scale));
    }

    fn line(&mut self, c: &mut Canvas, hot: Rgba) {
        self.bound();
        let len = self.len();
        c.rect(Area::new(self.room.low.x, self.room.ruler - 3.0, self.room.low.w, 1.0), BASE);
        c.rect(Area::new(self.room.low.x, self.room.line - 3.0, self.room.low.w, LINE_H + 6.0), TRACK);
        self.hits.push((Area::new(self.room.low.x, self.room.ruler - 2.0, self.room.low.w, self.room.low.bottom() - self.room.ruler + 2.0), Do::Lane));
        self.hits.push((Area::new(self.room.low.x, self.room.ruler - 2.0, self.room.low.w, 22.0), Do::Ruler));
        // Marks of time, at least 70 points apart.
        let step = [0.1, 0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0].into_iter().find(|s| s * self.pace() >= 70.0).unwrap_or(3600.0);
        let mut n = (self.left / step).floor().max(0.0) as u64;
        while n as f64 * step <= len + 1e-6 && self.x(n as f64 * step) < self.room.w {
            let (v, x) = (n as f64 * step, self.x(n as f64 * step));
            let s = if step < 1.0 { format!("{}:{:04.1}", v as u64 / 60, v % 60.0) } else { crate::text::clock(v.round() as u64) };
            c.rect(Area::new(x, self.room.ruler + 1.0, 1.0, 11.0), KEY);
            if x + 5.0 + c.width(&s, Weight::Regular, 10.0) < self.room.low.right() - 6.0 {
                c.text(&s, x + 4.0, self.room.ruler + 11.0, 10.0, Weight::Regular, Align::Left, FAINT);
            }
            n += 1;
        }

        let mut begin = 0.0;
        for (n, p) in self.plan.pieces.clone().into_iter().enumerate() {
            let long = length(&self.films, &p);
            let (x0, x1) = (self.x(begin), self.x(begin + long));
            begin += long;
            if x1 < 0.0 || x0 > self.room.w {
                continue;
            }
            let a = Area::new(x0 + 1.0, self.room.line, (x1 - x0 - 2.0).max(1.0), LINE_H);
            c.rect(within(a, self.room.low), hot.mix(PANEL, 0.62));
            let f = &self.films[p.src];
            let wide = (LINE_H - NAME_H) * f.src.w as f32 / f.src.h as f32;
            let first = ((-a.x / wide).floor().max(0.0)) as usize;
            for i in first.. {
                let x = a.x + i as f32 * wide;
                if x >= a.right() || x > self.room.w || f.stills.is_empty() {
                    break;
                }
                let t = f.src.seconds(p.frames.start) + (x + wide / 2.0 - a.x).min(a.w) as f64 / self.pace();
                let at = f.src.frame_at(t);
                let k = f.stills.partition_point(|s| s.0 <= at).max(1) - 1;
                // The next picture begins on the same point, without a gap from rounding.
                c.stamp(&f.stills[k].1, Area::new(x, a.y + NAME_H, (wide + 1.0).min(a.right() - x), a.h - NAME_H));
            }
            let from = a.x.max(self.room.low.x);
            if a.right() - from > 30.0 {
                let name = f.src.path.file_stem().unwrap_or_default().to_string_lossy();
                c.text_fit(&name, from + 10.0, a.y + 11.8, 10.0, Weight::Medium, Align::Left, TEXT, a.right() - from - 20.0);
            }
            c.corners(a, 4.0, TRACK);
            self.hits.push((a, Do::Piece(n)));
            let on = self.pick == Pick::Piece(n);
            if on {
                if let Some(p) = rounded(Area::new(a.x + 1.0, a.y + 1.0, a.w - 2.0, a.h - 2.0), [3.5; 4]) {
                    c.stroke(&p, 1.6, TEXT);
                }
            }
            // Short pieces keep some room to be caught in the middle.
            let edge = (a.w / 4.0).min(9.0);
            for (x, act) in [(a.x, Do::Left(n)), (a.right() - edge, Do::Right(n))] {
                let g = Area::new(x, a.y, edge, a.h);
                if on && a.w > 26.0 {
                    let left = act == Do::Left(n);
                    c.round(Area::new(if left { a.x } else { a.right() - 7.0 }, a.y, 7.0, a.h), 3.0, TEXT);
                    c.round(Area::new(if left { a.x + 2.7 } else { a.right() - 4.3 }, a.mid().1 - 8.0, 1.6, 14.0), 0.8, BASE);
                }
                self.hits.push((g, act));
            }
        }

        for (n, l) in self.lanes().into_iter().enumerate() {
            let m = &self.plan.marks[n];
            let (x0, x1) = (self.x(m.time.start), self.x(m.time.end.min(len)));
            if x1 < 0.0 || x0 > self.room.w || x1 - x0 < 0.5 {
                continue;
            }
            let a = Area::new(x0 + 1.0, self.room.line - 8.0 - (l + 1) as f32 * (MARK_H + 2.0), (x1 - x0 - 2.0).max(3.0), MARK_H);
            let on = self.pick == Pick::Mark(n);
            // Texts are told from pictures at a glance.
            c.round(a, 4.0, if matches!(m.what, What::Text(_)) { Rgba(122, 74, 44, 255) } else { Rgba(58, 72, 118, 255) });
            if on {
                if let Some(p) = rounded(Area::new(a.x + 0.8, a.y + 0.8, a.w - 1.6, a.h - 1.6), [3.5; 4]) {
                    c.stroke(&p, 1.6, TEXT);
                }
            }
            let ink = TEXT;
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
                    c.text_fit(&s.replace('\n', " "), a.x + 24.0, a.y + 14.5, 10.5, Weight::Medium, Align::Left, ink, a.w - 32.0);
                }
            }
            let edge = (a.w / 4.0).min(8.0);
            self.hits.push((a, Do::Mark(n)));
            self.hits.push((Area::new(a.x - 2.0, a.y, edge + 2.0, a.h), Do::Begin(n)));
            self.hits.push((Area::new(a.right() - edge, a.y, edge + 2.0, a.h), Do::End(n)));
        }

        // The gaps at both sides belong to no sheet.
        c.rect(Area::new(0.0, self.room.low.y, self.room.low.x, self.room.low.h), BASE);
        c.rect(Area::new(self.room.low.right(), self.room.low.y, self.room.w - self.room.low.right(), self.room.low.h), BASE);
        c.corners(self.room.low, 6.0, BASE);

        let x = self.x(self.at);
        if (self.room.low.x..self.room.low.right()).contains(&x) {
            c.rect(Area::new(x - 0.75, self.room.ruler + 4.0, 1.5, self.room.low.bottom() - self.room.ruler - 18.0), TEXT);
            c.round(Area::new(x - 4.5, self.room.ruler - 1.0, 9.0, 12.0), 2.5, TEXT);
            self.hits.push((Area::new(x - 7.0, self.room.ruler - 3.0, 14.0, 20.0), Do::Ruler));
        }
        // Where in the whole the visible part lies.
        if self.zoom > 1.001 {
            let all = (self.room.w - PAD * 2.0) as f64;
            let w = (all / self.zoom).max(24.0);
            let part = self.left / (len - len / self.zoom).max(1e-9);
            c.round(Area::new(PAD + ((all - w) * part.clamp(0.0, 1.0)) as f32, self.room.low.bottom() - 8.0, w as f32, 3.0), 1.5, KEY);
        }
    }
}

/// The place of one of the things on the left, two in a row.
fn cell(n: usize, y: f32, name: f32) -> Area {
    Area::new(CELL.x + (n % 2) as f32 * (CELL.w + 8.0), y + (n / 2) as f32 * (CELL.h + 8.0 + name), CELL.w, CELL.h)
}

fn middle(c: &mut Canvas, p: &Pixmap, a: Area) {
    let (w, h) = (p.width() as f32 / c.k, p.height() as f32 / c.k);
    c.lay(p, a.mid().0 - w / 2.0, a.mid().1 - h / 2.0, a);
}

fn within(a: Area, v: Area) -> Area {
    let (x0, y0) = (a.x.max(v.x), a.y.max(v.y));
    Area::new(x0, y0, (a.right().min(v.right()) - x0).max(0.0), (a.bottom().min(v.bottom()) - y0).max(0.0))
}

/// An angle between -180 and 180, a straight one if it is near.
fn straight(a: f32, near: f32) -> f32 {
    let a = (a + 180.0).rem_euclid(360.0) - 180.0;
    let s = (a / 45.0).round() * 45.0;
    if (a - s).abs() < near { s } else { a }
}

/// The part of a line that lies in an area.
fn cut(a: (f32, f32), b: (f32, f32), v: Area) -> Option<((f32, f32), (f32, f32))> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (d, near, far) in [(dx, v.x - a.0, v.right() - a.0), (dy, v.y - a.1, v.bottom() - a.1)] {
        if d.abs() < 1e-3 {
            if near > 0.0 || far < 0.0 {
                return None;
            }
            continue;
        }
        let (p, q) = (near / d, far / d);
        t0 = t0.max(p.min(q));
        t1 = t1.min(p.max(q));
    }
    (t0 < t1).then(|| ((a.0 + dx * t0, a.1 + dy * t0), (a.0 + dx * t1, a.1 + dy * t1)))
}

/// Whether two marks look the same, wherever they are.
fn same(a: &Mark, b: &Mark) -> bool {
    a.what == b.what && a.size == b.size && a.ink == b.ink && a.style == b.style && a.wide == b.wide && a.turn == b.turn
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
        d.add(What::Text("a".into()), 0.1, (Style::Outline, 0));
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
        let y = d.room.line + 30.0;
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
        d.add(What::Shape(Shape::Ring), 0.3, (Style::Outline, 0));
        draw(&mut d);
        let v = d.view();
        d.down(v.mid().0, v.mid().1);
        d.moved(v.mid().0 + v.w / 4.0, v.mid().1);
        d.up(v.mid().0 + v.w / 4.0, v.mid().1, texts());
        assert!((d.plan.marks[0].x - 0.75).abs() < 0.01 && d.plan.marks[0].y == 0.5);
    }

    #[test]
    fn marks_are_stretched_and_turned() {
        let mut d = desk();
        let mut pix = Pixmap::new(W as u32, H as u32).unwrap();
        let mut fonts = Fonts::default();
        let mut draw = |d: &mut Desk| d.draw(&mut Canvas::new(&mut pix, &mut fonts, 1.0), texts(), RED);
        let drag = |d: &mut Desk, a: (f32, f32), b: (f32, f32)| {
            d.down(a.0, a.1);
            d.moved(b.0, b.1);
            d.up(b.0, b.1, texts());
        };
        d.add(What::Shape(Shape::Cross), 0.2, (Style::Plain, 0));
        draw(&mut d);
        let h = d.held[0].1;
        // The right side goes out by its whole width, the left one stays.
        let a = h.at(h.half.0 + 3.0, 0.0);
        assert_eq!(d.hit(a.0, a.1), Some(Do::Side(0, 1)));
        drag(&mut d, a, (a.0 + h.half.0 * 2.0, a.1 + 5.0));
        draw(&mut d);
        let n = d.held[0].1;
        assert!((d.plan.marks[0].wide - 2.0).abs() < 0.02 && (d.plan.marks[0].size - 0.2).abs() < 1e-6);
        assert!(((n.mid.0 - n.half.0) - (h.mid.0 - h.half.0)).abs() < 1.5);
        // The upper one: higher, but as wide as before.
        let a = n.at(0.0, -n.half.1 - 3.0);
        drag(&mut d, a, (a.0, a.1 - n.half.1 * 2.0));
        draw(&mut d);
        let m = d.held[0].1;
        assert!((m.half.1 / n.half.1 - 2.0).abs() < 0.05 && (m.half.0 - n.half.0).abs() < 1.5, "{:?} {:?}", m.half, n.half);
        // By a quarter around its middle.
        let a = d.hits.iter().rev().find(|h| h.1 == Do::Turn(0)).unwrap().0.mid();
        let (x, y) = (a.0 - m.mid.0, a.1 - m.mid.1);
        drag(&mut d, a, (m.mid.0 - y, m.mid.1 + x));
        assert_eq!(d.plan.marks[0].turn, 90.0);
        draw(&mut d);
        // Where its corner was there is nothing now.
        assert_eq!(d.hit(m.mid.0 + m.half.0 - 2.0, m.mid.1 + m.half.1 - 40.0).map(|d| matches!(d, Do::View(_))), Some(m.half.0 - 2.0 < m.half.1 + 6.0));
        d.turn(true);
        assert_eq!(d.plan.marks[0].turn, 0.0);
    }

    #[test]
    fn the_shape_can_be_changed() {
        let mut d = desk();
        let whole = d.size();
        d.press(Do::Ratio(2), texts());
        let (w, h) = d.size();
        assert!((w * 16).abs_diff(h * 9) <= 32, "{w}x{h}");
        let s = d.films[0].src.clone();
        let [x, y, fw, fh] = d.plan.pieces[0].place.rect((s.w, s.h), (w as f32, h as f32));
        assert!(x <= 0.5 && y <= 0.5 && fw >= w as f32 - 1.0 && fh >= h as f32 - 1.0);
        // It can be moved, but no edge comes into the picture.
        d.plan.pieces[0].place.x = 9.0;
        d.hold(0);
        let [x, ..] = d.plan.pieces[0].place.rect((s.w, s.h), (w as f32, h as f32));
        assert!(x.abs() < 0.5);
        d.turn(true);
        assert_eq!((d.size(), d.plan.pieces[0].place), (whole, Place::default()));
    }

    #[test]
    fn a_click_beside_the_film_moves_the_line() {
        let mut d = desk();
        let mut pix = Pixmap::new(W as u32, H as u32).unwrap();
        let mut fonts = Fonts::default();
        d.draw(&mut Canvas::new(&mut pix, &mut fonts, 1.0), texts(), RED);
        for (t, y) in [(3.0, d.room.line - 30.0), (7.0, d.room.line + LINE_H + 20.0), (2.0, d.room.line + 30.0)] {
            let x = d.x(t);
            d.down(x, y);
            d.up(x, y, texts());
            assert!((d.at - t).abs() < 0.03, "{t} {}", d.at);
        }
    }

    #[test]
    fn typing_replaces_the_first_text() {
        let mut d = desk();
        d.press(Do::Text(0), texts());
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
        d.press(Do::Text(0), texts());
        d.letter("abc");
        draw(&mut d);
        // Beside it: nothing is chosen any more.
        // An empty place at the side changes nothing.
        d.down(d.room.right.x + 90.0, d.room.right.bottom() - 20.0);
        d.up(d.room.right.x + 90.0, d.room.right.bottom() - 20.0, texts());
        assert_eq!(d.pick, Pick::Mark(0));
        d.down(d.room.film.x + 160.0, d.room.play);
        d.up(d.room.film.x + 160.0, d.room.play, texts());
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
        let mut s = Arc::try_unwrap(s).unwrap_or_else(|a| Source { path: a.path.clone(), codec: a.codec, w: 1920, h: 1080, header: vec![], prefix: 4, video: a.video.clone(), sound: vec![], shown: a.shown.clone(), rank: a.rank.clone(), keys: a.keys.clone() });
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
            d.picture = Some(part((v.w * 1.25).round() as u32, (v.h * 1.25).round() as u32));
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
            d.tab = Tab::Media;
            shot(&mut d, "1 empty");
            d.jump(3.0);
            d.split();
            d.jump(6.5);
            d.split();
            shot(&mut d, "2 split");
            d.pick = Pick::None;
            d.tab = Tab::Stickers;
            shot(&mut d, "3 stickers");
            d.press(Do::Shape(0), t);
            d.plan.marks[0].x = 0.3;
            d.tab = Tab::Text;
            d.press(Do::Text(0), t);
            d.letter("Бабка погналась за Джейсоном");
            d.plan.marks[1].time.end = 9.0;
            shot(&mut d, "4 text");
            d.pick = Pick::Mark(0);
            d.plan.marks[0].turn = -30.0;
            d.plan.marks[0].wide = 1.4;
            shot(&mut d, "5 arrow");
            d.list = true;
            shot(&mut d, "7 list");
            let was = d.picture.take();
            d.press(Do::Ratio(2), t);
            shot(&mut d, "8 upright");
            d.press(Do::Ratio(0), t);
            d.picture = was;
            d.pick = Pick::None;
            shot(&mut d, "6 none");
        }
    }
}
