//! One capture and one encoder feed both the recording and the replay.

use crate::audio::{Audio, Controls};
use crate::capture::display::find_display;
use crate::capture::Screen;
use crate::clock::{Clock, Pace, Sleeper};
use crate::encoder::{open_gpu, EncodedPacket, Encoder, EncoderConfig, Gpu};
use crate::error::{Error, Result};
use crate::replay::Ring;
use crate::settings::Settings;
use crate::storage::{create_muxer, free_mb, AudioTrackConfig, MuxConfig, Packet};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender, TryRecvError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW};

pub enum Cmd {
    Record(PathBuf),
    Stop,
    /// Length in seconds, or off.
    Replay(Option<u32>),
    /// The replay; the last part of the given length is left out.
    Save(PathBuf, Duration),
    Pointer(bool),
}

#[derive(Debug)]
pub enum Event {
    Started,
    Stopped(Result<PathBuf>),
    Saved(Result<PathBuf>),
    Shot(Result<PathBuf>),
    /// The engine could not start or gave up; it is gone after this.
    Failed(Error),
}

pub type Notify = Arc<dyn Fn(Event) + Send + Sync>;

/// How much may wait for a slow disk before the recording is given up.
const BACKLOG: u64 = 512 << 20;
/// Kept free on the disk.
const RESERVE_MB: u64 = 300;

pub struct Engine {
    tx: Sender<Cmd>,
    join: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(cfg: Settings, controls: Arc<Controls>, notify: Notify) -> Result<Self> {
        let (tx, rx) = unbounded();
        let join = thread::Builder::new().name("engine".into()).spawn(move || {
            let mut task = 0;
            let mm = unsafe { AvSetMmThreadCharacteristicsW(w!("Capture"), &mut task) };
            if let Err(e) = run(&cfg, controls, rx, &notify) {
                tracing::error!("engine: {e}");
                notify(Event::Failed(e));
            }
            if let Ok(h) = mm {
                unsafe {
                    let _ = AvRevertMmThreadCharacteristics(h);
                }
            }
        })?;
        Ok(Self { tx, join: Some(join) })
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    /// Ends the engine; an open recording is finished first.
    pub fn finish(mut self) {
        drop(std::mem::replace(&mut self.tx, bounded(0).0));
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

/// Writes one recording on its own thread, so a busy disk does not hold up the capture.
struct Recording {
    tx: Sender<Arc<Packet>>,
    waiting: Arc<AtomicU64>,
    broken: Arc<AtomicBool>,
    join: JoinHandle<()>,
    base: Option<u64>,
}

impl Recording {
    fn start(path: PathBuf, mux: MuxConfig, notify: &Notify) -> Result<Self> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
            if free_mb(d) < RESERVE_MB {
                return Err(Error::DiskFull);
            }
        }
        let mut file = create_muxer(&path, mux)?;
        let (tx, rx) = unbounded::<Arc<Packet>>();
        let (waiting, broken) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (w, b, n) = (waiting.clone(), broken.clone(), notify.clone());
        let join = thread::Builder::new().name("writer".into()).spawn(move || {
            let mut base = None;
            let mut check = Instant::now();
            let mut fault = None;
            while let Ok(p) = rx.recv() {
                w.fetch_sub(p.data.len() as u64, Ordering::Relaxed);
                if fault.is_some() {
                    continue;
                }
                let from = *base.get_or_insert(p.pts);
                let mut step = || -> Result<()> {
                    file.write(&p, p.pts.saturating_sub(from))?;
                    if check.elapsed() > Duration::from_secs(10) {
                        check = Instant::now();
                        file.checkpoint()?;
                        if free_mb(path.parent().unwrap_or(&path)) < RESERVE_MB {
                            return Err(Error::DiskFull);
                        }
                    }
                    Ok(())
                };
                if let Err(e) = step() {
                    tracing::error!("recording: {e}");
                    fault = Some(e);
                    b.store(true, Ordering::Release);
                }
            }
            // Even after a fault the file is closed: what is in it stays playable.
            let end = file.finish();
            n(Event::Stopped(match (fault, end) {
                (Some(e), _) | (None, Err(e)) => Err(e),
                _ => Ok(path),
            }));
        })?;
        Ok(Self { tx, waiting, broken, join, base: None })
    }

    /// Starts with the first key frame. Sound from before it is left out.
    fn push(&mut self, p: &Arc<Packet>) {
        if self.base.is_none() && p.track == 0 && p.key {
            self.base = Some(p.pts);
        }
        if self.base.is_some_and(|b| p.pts >= b) {
            self.waiting.fetch_add(p.data.len() as u64, Ordering::Relaxed);
            let _ = self.tx.send(p.clone());
        }
    }

    fn stuck(&self) -> bool {
        self.broken.load(Ordering::Acquire) || self.waiting.load(Ordering::Relaxed) > BACKLOG
    }

    fn close(self) {
        drop(self.tx);
        let _ = self.join.join();
    }
}

fn keep_awake(on: bool) {
    unsafe {
        SetThreadExecutionState(if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED
        } else {
            ES_CONTINUOUS
        });
    }
}

