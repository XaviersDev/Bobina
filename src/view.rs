//! What the window, the panel and the notices look like. Nothing here touches Windows:
//! every function takes the state and draws it, and says which areas react to a click.

use crate::gfx::{self, icon, Align, Area, Canvas, Icon, Rgba, Weight, *};
use crate::settings::*;
use crate::text::{clock, Texts};
use std::time::Instant;
use tiny_skia::Pixmap;

pub const W: f32 = 360.0;
pub const H: f32 = 640.0;
pub const PANEL_W: f32 = 312.0;
const NAV: f32 = 60.0;
const HEAD: f32 = 74.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Page {
    Home,
    Files,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pick {
    Gpu,
    Screen,
    Size,
    Rate,
    Bitrate,
    Codec,
    Format,
    Length,
    Mic,
    Side,
    Place,
    StatsPlace,
    Language,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum KeyId {
    Panel,
    Record,
    Save,
    Shot,
    Mic,
    Replay,
    Stats,
}

impl KeyId {
    pub const ALL: [Self; 7] = [Self::Panel, Self::Record, Self::Replay, Self::Save, Self::Shot, Self::Mic, Self::Stats];
}

impl Keys {
    pub fn get(&self, k: KeyId) -> &str {
        match k {
            KeyId::Panel => &self.panel,
            KeyId::Record => &self.record,
            KeyId::Save => &self.save,
            KeyId::Shot => &self.shot,
            KeyId::Mic => &self.mic,
            KeyId::Replay => &self.replay,
            KeyId::Stats => &self.stats,
        }
    }
    pub fn set(&mut self, k: KeyId, v: String) {
        *match k {
            KeyId::Panel => &mut self.panel,
            KeyId::Record => &mut self.record,
            KeyId::Save => &mut self.save,
            KeyId::Shot => &mut self.shot,
            KeyId::Mic => &mut self.mic,
            KeyId::Replay => &mut self.replay,
            KeyId::Stats => &mut self.stats,
        } = v;
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Switch {
    Cursor,
    Added,
    Replay,
    Sound,
    Mic,
    Separate,
    Autostart,
    Tray,
    Beep,
    Gallery,
    Badges,
    Hide,
    Stats,
    Games,
    Updates,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Slider {
    Sound,
    Mic,
    Opacity,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Act {
    Go(Page),
    ToKeys,
    Close,
    Minimize,
    Record,
    SaveReplay,
    Flip(Switch),
    Open(Pick),
    Choose(usize),
    CloseSheet,
    Slide(Slider),
    Color(usize),
    /// A line of the statistics.
    Line(usize),
    ShowFolder,
    EditKey(KeyId),
    /// Turn off the program that holds the shortcuts.
    Disable,
    Update,
    Folder,
    File(usize),
    /// Cut a film: one of the list, or one that is looked for.
    Edit(usize),
    EditOther,
    AskDelete(usize),
    Delete(usize),
    Drag,
}

pub struct Clip {
    pub name: String,
    /// The folder it is in, if that is one inside the main folder.
    pub game: Option<String>,
    pub path: std::path::PathBuf,
    pub bytes: u64,
    pub thumb: Option<Pixmap>,
}

/// Everything the drawing needs to know about the engine.
#[derive(Default, Clone, PartialEq)]
pub struct Status {
    pub recording: bool,
    pub busy: bool,
    pub secs: u64,
    pub replay: bool,
    /// A replay is being written.
    pub saving: bool,
    /// Shortcuts that another program holds, in the order of `KeyId::ALL`.
    pub taken: [bool; KeyId::ALL.len()],
    pub holder: Option<Holder>,
    /// A new version, and whether it is being put in place.
    pub fresh: Option<String>,
    pub updating: bool,
}

/// The program that holds the shortcuts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Holder {
    pub name: &'static str,
    /// There is a button to turn it off.
    pub can: bool,
    /// The button was pressed.
    pub wait: bool,
}

/// Where things that move are right now. Each one is known by a number and has two ends.
#[derive(Default)]
pub struct Motion {
    list: Vec<(u32, bool, Option<Instant>)>,
    /// Something is still on its way: draw again soon.
    pub busy: bool,
}

impl Motion {
    const MS: f32 = 140.0;

    /// From 0, off, to 1, on. Seen for the first time, a thing is where it belongs.
    fn at(&mut self, id: u32, on: bool) -> f32 {
        let Some(e) = self.list.iter_mut().find(|e| e.0 == id) else {
            self.list.push((id, on, None));
            return on as u8 as f32;
        };
        if e.1 != on {
            (e.1, e.2) = (on, Some(Instant::now()));
        }
        let t = e.2.map_or(1.0, |s| s.elapsed().as_secs_f32() * 1000.0 / Self::MS);
        if t >= 1.0 {
            e.2 = None;
            return on as u8 as f32;
        }
        self.busy = true;
        let v = 1.0 - (1.0 - t).powi(3);
        if on { v } else { 1.0 - v }
    }
}

pub fn accent(s: &Settings) -> Rgba {
    let c = COLORS[s.color.min(COLORS.len() - 1)];
    Rgba(c.0, c.1, c.2, 255)
}

pub struct Ui {
    pub motion: Motion,
    pub page: Page,
    pub pick: Option<Pick>,
    pub scroll: f32,
    pub mouse: Option<(f32, f32)>,
    pub key: Option<KeyId>,
    pub ask: Option<usize>,
    /// Turn of the reel, degrees.
    pub turn: f32,
    pub hits: Vec<(Area, Act)>,
    pub tall: f32,
    pub keys_at: f32,
    pub overlay_at: f32,
    pub notice: Option<String>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            motion: Motion::default(),
            page: Page::Home,
            pick: None,
            scroll: 0.0,
            mouse: None,
            key: None,
            ask: None,
            turn: 0.0,
            hits: Vec::new(),
            tall: 0.0,
            keys_at: 0.0,
            overlay_at: 0.0,
            notice: None,
        }
    }
}

pub struct Data<'a> {
    pub t: &'static Texts,
    pub set: &'a Settings,
    pub st: &'a Status,
    pub clips: &'a [Clip],
    /// System name and what to show.
    pub screens: &'a [(String, String)],
    pub mics: &'a [(String, String)],
    /// Names of the graphics cards.
    pub cards: &'a [String],
    /// Turn of the sign that something is being done, degrees.
    pub spin: f32,
}

impl Ui {
    fn over(&self, a: Area) -> bool {
        self.mouse.is_some_and(|(x, y)| a.has(x, y))
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<(Area, Act)> {
        self.hits.iter().rev().find(|(a, _)| a.has(x, y)).copied()
    }

    pub fn draw(&mut self, c: &mut Canvas, d: &Data) {
        self.hits.clear();
        self.motion.busy = false;
        c.clear(BG);
        match self.page {
            Page::Home => self.home(c, d),
            Page::Files => self.files(c, d),
            Page::Settings => self.settings(c, d),
        }
        self.nav(c);
        self.caption(c);
        if let Some(n) = self.notice.clone() {
            let w = c.width(&n, Weight::Medium, 13.0) + 36.0;
            let y = if self.page == Page::Home { 60.0 } else { H - NAV - 50.0 };
            c.round(Area::new((W - w) / 2.0, y, w, 36.0), 18.0, Rgba(52, 52, 56, 255));
            c.text(&n, W / 2.0, y + 22.5, 13.0, Weight::Medium, Align::Center, TEXT);
        }
        if self.pick.is_some() {
            self.sheet(c, d);
        }
    }

    fn caption(&mut self, c: &mut Canvas) {
        self.hits.insert(0, (Area::new(0.0, 0.0, W, 56.0), Act::Drag));
        if self.page == Page::Files {
            let a = Area::new(220.0, 18.0, 32.0, 32.0);
            icon(c, Icon::Pencil, 236.0, 34.0, 17.0, if self.over(a) { TEXT } else { DIM });
            self.hits.push((a, Act::EditOther));
        }
        for (i, x, act) in [(Icon::Folder, 268.0, Act::ShowFolder), (Icon::Minimize, 300.0, Act::Minimize), (Icon::Close, 332.0, Act::Close)] {
            let a = Area::new(x - 16.0, 18.0, 32.0, 32.0);
            let col = if self.over(a) { TEXT } else { DIM };
            icon(c, i, x, 34.0, 17.0, col);
            self.hits.push((a, act));
        }
    }

    fn nav(&mut self, c: &mut Canvas) {
        let y = H - NAV;
        c.rect(Area::new(0.0, y, W, NAV), if self.page == Page::Home { SHEET } else { BG });
        c.rect(Area::new(0.0, y, W, 1.0), LINE);
        for (n, (i, p)) in [(Icon::Home, Page::Home), (Icon::Files, Page::Files), (Icon::Settings, Page::Settings)]
            .into_iter()
            .enumerate()
        {
            let a = Area::new(W / 3.0 * n as f32, y, W / 3.0, NAV);
            let col = if self.page == p {
                TEXT
            } else if self.over(a) {
                DIM
            } else {
                FAINT
            };
            let (x, m) = a.mid();
            icon(c, i, x, m, 23.0, col);
            self.hits.push((a, Act::Go(p)));
        }
    }

    fn home(&mut self, c: &mut Canvas, d: &Data) {
        let (x, r) = (W / 2.0, 100.0);
        let y = if d.st.holder.is_some() || d.st.fresh.is_some() { 226.0 } else { 208.0 };
        let on = d.st.recording;
        let hot = accent(d.set);
        let big = Area::new(x - r, y - r, r * 2.0, r * 2.0);
        let hover = self.mouse.is_some_and(|(mx, my)| (mx - x).hypot(my - y) < r);
        if on {
            c.glow(x, y, r, r + 46.0, hot.alpha(0.34));
        }
        c.disc(x, y, r, Rgba(19, 19, 21, 255));
        let ring = if on {
            hot
        } else if hover {
            Rgba(190, 191, 196, 255)
        } else {
            Rgba(96, 97, 102, 255)
        };
        c.ring(x, y, r, 2.2, ring);
        let mark = if on { hot } else { TEXT };
        reel(c, x, y - 18.0, 27.0, self.turn, mark);
        let label = if on { clock(d.st.secs) } else { d.t.record.to_string() };
        c.text(&label, x, y + 42.0, 19.0, Weight::Regular, Align::Center, TEXT);
        if !d.st.busy {
            self.hits.push((big, Act::Record));
        }

        let a = Area::new(12.0, 18.0, 32.0, 32.0);
        let hover = self.over(a);
        icon(c, if d.set.mic { Icon::Mic } else { Icon::MicOff }, 28.0, 34.0, 18.0, if hover || d.set.mic { TEXT } else { DIM });
        if hover {
            c.text(if d.set.mic { d.t.is_on } else { d.t.is_off }, 50.0, 38.5, 13.0, Weight::Regular, Align::Left, DIM);
        }
        self.hits.push((a, Act::Flip(Switch::Mic)));

        if let Some(o) = d.st.holder.filter(|_| self.notice.is_none()) {
            let a = Area::new(20.0, 58.0, W - 40.0, 48.0);
            c.round(a, 14.0, SHEET);
            c.text(d.t.held, a.x + 14.0, a.y + 20.0, 11.5, Weight::Regular, Align::Left, DIM);
            c.text(o.name, a.x + 14.0, a.y + 37.0, 13.5, Weight::Medium, Align::Left, TEXT);
            if o.can {
                self.disable(c, a, a.right() - 9.0, a.mid().1, d, o);
            }
        } else if let Some(v) = d.st.fresh.as_ref().filter(|_| self.notice.is_none()) {
            let a = Area::new(20.0, 58.0, W - 40.0, 48.0);
            c.round(a, 14.0, SHEET);
            c.text(d.t.fresh, a.x + 14.0, a.y + 20.0, 11.5, Weight::Regular, Align::Left, DIM);
            c.text(v, a.x + 14.0, a.y + 37.0, 13.5, Weight::Medium, Align::Left, TEXT);
            let (right, mid) = (a.right() - 9.0, a.mid().1);
            if d.st.updating {
                spinner(c, right - 15.0, mid, 7.5, d.spin, accent(d.set));
            } else {
                self.button(c, a, right, mid, d.t.update, d, !d.st.recording && !d.st.busy, Act::Update);
            }
        }

        // The key, then the replay: a label, a value and a control, centred as one line.
        let key = d.set.keys.record.replace('+', " ");
        let key = if key.is_empty() { d.t.none.to_string() } else { key };
        let (lw, vw) = (c.width(d.t.key, Weight::Regular, 14.0), c.width(&key, Weight::Regular, 14.0));
        let total = lw + 8.0 + vw + 20.0;
        let (sx, ky) = ((W - total) / 2.0, 372.0);
        let a = Area::new(sx - 10.0, ky - 20.0, total + 20.0, 30.0);
        let h = self.over(a);
        c.text(d.t.key, sx, ky, 14.0, Weight::Regular, Align::Left, DIM);
        let taken = d.st.taken[1];
        c.text(&key, sx + lw + 8.0, ky, 14.0, Weight::Regular, Align::Left, if taken { RED } else { TEXT });
        icon(c, Icon::Right, sx + total - 5.0, ky - 5.0, 13.0, if h { TEXT } else { DIM });
        self.hits.push((a, Act::ToKeys));

        let len = d.t.span(d.set.replay_sec);
        let (lw, vw) = (c.width(d.t.replay, Weight::Regular, 14.0), c.width(&len, Weight::Regular, 14.0));
        let save = if d.st.replay { 34.0 } else { 0.0 };
        let total = lw + 8.0 + vw + 12.0 + 34.0 + save;
        let (sx, ry) = ((W - total) / 2.0, 410.0);
        c.text(d.t.replay, sx, ry, 14.0, Weight::Regular, Align::Left, DIM);
        c.text(&len, sx + lw + 8.0, ry, 14.0, Weight::Regular, Align::Left, if d.set.replay { TEXT } else { DIM });
        self.hits.push((Area::new(sx - 8.0, ry - 20.0, lw + vw + 20.0, 30.0), Act::Open(Pick::Length)));
        let at = sx + lw + 8.0 + vw + 12.0;
        toggle(c, at, ry - 14.5, self.motion.at(Switch::Replay as u32, d.set.replay));
        self.hits.push((Area::new(at - 4.0, ry - 20.0, 42.0, 30.0), Act::Flip(Switch::Replay)));
        if save > 0.0 {
            let a = Area::new(at + 38.0, ry - 20.0, 30.0, 30.0);
            if d.st.saving {
                spinner(c, at + 53.0, ry - 5.0, 7.5, d.spin, hot);
            } else {
                icon(c, Icon::Save, at + 53.0, ry - 5.5, 19.0, if self.over(a) { TEXT } else { DIM });
                self.hits.push((a, Act::SaveReplay));
            }
        }

        let sy = 458.0;
        if let Some(p) = rounded(Area::new(0.0, sy, W, H - sy), [22.0, 22.0, 0.0, 0.0]) {
            c.fill(&p, SHEET);
        }
        let big = format!("{} {}", size_name(d, true), d.set.fps);
        let w = c.width(&big, Weight::Regular, 27.0);
        let a = Area::new((W - w) / 2.0 - 14.0, sy + 24.0, w + 48.0, 40.0);
        let x0 = (W - w - 22.0) / 2.0;
        c.text(&big, x0, sy + 54.0, 27.0, Weight::Regular, Align::Left, TEXT);
        icon(c, Icon::Down, x0 + w + 16.0, sy + 45.0, 14.0, if self.over(a) { TEXT } else { DIM });
        self.hits.push((a, Act::Go(Page::Settings)));
        let name = screen_name(d);
        c.text_fit(&name, W / 2.0, sy + 82.0, 14.0, Weight::Regular, Align::Center, DIM, W - 48.0);
        let nw = c.width(&name, Weight::Regular, 14.0).min(W - 48.0);
        if d.screens.len() > 1 {
            self.hits.push((Area::new((W - nw) / 2.0 - 10.0, sy + 66.0, nw + 20.0, 26.0), Act::Open(Pick::Screen)));
        }
    }

    fn title(&self, c: &mut Canvas, s: &str) {
        c.text(s, 24.0, 42.0, 20.0, Weight::Medium, Align::Left, TEXT);
    }

    fn view(&mut self, tall: f32) -> Area {
        let v = Area::new(0.0, HEAD, W, H - NAV - HEAD);
        self.tall = tall;
        self.scroll = self.scroll.clamp(0.0, (tall - v.h).max(0.0));
        v
    }

    fn bar(&self, c: &mut Canvas, v: Area) {
        if self.tall > v.h {
            let h = (v.h * v.h / self.tall).max(28.0);
            let y = v.y + (v.h - h) * self.scroll / (self.tall - v.h);
            c.round(Area::new(W - 6.0, y, 3.0, h), 1.5, LINE);
        }
    }

    fn files(&mut self, c: &mut Canvas, d: &Data) {
        self.title(c, d.t.files);
        if d.clips.is_empty() {
            c.text(d.t.empty, W / 2.0, 330.0, 14.0, Weight::Regular, Align::Center, FAINT);
            return;
        }
        const ROW: f32 = 64.0;
        let v = self.view(d.clips.len() as f32 * ROW + 8.0);
        c.clip(Some(v));
        for (n, f) in d.clips.iter().enumerate() {
            let y = v.y + n as f32 * ROW - self.scroll;
            if y > v.bottom() || y + ROW < v.y {
                continue;
            }
            let row = Area::new(12.0, y, W - 24.0, ROW - 4.0);
            let hover = self.over(row) && self.over(v);
            if hover {
                c.round(row, 12.0, HOVER);
            }
            let th = Area::new(20.0, y + 9.0, 74.0, 42.0);
            c.round(th, 6.0, SHEET);
            match &f.thumb {
                Some(p) => c.cover(p, th, 6.0),
                None => {
                    let (x, y) = th.mid();
                    icon(c, if f.name.ends_with("png") { Icon::Shot } else { Icon::Play }, x, y, 16.0, FAINT)
                }
            }
            let stem = f.name.rsplit_once('.').map_or(f.name.as_str(), |s| s.0);
            let film = crate::edit::is_film(&f.path);
            let max = if !hover { 222.0 } else if film { 156.0 } else { 190.0 };
            c.text_fit(stem, 106.0, y + 27.0, 13.0, Weight::Medium, Align::Left, TEXT, max);
            let size = d.t.bytes(f.bytes);
            let under = f.game.as_ref().map_or(size.clone(), |g| format!("{g}, {size}"));
            c.text_fit(&under, 106.0, y + 45.0, 12.0, Weight::Regular, Align::Left, DIM, max);
            self.hits.push((clipped(row, v), Act::File(n)));
            if self.ask == Some(n) {
                let w = c.width(d.t.delete, Weight::Medium, 12.5) + 24.0;
                let b = Area::new(W - 20.0 - w, y + 15.0, w, 30.0);
                c.round(b, 15.0, RED);
                c.text(d.t.delete, b.x + w / 2.0, b.y + 19.5, 12.5, Weight::Medium, Align::Center, TEXT);
                self.hits.push((clipped(b, v), Act::Delete(n)));
            } else if hover {
                let b = Area::new(W - 52.0, y + 14.0, 32.0, 32.0);
                icon(c, Icon::Trash, b.x + 16.0, b.y + 16.0, 17.0, if self.over(b) { RED } else { DIM });
                self.hits.push((clipped(b, v), Act::AskDelete(n)));
                if film {
                    let b = Area::new(W - 86.0, y + 14.0, 32.0, 32.0);
                    icon(c, Icon::Pencil, b.x + 16.0, b.y + 16.0, 17.0, if self.over(b) { TEXT } else { DIM });
                    self.hits.push((clipped(b, v), Act::Edit(n)));
                }
            }
        }
        c.clip(None);
        self.bar(c, v);
    }

    fn settings(&mut self, c: &mut Canvas, d: &Data) {
        self.title(c, d.t.setup);
        let v = self.view(self.tall.max(1.0));
        c.clip(Some(v));
        let (t, s) = (d.t, d.set);
        let mut y = v.y - self.scroll;
        let top = y;

        y = self.group(c, y, t.video);
        if d.cards.len() > 1 {
            let name = if d.cards.contains(&s.gpu) { &s.gpu } else { t.auto };
            y = self.row(c, v, y, t.gpu, Side::Value(&short_card(name)), Act::Open(Pick::Gpu));
        }
        if d.screens.len() > 1 {
            y = self.row(c, v, y, t.screen, Side::Value(&screen_name(d)), Act::Open(Pick::Screen));
        }
        y = self.row(c, v, y, t.size, Side::Value(&size_name(d, false)), Act::Open(Pick::Size));
        y = self.row(c, v, y, t.rate, Side::Value(&format!("{} fps", s.fps)), Act::Open(Pick::Rate));
        y = self.row(c, v, y, t.bitrate, Side::Value(&format!("{} {} {}", t.up_to, s.mbps, t.mbit)), Act::Open(Pick::Bitrate));
        y = self.row(c, v, y, t.codec, Side::Value(s.codec.label()), Act::Open(Pick::Codec));
        y = self.row(c, v, y, t.format, Side::Value(s.format.label()), Act::Open(Pick::Format));
        y = self.row(c, v, y, t.cursor, Side::On(s.cursor), Act::Flip(Switch::Cursor));
        y = self.row(c, v, y, t.added, Side::On(s.added), Act::Flip(Switch::Added));

        y = self.group(c, y, t.replay);
        y = self.row(c, v, y, t.replay, Side::On(s.replay), Act::Flip(Switch::Replay));
        y = self.row(c, v, y, t.length, Side::Value(&t.span(s.replay_sec)), Act::Open(Pick::Length));

        y = self.group(c, y, t.audio);
        y = self.row(c, v, y, t.system, Side::On(s.sound), Act::Flip(Switch::Sound));
        if s.sound {
            y = self.slider(c, v, y, s.sound_volume, Slider::Sound);
        }
        y = self.row(c, v, y, t.mic, Side::On(s.mic), Act::Flip(Switch::Mic));
        if s.mic {
            y = self.slider(c, v, y, s.mic_volume, Slider::Mic);
            let name = if s.mic_device.is_empty() { t.default } else { &s.mic_name };
            y = self.row(c, v, y, t.device, Side::Value(name), Act::Open(Pick::Mic));
        }
        if s.mic && s.sound {
            y = self.row(c, v, y, t.separate, Side::On(s.separate), Act::Flip(Switch::Separate));
        }

        self.overlay_at = y - top;
        y = self.group(c, y, t.overlay);
        y = self.colors(c, v, y, t.color, s.color);
        y = self.row(c, v, y, t.side, Side::Value(if s.right { t.right } else { t.left }), Act::Open(Pick::Side));
        y = self.row(c, v, y, t.gallery, Side::On(s.gallery), Act::Flip(Switch::Gallery));
        y = self.row(c, v, y, t.badges, Side::On(s.badges), Act::Flip(Switch::Badges));
        if s.badges {
            y = self.row(c, v, y, t.place, Side::Value(corner(t, s.corner)), Act::Open(Pick::Place));
        }
        y = self.row(c, v, y, t.hide, Side::On(s.hide), Act::Flip(Switch::Hide));
        c.text(t.opacity, 24.0, y + 27.0, 14.5, Weight::Regular, Align::Left, TEXT);
        y = self.slider(c, v, y + 40.0, s.opacity, Slider::Opacity);

        y = self.group(c, y, t.stats);
        y = self.row(c, v, y, t.stats, Side::On(s.stats), Act::Flip(Switch::Stats));
        y = self.row(c, v, y, t.where_, Side::Value(corner(t, s.stats_corner)), Act::Open(Pick::StatsPlace));
        for (n, name) in LINES.iter().enumerate() {
            y = self.row(c, v, y, name, Side::On(s.lines[n]), Act::Line(n));
        }

        self.keys_at = y - top;
        y = self.group(c, y, t.keys);
        if let Some(o) = d.st.holder.filter(|o| o.can) {
            c.text(o.name, 24.0, y + 27.0, 14.5, Weight::Regular, Align::Left, TEXT);
            self.disable(c, v, W - 24.0, y + 22.0, d, o);
            y += 44.0;
        }
        for (n, k) in KeyId::ALL.into_iter().enumerate() {
            let label = key_label(t, k);
            let edit = self.key == Some(k);
            let val = s.keys.get(k).replace('+', " ");
            let side = if edit {
                Side::Edit(t.press)
            } else if val.is_empty() {
                Side::Value(t.none)
            } else if d.st.taken[n] {
                Side::Taken(&val)
            } else {
                Side::Value(&val)
            };
            y = self.row(c, v, y, label, side, Act::EditKey(k));
        }

        y = self.group(c, y, t.app);
        let dir = s.folder.file_name().map(|f| f.to_string_lossy().to_string());
        let dir = dir.unwrap_or_else(|| s.folder.to_string_lossy().to_string());
        y = self.row(c, v, y, t.folder, Side::Folder(&dir), Act::Folder);
        y = self.row(c, v, y, t.games, Side::On(s.games), Act::Flip(Switch::Games));
        let lang = crate::text::LANGS.iter().find(|l| l.0 == s.lang).map_or(t.like_windows, |l| l.1);
        y = self.row(c, v, y, t.language, Side::Value(lang), Act::Open(Pick::Language));
        y = self.row(c, v, y, t.autostart, Side::On(s.autostart), Act::Flip(Switch::Autostart));
        y = self.row(c, v, y, t.tray, Side::On(s.tray), Act::Flip(Switch::Tray));
        y = self.row(c, v, y, t.beep, Side::On(s.beep), Act::Flip(Switch::Beep));
        y = self.row(c, v, y, t.updates, Side::On(s.updates), Act::Flip(Switch::Updates));
        self.tall = y - top + 14.0;
        c.clip(None);
        self.bar(c, v);
    }

    /// The button that turns the holder off, ending at `right`.
    fn disable(&mut self, c: &mut Canvas, v: Area, right: f32, mid: f32, d: &Data, o: Holder) {
        self.button(c, v, right, mid, d.t.disable, d, !o.wait, Act::Disable);
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, c: &mut Canvas, v: Area, right: f32, mid: f32, label: &str, d: &Data, on: bool, act: Act) {
        let w = c.width(label, Weight::Medium, 12.5) + 24.0;
        let b = Area::new(right - w, mid - 15.0, w, 30.0);
        let (back, ink) = if on { (accent(d.set), accent(d.set).ink()) } else { (LINE, DIM) };
        c.round(b, 15.0, back);
        c.text(label, b.x + w / 2.0, b.y + 19.5, 12.5, Weight::Medium, Align::Center, ink);
        if on {
            self.hits.push((clipped(b, v), act));
        }
    }

    fn group(&mut self, c: &mut Canvas, y: f32, name: &str) -> f32 {
        c.text(name, 24.0, y + 24.0, 12.5, Weight::Medium, Align::Left, FAINT);
        y + 36.0
    }

    fn row(&mut self, c: &mut Canvas, v: Area, y: f32, label: &str, side: Side, act: Act) -> f32 {
        const R: f32 = 44.0;
        let a = Area::new(12.0, y, W - 24.0, R);
        if self.over(a) && self.over(v) && self.pick.is_none() {
            c.round(a, 10.0, HOVER);
        }
        let base = y + 27.0;
        let lw = c.text(label, 24.0, base, 14.5, Weight::Regular, Align::Left, TEXT);
        let room = W - 48.0 - lw - 34.0;
        match side {
            Side::On(on) => {
                let at = match act {
                    Act::Flip(s) => self.motion.at(s as u32, on),
                    Act::Line(n) => self.motion.at(100 + n as u32, on),
                    _ => on as u8 as f32,
                };
                toggle(c, W - 24.0 - 34.0, y + 12.5, at)
            }
            Side::Folder(s) => {
                c.text_fit(s, W - 58.0, base, 14.5, Weight::Regular, Align::Right, DIM, room - 16.0);
            }
            Side::Value(s) | Side::Taken(s) => {
                let col = if matches!(side, Side::Taken(_)) { RED } else { DIM };
                c.text_fit(s, W - 42.0, base, 14.5, Weight::Regular, Align::Right, col, room);
                icon(c, Icon::Right, W - 29.0, y + 22.0, 13.0, FAINT);
            }
            Side::Edit(s) => {
                c.text_fit(s, W - 24.0, base, 14.5, Weight::Regular, Align::Right, DIM, room + 16.0);
            }
        }
        self.hits.push((clipped(a, v), act));
        if matches!(side, Side::Folder(_)) {
            let b = Area::new(W - 52.0, y + 6.0, 34.0, 32.0);
            icon(c, Icon::Folder, W - 34.0, y + 22.0, 18.0, if self.over(b) && self.over(v) { TEXT } else { DIM });
            self.hits.push((clipped(b, v), Act::ShowFolder));
        }
        y + R
    }

    fn colors(&mut self, c: &mut Canvas, v: Area, y: f32, label: &str, at: usize) -> f32 {
        c.text(label, 24.0, y + 27.0, 14.5, Weight::Regular, Align::Left, TEXT);
        for (n, col) in COLORS.iter().enumerate() {
            let x = W - 33.0 - 27.0 * (COLORS.len() - 1 - n) as f32;
            c.disc(x, y + 22.0, if n == at { 6.0 } else { 8.0 }, Rgba(col.0, col.1, col.2, 255));
            if n == at {
                c.ring(x, y + 22.0, 9.2, 1.6, TEXT);
            }
            self.hits.push((clipped(Area::new(x - 13.5, y + 7.0, 27.0, 30.0), v), Act::Color(n)));
        }
        y + 44.0
    }

    fn slider(&mut self, c: &mut Canvas, v: Area, y: f32, val: u32, what: Slider) -> f32 {
        let a = Area::new(24.0, y, W - 90.0, 34.0);
        let m = y + 14.0;
        let at = a.x + 6.0 + (a.w - 12.0) * val as f32 / 100.0;
        c.round(Area::new(a.x, m - 1.5, a.w, 3.0), 1.5, LINE);
        c.round(Area::new(a.x, m - 1.5, at - a.x, 3.0), 1.5, DIM);
        c.disc(at, m, 6.0, TEXT);
        c.text(&format!("{val}"), W - 24.0, m + 4.5, 13.0, Weight::Regular, Align::Right, DIM);
        self.hits.push((clipped(a, v), Act::Slide(what)));
        y + 34.0
    }

    /// The options of the open sheet: what is shown and which one is chosen.
    pub fn options(pick: Pick, d: &Data) -> (&'static str, Vec<String>, usize) {
        let (t, s) = (d.t, d.set);
        let find = |v: &[u32], x: u32| v.iter().position(|a| *a == x).unwrap_or(usize::MAX);
        match pick {
            Pick::Gpu => {
                let mut v = vec![t.auto.to_string()];
                v.extend(d.cards.iter().map(|n| short_card(n)));
                (t.gpu, v, d.cards.iter().position(|n| *n == s.gpu).map_or(0, |n| n + 1))
            }
            Pick::Screen => (
                t.screen,
                d.screens.iter().map(|x| x.1.clone()).collect(),
                d.screens.iter().position(|x| x.0 == s.display).unwrap_or(0),
            ),
            Pick::Size => (
                t.size,
                sizes(d).iter().map(|n| if *n == 0 { t.native.into() } else { short_size(*n) }).collect(),
                sizes(d).iter().position(|n| *n == s.size).unwrap_or(0),
            ),
            Pick::Rate => (t.rate, RATES.iter().map(|n| format!("{n} fps")).collect(), find(&RATES, s.fps)),
            Pick::Bitrate => (
                t.bitrate,
                BITRATES.iter().map(|n| format!("{} {n} {}", t.up_to, t.mbit)).collect(),
                find(&BITRATES, s.mbps),
            ),
            Pick::Codec => (
                t.codec,
                Codec::ALL.iter().map(|x| x.label().into()).collect(),
                Codec::ALL.iter().position(|x| *x == s.codec).unwrap_or(0),
            ),
            Pick::Format => (
                t.format,
                Format::ALL.iter().map(|x| x.label().into()).collect(),
                Format::ALL.iter().position(|x| *x == s.format).unwrap_or(0),
            ),
            Pick::Length => (t.length, REPLAYS.iter().map(|n| t.span(*n)).collect(), find(&REPLAYS, s.replay_sec)),
            Pick::Side => (t.side, vec![t.left.into(), t.right.into()], s.right as usize),
            Pick::Place => (t.place, (0..4).map(|n| corner(t, n).into()).collect(), s.corner),
            Pick::StatsPlace => (t.where_, (0..4).map(|n| corner(t, n).into()).collect(), s.stats_corner),
            Pick::Language => {
                let mut v = vec![t.like_windows.to_string()];
                v.extend(crate::text::LANGS.iter().map(|l| l.1.to_string()));
                (t.language, v, crate::text::LANGS.iter().position(|l| l.0 == s.lang).map_or(0, |n| n + 1))
            }
            Pick::Mic => {
                let mut v = vec![t.default.to_string()];
                v.extend(d.mics.iter().map(|m| m.1.clone()));
                let at = if s.mic_device.is_empty() {
                    0
                } else {
                    d.mics.iter().position(|m| m.0 == s.mic_device).map_or(usize::MAX, |n| n + 1)
                };
                (t.mic, v, at)
            }
        }
    }

    fn sheet(&mut self, c: &mut Canvas, d: &Data) {
        let Some(p) = self.pick else { return };
        let (name, list, at) = Self::options(p, d);
        self.hits.clear();
        self.hits.push((Area::new(0.0, 0.0, W, H), Act::CloseSheet));
        c.rect(Area::new(0.0, 0.0, W, H), Rgba(0, 0, 0, 150));
        let row = if list.len() > 9 { 40.0 } else { 44.0 };
        let shown = list.len().min(12);
        let h = 62.0 + row * shown as f32 + 14.0;
        let y = H - h;
        if let Some(q) = rounded(Area::new(0.0, y, W, h), [22.0, 22.0, 0.0, 0.0]) {
            c.fill(&q, SHEET);
        }
        c.round(Area::new(W / 2.0 - 17.0, y + 9.0, 34.0, 4.0), 2.0, Rgba(66, 67, 71, 255));
        c.text(name, 24.0, y + 44.0, 16.0, Weight::Medium, Align::Left, TEXT);
        self.hits.push((Area::new(0.0, y, W, h), Act::Drag));
        for (n, s) in list.iter().take(shown).enumerate() {
            let a = Area::new(12.0, y + 60.0 + row * n as f32, W - 24.0, row);
            if self.over(a) {
                c.round(a, 10.0, HOVER);
            }
            let on = n == at;
            c.text_fit(s, 24.0, a.y + row / 2.0 + 5.0, 14.5, Weight::Regular, Align::Left, if on { TEXT } else { DIM }, W - 84.0);
            if on {
                c.disc(W - 32.0, a.y + row / 2.0, 4.0, TEXT);
            }
            self.hits.push((a, Act::Choose(n)));
        }
    }
}

enum Side<'a> {
    On(bool),
    Value(&'a str),
    Edit(&'a str),
    /// A value to change, and a button that opens the folder.
    Folder(&'a str),
    /// A shortcut that does not work because another program has it.
    Taken(&'a str),
}

fn clipped(a: Area, v: Area) -> Area {
    let (t, b) = (a.y.max(v.y), a.bottom().min(v.bottom()));
    Area::new(a.x, t, a.w, (b - t).max(0.0))
}

pub fn key_label(t: &Texts, k: KeyId) -> &'static str {
    match k {
        KeyId::Panel => t.overlay,
        KeyId::Record => t.record,
        KeyId::Save => t.save_replay,
        KeyId::Shot => t.shot,
        KeyId::Mic => t.mic,
        KeyId::Replay => t.replay,
        KeyId::Stats => t.stats,
    }
}

/// The name without the words every card of the maker has.
fn short_card(s: &str) -> String {
    let s = s.replace("(TM)", "").replace("(R)", "");
    let s = ["NVIDIA ", "AMD ", "Intel "].iter().fold(s.as_str(), |s, m| s.trim_start_matches(m));
    s.trim().to_string()
}

fn corner(t: &Texts, n: usize) -> &'static str {
    [t.top_left, t.top_right, t.bottom_left, t.bottom_right][n.min(3)]
}

fn short_size(n: u32) -> String {
    if n == 2160 { "4K".into() } else { format!("{n}p") }
}

fn screen_height(d: &Data) -> Option<u32> {
    let s = d.screens.iter().find(|x| x.0 == d.set.display).or(d.screens.first());
    s.and_then(|s| s.1.rsplit(' ').next()?.parse().ok())
}

/// The sizes there are on this screen: nothing is made larger than it is.
fn sizes(d: &Data) -> Vec<u32> {
    let most = screen_height(d).unwrap_or(u32::MAX);
    SIZES.into_iter().filter(|n| *n <= most).collect()
}

/// `short` is for the home page: the real height of the screen instead of "Same as screen".
fn size_name(d: &Data, short: bool) -> String {
    if d.set.size != 0 && sizes(d).contains(&d.set.size) {
        return short_size(d.set.size);
    }
    if !short {
        return d.t.native.into();
    }
    screen_height(d).map_or_else(|| "1080p".into(), short_size)
}

fn screen_name(d: &Data) -> String {
    let s = d.screens.iter().find(|x| x.0 == d.set.display).or(d.screens.first());
    s.map_or_else(|| d.t.screen.to_string(), |s| s.1.clone())
}

/// `at` goes from 0, off, to 1, on.
fn toggle(c: &mut Canvas, x: f32, y: f32, at: f32) {
    c.round(Area::new(x, y, 34.0, 19.0), 9.5, Rgba(58, 59, 63, 255).mix(TEXT, at));
    c.disc(x + 9.5 + 15.0 * at, y + 9.5, 6.8, Rgba(150, 151, 156, 255).mix(BG, at));
}

// ---------------------------------------------------------------------------------------------
// The overlay

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Item {
    Setup,
    Close,
    Gallery,
    Clip(usize),
    Record,
    Replay,
    Save,
    Shot,
    Mic,
    Stats,
}

pub struct Panel {
    pub at: Item,
    pub hits: Vec<(Area, Item)>,
    pub motion: Motion,
}

const PANEL_HEAD: f32 = 54.0;
const PANEL_ROW: f32 = 54.0;
/// Pictures in the gallery.
pub const SHOWN: usize = 3;

impl Panel {
    pub fn new() -> Self {
        Self { at: Item::Record, hits: Vec::new(), motion: Motion::default() }
    }

    /// What the arrow keys walk through.
    pub fn items(d: &Data) -> Vec<Item> {
        let mut v = Vec::new();
        if d.set.gallery {
            v.push(Item::Gallery);
        }
        v.extend([Item::Record, Item::Replay]);
        if d.st.replay {
            v.push(Item::Save);
        }
        v.extend([Item::Shot, Item::Mic, Item::Stats]);
        v
    }

    fn gallery(d: &Data) -> f32 {
        match (d.set.gallery, d.clips.is_empty()) {
            (false, _) => 0.0,
            (true, true) => 44.0,
            (true, false) => 112.0,
        }
    }

    pub fn height(d: &Data) -> f32 {
        PANEL_HEAD + Self::gallery(d) + PANEL_ROW * 5.0 + 10.0
    }

    pub fn draw(&mut self, c: &mut Canvas, d: &Data) {
        self.hits.clear();
        self.motion.busy = false;
        c.clear(Rgba(0, 0, 0, 0));
        if !Self::items(d).contains(&self.at) && matches!(self.at, Item::Save | Item::Gallery) {
            self.at = Item::Replay;
        }
        let hot = accent(d.set);
        let back = Rgba(16, 16, 18, (d.set.opacity * 255 / 100) as u8);
        c.round(Area::new(0.0, 0.0, PANEL_W, Self::height(d)), 18.0, back);

        c.text("Bobina", 20.0, 33.0, 15.0, Weight::Medium, Align::Left, TEXT);
        for (i, x, item) in [(Icon::Settings, PANEL_W - 60.0, Item::Setup), (Icon::Close, PANEL_W - 27.0, Item::Close)] {
            icon(c, i, x, 28.0, 18.0, if self.at == item { TEXT } else { DIM });
            self.hits.push((Area::new(x - 16.0, 12.0, 32.0, 32.0), item));
        }

        let mut y = PANEL_HEAD;
        if d.set.gallery {
            let a = Area::new(8.0, y - 4.0, PANEL_W - 16.0, 40.0);
            let on = self.at == Item::Gallery;
            if on {
                c.round(a, 10.0, HOVER);
            }
            icon(c, Icon::Files, 30.0, y + 16.0, 19.0, if on { TEXT } else { DIM });
            c.text(d.t.gallery, 52.0, y + 21.0, 14.5, Weight::Regular, Align::Left, TEXT);
            icon(c, Icon::Right, PANEL_W - 28.0, y + 16.0, 14.0, if on { TEXT } else { DIM });
            self.hits.push((a, Item::Gallery));
            if d.clips.is_empty() {
                c.text(d.t.empty, PANEL_W - 42.0, y + 20.5, 12.5, Weight::Regular, Align::Right, FAINT);
            }
            let w = (PANEL_W - 40.0 - 8.0 * (SHOWN - 1) as f32) / SHOWN as f32;
            for (n, f) in d.clips.iter().take(SHOWN).enumerate() {
                let t = Area::new(20.0 + (w + 8.0) * n as f32, y + 40.0, w, 52.0);
                c.round(t, 8.0, SHEET);
                match &f.thumb {
                    Some(p) => c.cover(p, t, 8.0),
                    None => {
                        let (x, m) = t.mid();
                        icon(c, if f.name.ends_with("png") { Icon::Picture } else { Icon::Play }, x, m, 16.0, FAINT);
                    }
                }
                if self.at == Item::Clip(n) {
                    if let Some(p) = rounded(t, [8.0; 4]) {
                        c.stroke(&p, 1.6, TEXT);
                    }
                }
                self.hits.push((t, Item::Clip(n)));
            }
            y += Self::gallery(d);
        }

        let k = &d.set.keys;
        let rec = d.st.recording;
        let replay = if d.st.replay {
            (k.save.as_str(), format!("{} {}", d.t.do_save, d.t.span(d.set.replay_sec)))
        } else {
            (k.replay.as_str(), d.t.do_on.to_string())
        };
        let rows = [
            (Item::Record, d.t.record, k.record.as_str(), if rec { d.t.do_stop } else { d.t.do_start }.to_string()),
            (Item::Replay, d.t.replay, replay.0, replay.1),
            (Item::Shot, d.t.shot, k.shot.as_str(), d.t.do_save.to_string()),
            (Item::Mic, d.t.mic, k.mic.as_str(), if d.set.mic { d.t.do_off } else { d.t.do_on }.to_string()),
            (Item::Stats, d.t.stats, k.stats.as_str(), if d.set.stats { d.t.do_off } else { d.t.do_on }.to_string()),
        ];
        for (item, label, key, act) in rows {
            let a = Area::new(8.0, y, PANEL_W - 16.0, PANEL_ROW);
            let on = self.at == item;
            if on {
                c.round(a, 12.0, HOVER);
            }
            self.hits.push((a, item));
            let m = y + PANEL_ROW / 2.0;
            let col = if on { TEXT } else { DIM };
            let right = a.right() - 12.0;
            // Room on the right for the buttons of the row.
            let mut taken = 40.0;
            match item {
                Item::Record => {
                    reel(c, 30.0, m, 9.5, 0.0, if rec { hot } else { col });
                    if rec {
                        c.round(Area::new(right - 24.0, m - 7.0, 14.0, 14.0), 3.5, hot);
                        let w = c.text(&clock(d.st.secs), right - 36.0, m + 5.0, 14.0, Weight::Regular, Align::Right, hot);
                        taken = 44.0 + w;
                    } else {
                        c.disc(right - 17.0, m, 7.0, hot);
                    }
                }
                Item::Replay => {
                    icon(c, Icon::Replay, 30.0, m, 20.0, col);
                    toggle(c, right - 34.0, m - 9.5, self.motion.at(Switch::Replay as u32, d.set.replay));
                    if d.st.replay {
                        let b = Area::new(right - 80.0, m - 17.0, 34.0, 34.0);
                        if d.st.saving {
                            spinner(c, right - 63.0, m, 7.5, d.spin, hot);
                        } else {
                            let on = self.at == Item::Save;
                            if on {
                                c.round(b, 10.0, Rgba(255, 255, 255, 26));
                            }
                            icon(c, Icon::Save, right - 63.0, m - 0.5, 20.0, if on { TEXT } else { DIM });
                        }
                        self.hits.push((b, Item::Save));
                        taken = 84.0;
                    }
                }
                Item::Shot => {
                    icon(c, Icon::Picture, 30.0, m, 20.0, col);
                    icon(c, Icon::Shot, right - 17.0, m, 20.0, col);
                }
                Item::Stats => {
                    icon(c, Icon::Stats, 30.0, m, 20.0, col);
                    toggle(c, right - 34.0, m - 9.5, self.motion.at(Switch::Stats as u32, d.set.stats));
                }
                _ => {
                    icon(c, if d.set.mic { Icon::Mic } else { Icon::MicOff }, 30.0, m, 20.0, col);
                    toggle(c, right - 34.0, m - 9.5, self.motion.at(Switch::Mic as u32, d.set.mic));
                }
            }
            let room = right - taken - 52.0;
            if key.is_empty() {
                c.text_fit(label, 52.0, m + 5.0, 14.5, Weight::Regular, Align::Left, TEXT, room);
            } else {
                c.text_fit(label, 52.0, m - 3.5, 14.5, Weight::Regular, Align::Left, TEXT, room);
                let w = c.text_fit(&key.replace('+', " "), 52.0, m + 14.5, 12.0, Weight::Regular, Align::Left, DIM, room);
                c.text_fit(&act, 52.0 + w + 7.0, m + 14.5, 12.0, Weight::Regular, Align::Left, FAINT, room - w - 7.0);
            }
            y += PANEL_ROW;
        }
    }
}

/// A short notice in the corner of the screen.
pub fn notice_size(fonts: &mut Fonts, s: &str) -> (f32, f32) {
    (fonts.width(s, Weight::Medium, 13.5) + 56.0, 40.0)
}

pub fn notice(c: &mut Canvas, s: &str, mark: Rgba) {
    c.clear(Rgba(0, 0, 0, 0));
    let w = c.width(s, Weight::Medium, 13.5) + 56.0;
    c.round(Area::new(0.0, 0.0, w, 40.0), 14.0, Rgba(16, 16, 18, 240));
    gfx::reel(c, 22.0, 20.0, 8.5, 0.0, mark);
    c.text(s, 40.0, 24.8, 13.5, Weight::Medium, Align::Left, TEXT);
}

/// What runs right now, as small signs in a corner: replay, recording, microphone.
pub fn badges_size(on: [bool; 3]) -> (f32, f32) {
    (on.iter().filter(|b| **b).count() as f32 * 22.0 + 8.0, 28.0)
}

pub fn badges(c: &mut Canvas, on: [bool; 3], hot: Rgba) {
    c.clear(Rgba(0, 0, 0, 0));
    let (w, h) = badges_size(on);
    c.round(Area::new(0.0, 0.0, w, h), 10.0, Rgba(16, 16, 18, 190));
    let mut x = 15.0;
    for (n, _) in on.iter().enumerate().filter(|b| *b.1) {
        match n {
            0 => icon(c, Icon::Replay, x, h / 2.0, 16.0, TEXT),
            1 => c.disc(x, h / 2.0, 5.0, hot),
            _ => icon(c, Icon::Mic, x, h / 2.0, 16.0, TEXT),
        }
        x += 22.0;
    }
}

/// Frame rate and load: a name and a value on every line.
const STAT: f32 = 17.0;
const STAT_W: f32 = 116.0;

pub fn stats_size(set: &Settings) -> (f32, f32) {
    (STAT_W, set.lines.iter().filter(|b| **b).count() as f32 * STAT + 13.0)
}

/// `values` go with `LINES`; each has a main and a second part.
pub fn stats(c: &mut Canvas, set: &Settings, values: &[[String; 2]; LINES.len()]) {
    c.clear(Rgba(0, 0, 0, 0));
    let (w, h) = stats_size(set);
    c.round(Area::new(0.0, 0.0, w, h), 9.0, Rgba(12, 12, 14, 178));
    let hot = accent(set);
    let mut y = 6.5;
    for (n, name) in LINES.iter().enumerate().filter(|l| set.lines[l.0]) {
        let base = y + 12.6;
        c.text(name, 10.0, base, 11.5, Weight::Medium, Align::Left, Rgba(176, 177, 182, 255));
        let [main, more] = &values[n];
        let col = if n == 0 { hot } else { TEXT };
        let vw = c.text(main, w - 10.0, base, 11.5, Weight::Medium, Align::Right, col);
        if !more.is_empty() {
            c.text(more, w - 10.0 - vw - 7.0, base, 11.5, Weight::Medium, Align::Right, TEXT);
        }
        y += STAT;
    }
}

// ---------------------------------------------------------------------------------------------
// The installer

pub const SETUP_W: f32 = 720.0;
pub const SETUP_H: f32 = 440.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SetupAct {
    Close,
    Minimize,
    Folder,
    Desktop,
    Go,
}

pub struct SetupData<'a> {
    pub t: &'static Texts,
    pub back: &'a Pixmap,
    pub dir: &'a str,
    /// A shortcut on the desktop is wanted.
    pub desktop: bool,
    /// Take the program away.
    pub remove: bool,
    /// Another version is there already.
    pub again: bool,
    pub busy: bool,
    pub failed: bool,
    pub mouse: Option<(f32, f32)>,
    pub spin: f32,
}

pub fn setup(c: &mut Canvas, d: &SetupData) -> Vec<(Area, SetupAct)> {
    const TOP: f32 = 340.0;
    let mut hits = Vec::new();
    let over = |a: Area| d.mouse.is_some_and(|(x, y)| a.has(x, y));
    c.clear(BG);
    c.cover(d.back, Area::new(0.0, 0.0, SETUP_W, TOP), 0.0);
    gfx::reel(c, 66.0, 205.0, 31.0, 0.0, TEXT);
    c.text("Bobina", 114.0, 221.0, 46.0, Weight::Medium, Align::Left, TEXT);
    for (i, x, act) in [(Icon::Minimize, SETUP_W - 62.0, SetupAct::Minimize), (Icon::Close, SETUP_W - 28.0, SetupAct::Close)] {
        let a = Area::new(x - 17.0, 10.0, 34.0, 34.0);
        icon(c, i, x, 27.0, 19.0, if over(a) { TEXT } else { Rgba(200, 190, 192, 255) });
        hits.push((a, act));
    }

    let button = Area::new(SETUP_W - 28.0 - 168.0, TOP + 18.0, 168.0, 64.0);
    let field = Area::new(28.0, TOP + 18.0, button.x - 20.0 - 28.0, 36.0);
    let folder = !d.remove && !d.busy;
    c.round(field, 10.0, Rgba(36, 36, 39, 255));
    c.text_fit(d.dir, field.x + 14.0, field.y + 23.0, 13.5, Weight::Regular, Align::Left, if d.remove { DIM } else { TEXT }, field.w - if d.remove { 28.0 } else { 62.0 });
    if !d.remove {
        icon(c, Icon::Folder, field.right() - 22.0, field.y + 18.0, 19.0, if folder && over(field) { TEXT } else { DIM });
    }
    if folder {
        hits.push((field, SetupAct::Folder));
    }

    let base = TOP + 75.0;
    if d.failed {
        c.text_fit(d.t.e_write, 28.0, base, 13.5, Weight::Regular, Align::Left, Rgba(255, 92, 98, 255), field.w);
    } else if d.remove {
        c.text(d.t.kept, 28.0, base, 13.5, Weight::Regular, Align::Left, DIM);
    } else {
        let b = Area::new(28.0, base - 13.5, 18.0, 18.0);
        if d.desktop {
            c.round(b, 5.0, RED);
            c.line(&[(b.x + 4.6, b.y + 9.4), (b.x + 7.8, b.y + 12.5), (b.x + 13.4, b.y + 6.2)], 1.8, TEXT);
        } else {
            c.round(b, 5.0, Rgba(52, 52, 56, 255));
        }
        let w = c.text(d.t.desktop, 56.0, base, 13.5, Weight::Regular, Align::Left, DIM);
        hits.push((Area::new(24.0, base - 18.0, w + 40.0, 27.0), SetupAct::Desktop));
    }

    let (x, y) = button.mid();
    c.round(button, 14.0, if d.busy { Rgba(36, 36, 39, 255) } else if over(button) { Rgba(255, 58, 68, 255) } else { RED });
    if d.busy {
        spinner(c, x, y, 10.0, d.spin, TEXT);
    } else {
        let s = if d.remove { d.t.delete } else if d.again { d.t.update } else { d.t.install };
        c.text(s, x, y + 6.0, 17.0, Weight::Medium, Align::Center, TEXT);
        hits.push((button, SetupAct::Go));
    }
    hits
}
