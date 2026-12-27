//! Frame rate, load and temperature. All of it is what Windows counts anyway: nothing is put into the
//! game, and no administrator rights are needed.

use crate::capture::guard::THROUGH;
use crate::encoder::cards;
use std::sync::atomic::Ordering;
use std::time::Instant;
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{GetSystemTimes, OpenProcess, PROCESS_QUERY_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Reading {
    /// None if the program in front draws nothing.
    pub fps: Option<u32>,
    pub gpu: u32,
    pub degrees: Option<u32>,
    pub cpu: u32,
    /// Used and present, in bytes.
    pub video: (u64, u64),
    pub memory: (u64, u64),
}

/// Screens a card may have, for the counters.
const SOURCES: u32 = 4;

pub struct Stats {
    /// Every card with a screen on it counts frames; the first one is the card that is watched.
    luids: Vec<LUID>,
    segments: Vec<u32>,
    total: u64,
    pid: u32,
    process: Option<HANDLE>,
    frames: u64,
    busy: i64,
    /// Idle and whole time of the processor.
    cpu: (u64, u64),
    at: Instant,
}

fn query(kind: D3DKMT_QUERYSTATISTICS_TYPE, luid: LUID, process: HANDLE, id: u32) -> Option<D3DKMT_QUERYSTATISTICS_RESULT> {
    unsafe {
        let mut q: D3DKMT_QUERYSTATISTICS = std::mem::zeroed();
        (q.Type, q.AdapterLuid, q.hProcess) = (kind, luid, process);
        // Segments, nodes and screens are all chosen by one number in the same place.
        q.Anonymous.QueryNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: id };
        D3DKMTQueryStatistics(&q).is_ok().then_some(q.QueryResult)
    }
}

fn since(a: i64, b: i64) -> u64 {
    (a - b).max(0) as u64
}

impl Stats {
    pub fn new() -> Option<Self> {
        let mut list = cards();
        // The big card first: the small one of a laptop only shows the picture.
        list.sort_by_key(|c| std::cmp::Reverse(c.memory));
        let luid = list.first()?.luid;
        let none = HANDLE::default();
        let n = query(D3DKMT_QUERYSTATISTICS_ADAPTER, luid, none, 0).map_or(0, |r| unsafe { r.AdapterInformation.NbSegments });
        let segments = (0..n.min(16))
            .filter(|s| query(D3DKMT_QUERYSTATISTICS_SEGMENT, luid, none, *s).is_some_and(|r| unsafe { r.SegmentInformation.Aperture } == 0))
            .collect();
        let mut s = Self {
            luids: list.iter().map(|c| c.luid).collect(),
            segments,
            total: list[0].memory,
            pid: 0,
            process: None,
            frames: 0,
            busy: 0,
            cpu: (0, 0),
            at: Instant::now(),
        };
        s.read();
        Some(s)
    }

    /// Turns to the program in front. Protected games do not let themselves be asked; for those all
    /// images of the screen are counted instead.
    fn follow(&mut self) -> bool {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
        if pid == self.pid {
            return false;
        }
        self.close();
        self.pid = pid;
        self.process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, false, pid) }.ok();
        true
    }

    fn close(&mut self) {
        if let Some(h) = self.process.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }

    fn count(&self) -> u64 {
        // Led through the compositor, the game counts nothing itself; the screen changes once with every frame of it.
        let own = self.process.filter(|_| !THROUGH.load(Ordering::Relaxed));
        let screens = self.luids.iter().flat_map(|l| (0..SOURCES).map(move |s| (*l, s)));
        screens
            .filter_map(|(l, s)| match own {
                Some(h) => query(D3DKMT_QUERYSTATISTICS_PROCESS_VIDPNSOURCE, l, h, s).map(|r| unsafe { r.ProcessVidPnSourceInformation.Frame }),
                None => query(D3DKMT_QUERYSTATISTICS_VIDPNSOURCE, l, HANDLE::default(), s)
                    .map(|r| unsafe { r.VidPnSourceInformation.GlobalInformation.Frame }),
            })
            .map(u64::from)
            .sum()
    }

    /// Frames a second of the program in front, as exactly as the time between two calls allows. None if
    /// another one has come to the front since the last call.
    pub fn pace(&mut self) -> Option<f32> {
        let other = self.follow();
        let sec = self.at.elapsed().as_secs_f32().max(0.001);
        self.at = Instant::now();
        let frames = self.count();
        let drawn = frames.wrapping_sub(self.frames) as f32 / sec;
        self.frames = frames;
        // Without a look into the program all screens are counted, and that says nothing about this one.
        (!other && self.process.is_some() && drawn < 5000.0).then_some(drawn)
    }

    pub fn read(&mut self) -> Reading {
        let other = self.follow();
        let sec = self.at.elapsed().as_secs_f64().max(0.001);
        self.at = Instant::now();
        let (luid, none) = (self.luids[0], HANDLE::default());

        let frames = self.count();
        let drawn = frames.wrapping_sub(self.frames);
        self.frames = frames;
        let fps = (drawn as f64 / sec).round() as u32;

        let busy = query(D3DKMT_QUERYSTATISTICS_NODE, luid, none, 0).map_or(0, |r| unsafe { r.NodeInformation.GlobalInformation.RunningTime });
        let gpu = since(busy, self.busy) as f64 / 1e5 / sec;
        self.busy = busy;

        let used = |s: &u32| query(D3DKMT_QUERYSTATISTICS_SEGMENT, luid, none, *s).map_or(0, |r| unsafe { r.SegmentInformation.BytesResident });
        let video = self.segments.iter().map(used).sum();

        let now = processor();
        let (idle, all) = (now.0.saturating_sub(self.cpu.0), now.1.saturating_sub(self.cpu.1));
        self.cpu = now;
        let cpu = if all == 0 { 0 } else { 100 - (idle * 100 / all).min(100) as u32 };

        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        let _ = unsafe { GlobalMemoryStatusEx(&mut m) };
        Reading {
            fps: (!other && fps > 0 && fps < 5000).then_some(fps),
            gpu: gpu.round().min(100.0) as u32,
            degrees: degrees(luid),
            cpu,
            video: (video, self.total),
            memory: (m.ullTotalPhys.saturating_sub(m.ullAvailPhys), m.ullTotalPhys),
        }
    }
}

impl Drop for Stats {
    fn drop(&mut self) {
        self.close();
    }
}

fn processor() -> (u64, u64) {
    let (mut idle, mut kernel, mut user) = Default::default();
    let _ = unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) };
    let v = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
    // The kernel time contains the idle time.
    (v(idle), v(kernel) + v(user))
}

/// Temperature of the card.
fn degrees(luid: LUID) -> Option<u32> {
    unsafe {
        let mut o = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
        if D3DKMTOpenAdapterFromLuid(&mut o).is_err() {
            return None;
        }
        let mut d: D3DKMT_ADAPTER_PERFDATA = std::mem::zeroed();
        let mut q = D3DKMT_QUERYADAPTERINFO {
            hAdapter: o.hAdapter,
            Type: KMTQAITYPE_ADAPTERPERFDATA,
            pPrivateDriverData: &mut d as *mut _ as _,
            PrivateDriverDataSize: size_of::<D3DKMT_ADAPTER_PERFDATA>() as u32,
        };
        let ok = D3DKMTQueryAdapterInfo(&mut q).is_ok();
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: o.hAdapter });
        let tenths = d.Temperature;
        (ok && tenths > 0).then_some((tenths + 5) / 10)
    }
}