struct Video {
    gpu: Gpu,
    screen: Screen,
    enc: Encoder,
    ready: Vec<EncodedPacket>,
    size: (u32, u32, i32),
    drawn: bool,
    /// When the last key frame came.
    keyed: u64,
}

/// A key frame comes every second. Should an encoder forget, it is reminded after this time: without them a
/// file cannot be wound and the replay cannot let go of what is old.
const REMIND: u64 = 15_000_000;

impl Video {
    fn open(cfg: &Settings) -> Result<Self> {
        let gpu = open_gpu(&cfg.gpu, find_display(&cfg.display)?.adapter_luid)?;
        let screen = Screen::open(&cfg.display, &gpu, cfg.cursor, cfg.fps)?;
        let size = (screen.w, screen.h, screen.turn);
        let (w, h) = if matches!(size.2, 2 | 4) { (size.1, size.0) } else { (size.0, size.1) };
        let (w, h) = cfg.output(w, h);
        let enc = Encoder::new(
            &gpu,
            EncoderConfig {
                codec: cfg.codec_for(w, h),
                input_width: size.0,
                input_height: size.1,
                turn: size.2,
                width: w,
                height: h,
                fps: cfg.fps,
                mbps: cfg.mbps,
                kept: None,
            },
        )?;
        tracing::info!("video {w}x{h} {} fps {} Mbps {}", cfg.fps, cfg.mbps, enc.config().codec.label());
        Ok(Self { gpu, screen, enc, ready: Vec::new(), size, drawn: false, keyed: 0 })
    }

    /// Hands a new image to the encoder, if there is one.
    fn look(&mut self, pointer: bool) -> Result<()> {
        let (gpu, enc, ready, size, drawn) = (&self.gpu, &mut self.enc, &mut self.ready, &mut self.size, &mut self.drawn);
        self.screen.grab(gpu, pointer, 0, &mut |i| {
            let now = (i.w, i.h, i.turn);
            if now != *size {
                tracing::info!("screen is now {}x{}", now.0, now.1);
                enc.set_input(gpu, now.0, now.1, now.2)?;
                *size = now;
            }
            enc.load(i, ready)?;
            *drawn = true;
            Ok(())
        })?;
        Ok(())
    }

    /// Encodes the frame for `pts`: a new image if there is one, otherwise the last one again.
    /// False if there is no image yet. What is ready comes back in `out`.
    fn frame(&mut self, pts: u64, key: bool, pointer: bool, out: &mut Vec<Packet>) -> Result<bool> {
        self.look(pointer)?;
        if !self.drawn {
            return Ok(false);
        }
        let late = pts.saturating_sub(self.keyed) > REMIND;
        if late {
            self.keyed = pts;
        }
        self.enc.encode(pts, key || late, &mut self.ready)?;
        for p in &self.ready {
            if p.is_keyframe {
                self.keyed = self.keyed.max(p.pts_100ns);
            } else {
                self.screen.weighed(p.data.len());
            }
        }
        out.extend(self.ready.drain(..).map(|p| Packet { track: 0, key: p.is_keyframe, pts: p.pts_100ns, data: p.data }));
        Ok(true)
    }
}

