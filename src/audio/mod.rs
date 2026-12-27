pub mod aac;
mod mix;
mod wasapi;

use crate::clock::Clock;
use crate::error::Result;
use crate::storage::Packet;
use aac::MfAacEncoder;
use crossbeam_channel::{bounded, Receiver, Sender};
use mix::{samples, ticks, to_bytes, Lane, FRAME};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

pub use wasapi::microphones;

/// How far the mix runs behind real time, so that every device has delivered. 100 ms.
const LAG: i64 = 4800;

/// Changed while recording: the volumes in percent, 0 is off.
#[derive(Default)]
pub struct Controls {
    pub sound: AtomicU32,
    pub mic: AtomicU32,
}

pub struct Block {
    at: i64,
    pcm: Vec<[i16; 2]>,
}

struct Source {
    stop: Arc<AtomicBool>,
    rx: Receiver<Block>,
    lane: Lane,
}

impl Source {
    fn open(loopback: bool, device: &str, c: &Arc<Controls>, clock: Clock) -> Option<Self> {
        let (tx, rx) = bounded(256);
        let stop = Arc::new(AtomicBool::new(false));
        let (s, c, d) = (stop.clone(), c.clone(), device.to_string());
        thread::Builder::new()
            .name(if loopback { "sound" } else { "mic" }.into())
            .spawn(move || wasapi::run(loopback, d, c, clock, s, tx))
            .ok()?;
        Some(Self { stop, rx, lane: Lane::default() })
    }

    fn pull(&mut self) {
        while let Ok(b) = self.rx.try_recv() {
            self.lane.put(b.at, &b.pcm);
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub struct Audio {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Audio {
    /// Sends AAC packets of track 1, and of track 2 with the microphone apart if `separate`.
    pub fn start(controls: Arc<Controls>, mic: String, separate: bool, clock: Clock, tx: Sender<Packet>) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let join = thread::Builder::new().name("mix".into()).spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            if let Err(e) = run(controls, mic, separate, clock, tx, &s) {
                tracing::error!("sound: {e}");
            }
            unsafe { CoUninitialize() };
        })?;
        Ok(Self { stop, join: Some(join) })
    }
}

impl Drop for Audio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn run(controls: Arc<Controls>, mic: String, separate: bool, clock: Clock, tx: Sender<Packet>, stop: &AtomicBool) -> Result<()> {
    let mut enc = vec![MfAacEncoder::new(192)?];
    if separate {
        enc.push(MfAacEncoder::new(160)?);
    }
    // A device is open only while it is wanted: Windows shows when the microphone is in use.
    let mut src: [Option<Source>; 2] = [None, None];
    let mut at = samples(clock.now());
    while !stop.load(Ordering::Relaxed) {
        for (i, want) in [&controls.sound, &controls.mic].into_iter().enumerate() {
            let on = want.load(Ordering::Relaxed) > 0;
            if on && src[i].is_none() {
                src[i] = Source::open(i == 0, if i == 0 { "" } else { &mic }, &controls, clock);
            } else if !on {
                src[i] = None;
            }
        }
        for s in src.iter_mut().flatten() {
            s.pull();
        }
        let behind = samples(clock.now()) - LAG - at - FRAME as i64;
        if behind < 0 {
            thread::sleep(Duration::from_millis(((-behind) / 48).clamp(1, 20) as u64));
            continue;
        }
        if behind > mix::RATE as i64 {
            at += behind; // the computer slept
        }
        let mut out = vec![vec![[0i32; 2]; FRAME]; enc.len()];
        for (i, s) in src.iter_mut().enumerate() {
            if let Some(s) = s {
                s.lane.take(at, &mut out[i.min(enc.len() - 1)]);
            }
        }
        for (n, (e, pcm)) in enc.iter().zip(&out).enumerate() {
            for (data, pts) in e.encode_pcm_i16(&to_bytes(pcm), ticks(at))? {
                let _ = tx.try_send(Packet { track: 1 + n as u8, key: true, pts, data });
            }
        }
        at += FRAME as i64;
    }
    Ok(())
}