fn run(cfg: &Settings, controls: Arc<Controls>, rx: Receiver<Cmd>, notify: &Notify) -> Result<()> {
    let mut video = Video::open(cfg)?;
    let clock = Clock::new();
    let (sound_tx, sound) = bounded::<Packet>(1024);
    let audio = Audio::start(controls, cfg.mic_device.clone(), cfg.separate, clock, sound_tx)?;
    let track = |name: &str| AudioTrackConfig {
        sample_rate: 48_000,
        channels: 2,
        audio_specific_config: vec![0x11, 0x90],
        name: name.into(),
    };
    let mut mux = MuxConfig {
        format: cfg.format,
        codec: video.enc.config().codec,
        width: video.enc.config().width,
        height: video.enc.config().height,
        fps_num: cfg.fps,
        fps_den: 1,
        video_codec_config: video.enc.header().to_vec(),
        audio_tracks: if cfg.separate { vec![track("Sound"), track("Microphone")] } else { vec![track("Sound")] },
    };

    let sleeper = Sleeper::new();
    let mut pace = Pace::new(cfg.fps, clock.now());
    let mut start: Option<PathBuf> = None;
    let mut recording: Option<Recording> = None;
    let mut ring: Option<Ring> = None;
    let mut savers: Vec<JoinHandle<()>> = Vec::new();
    let mut want_key = true;
    let mut packets = Vec::new();
    let mut pointer = cfg.cursor;
    let (mut frames, mut skipped) = (0u64, 0u64);

    let result = 'work: loop {
        loop {
            match rx.try_recv() {
                Ok(Cmd::Record(path)) if recording.is_none() => start = Some(path),
                Ok(Cmd::Record(_)) => {}
                Ok(Cmd::Stop) => {
                    if let Some(r) = recording.take() {
                        let mine = crate::encoder::cards().into_iter().find(|c| crate::capture::display::luid_eq(c.luid, video.gpu.luid)).map_or(0, |c| crate::check::load(&c).0[0]);
                        tracing::info!("recording ends: {frames} frames, {skipped} skipped, {mine} MB of video memory");
                        savers.push(thread::spawn(move || r.close()));
                        keep_awake(false);
                    }
                }
                Ok(Cmd::Replay(None)) => ring = None,
                Ok(Cmd::Replay(Some(sec))) => {
                    if ring.is_none() {
                        want_key = true;
                    }
                    ring = Some(Ring::new(sec, cfg.mbps));
                }
                // Looked at first: a replay that cannot be written is not thrown away.
                Ok(Cmd::Save(path, _)) if ring.as_ref().is_some_and(|r| !fits(&path, r.bytes())) => {
                    notify(Event::Saved(Err(Error::DiskFull)))
                }
                Ok(Cmd::Save(path, cut)) => match ring.as_mut().and_then(|r| r.take(clock.now().saturating_sub(cut.as_nanos() as u64 / 100))) {
                    Some(s) => {
                        want_key = true;
                        let (n, m) = (notify.clone(), mux.clone());
                        savers.push(thread::spawn(move || n(Event::Saved(save(&path, s, m).map(|()| path)))));
                    }
                    None => notify(Event::Saved(Err(Error::NoReplay))),
                },
                Ok(Cmd::Pointer(on)) => pointer = on,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'work Ok(()),
            }
        }
        savers.retain(|j| !j.is_finished());

        // Some encoders tell the parameters of the stream only with their first frame.
        if !mux.video_codec_config.is_empty() {
            if let Some(path) = start.take() {
                match Recording::start(path, mux.clone(), notify) {
                    Ok(r) => {
                        recording = Some(r);
                        want_key = true;
                        (frames, skipped) = (0, 0);
                        keep_awake(true);
                        notify(Event::Started);
                    }
                    Err(e) => notify(Event::Stopped(Err(e))),
                }
            }
        }

        while let Ok(p) = sound.try_recv() {
            let p = Arc::new(p);
            if let Some(r) = &mut recording {
                r.push(&p);
            }
            if let Some(r) = &mut ring {
                r.push(&p);
            }
        }

        // One image per video frame is copied, or two on a fast screen, however fast the game runs.
        loop {
            let left = pace.due().saturating_sub(clock.now());
            let Some(arrived) = video.screen.arrived().filter(|_| left > 0) else {
                sleeper.wait(left);
                break;
            };
            if !sleeper.wait_or(left, arrived) {
                break;
            }
            if let Err(e) = video.look(pointer) {
                break 'work Err(e);
            }
        }
        let (pts, lost) = pace.take(clock.now());
        skipped += lost;
        if let Err(e) = video.frame(pts, want_key, pointer, &mut packets).map(|sent| want_key &= !sent) {
            break 'work Err(e);
        }
        for p in packets.drain(..) {
            if p.key && mux.video_codec_config.is_empty() {
                mux.video_codec_config = video.enc.header().to_vec();
            }
            frames += 1;
            let p = Arc::new(p);
            if let Some(r) = &mut recording {
                r.push(&p);
            }
            if let Some(r) = &mut ring {
                r.push(&p);
            }
        }
        if recording.as_ref().is_some_and(Recording::stuck) {
            tracing::error!("the disk cannot keep up or the file failed");
            if let Some(r) = recording.take() {
                savers.push(thread::spawn(move || r.close()));
                keep_awake(false);
            }
        }
    };

    drop(audio);
    keep_awake(false);
    if let Some(r) = recording {
        r.close();
    }
    for j in savers {
        let _ = j.join();
    }
    result
}

fn fits(path: &Path, bytes: u64) -> bool {
    path.parent().is_none_or(|d| {
        let _ = std::fs::create_dir_all(d);
        free_mb(d) >= RESERVE_MB + bytes / (1 << 20)
    })
}

fn save(path: &Path, packets: crate::replay::Snapshot, mux: MuxConfig) -> Result<()> {
    let mut file = create_muxer(path, mux)?;
    let mut base = None;
    let r = packets.each(|p| {
        if base.is_none() && p.track == 0 && p.key {
            base = Some(p.pts);
        }
        match base {
            Some(b) if p.pts >= b => file.write(p, p.pts - b),
            _ => Ok(()),
        }
    });
    if r.is_err() || base.is_none() {
        drop(file);
        let _ = std::fs::remove_file(path);
        return r.and(Err(Error::NoReplay));
    }
    file.finish()
}
