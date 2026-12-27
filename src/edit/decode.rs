//! Turns the frames of a film back into pictures on the graphics card, and its sound into samples.

use super::source::{starts, Source, NEVER};
use crate::encoder::Gpu;
use crate::error::{Error, Result};
use crate::settings::Codec;
use std::collections::HashMap;
use std::fs::File;
use std::ops::Range;
use std::path::Path;
use windows::core::{Interface, HSTRING, VARIANT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;

/// Added to all times: a decoder may not like those before zero.
const EARLY: i64 = 100_000_000;

pub struct Decoder {
    mft: IMFTransform,
    streams: (u32, u32),
    /// The decoder brings the pictures itself.
    brings: bool,
    _manager: IMFDXGIDeviceManager,
}

/// What is handed over: the number of the shown frame, a texture and the picture in it.
pub type Each<'a> = &'a mut dyn FnMut(usize, &ID3D11Texture2D, u32) -> Result<()>;

pub fn start() -> Result<()> {
    static ONCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let ok = ONCE.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok() });
    ok.then_some(()).ok_or_else(|| Error::Driver("Media Foundation is missing".into()))
}

fn none(s: &str) -> Error {
    Error::Driver(s.into())
}

impl Decoder {
    pub fn new(gpu: &Gpu, s: &Source) -> Result<Self> {
        start()?;
        let kind = match s.codec {
            Codec::H264 => MFVideoFormat_H264,
            Codec::Hevc => MFVideoFormat_HEVC,
            Codec::Av1 => MFVideoFormat_AV1,
        };
        let list = unsafe {
            let input = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: kind };
            let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
            MFTEnumEx(MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, Some(&input), None, &mut p, &mut n)?;
            let v: Vec<IMFActivate> = (0..n as usize).filter_map(|i| (*p.add(i)).take()).collect();
            windows::Win32::System::Com::CoTaskMemFree(Some(p as *const _));
            v
        };
        let mut fault = Error::CodecUnsupported(s.codec.label());
        for a in list {
            match unsafe { Self::open(gpu, &a, s, kind) } {
                Ok(d) => return Ok(d),
                Err(e) => {
                    tracing::warn!("decoder: {e}");
                    fault = e;
                }
            }
        }
        Err(fault)
    }

    unsafe fn open(gpu: &Gpu, a: &IMFActivate, s: &Source, kind: windows::core::GUID) -> Result<Self> {
        let _ = gpu.context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let mft: IMFTransform = a.ActivateObject()?;
        let at = mft.GetAttributes()?;
        if at.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) == 0 {
            return Err(none("a decoder without the card"));
        }
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(|| none("no device manager"))?;
        manager.ResetDevice(&gpu.device, token)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
        if !s.mixed() {
            // Every picture comes out at once.
            let _ = at.SetUINT32(&MF_LOW_LATENCY, 1);
            if let Ok(api) = mft.cast::<ICodecAPI>() {
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            }
        }
        let (mut i, mut o) = ([0u32], [0u32]);
        // Not implemented means: both are 0.
        let _ = mft.GetStreamIDs(&mut i, &mut o);
        let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &kind)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(s.w, s.h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(s.fps(), 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_MixedInterlaceOrProgressive.0 as u32)?;
        if s.codec != Codec::Av1 {
            t.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &s.header)?;
        }
        mft.SetInputType(i[0], &t, 0)?;
        let mut d = Self { mft, streams: (i[0], o[0]), brings: true, _manager: manager };
        d.choose()?;
        d.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        Ok(d)
    }

    /// Takes the first kind of picture on offer that an encoder can use too.
    unsafe fn choose(&mut self) -> Result<()> {
        for n in 0.. {
            let Ok(t) = self.mft.GetOutputAvailableType(self.streams.1, n) else { break };
            let kind = t.GetGUID(&MF_MT_SUBTYPE)?;
            if kind == MFVideoFormat_NV12 || kind == MFVideoFormat_P010 {
                self.mft.SetOutputType(self.streams.1, &t, 0)?;
                let i = self.mft.GetOutputStreamInfo(self.streams.1)?;
                self.brings = i.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32 != 0;
                return Ok(());
            }
        }
        Err(none("no picture the encoder knows"))
    }

    /// Decodes the shown frames `want` and hands them over in order.
    pub fn frames(&mut self, s: &Source, f: &mut File, want: Range<usize>, each: Each) -> Result<()> {
        let ids = || s.shown[want.clone()].iter().map(|n| *n as usize);
        let (Some(low), Some(last)) = (ids().min(), ids().max()) else { return Ok(()) };
        let mut first = s.key_before(low);
        // A frame that is shown before the whole picture leans on the one before that.
        while first > 0 && s.rank[first] != NEVER && s.rank[first] as usize > want.start {
            first = s.key_before(first - 1);
        }
        let stamp = |n: usize| s.video.samples[n].pts * 10_000_000 / s.video.scale as i64 + EARLY;
        let numbers: HashMap<i64, usize> = (first..=last).filter(|n| s.rank[*n] != NEVER).map(|n| (stamp(n), s.rank[n] as usize)).collect();
        let mut next = want.start;
        let mut hand = |t: i64, x: &ID3D11Texture2D, sub: u32| -> Result<bool> {
            // Rounding inside a decoder may move a time by a little.
            let n = (-20..=20).find_map(|d| numbers.get(&(t + d)));
            if let Some(n) = n.filter(|n| want.contains(n)) {
                if *n != next {
                    return Err(Error::Driver(format!("frame {n} instead of {next}")));
                }
                each(*n, x, sub)?;
                next += 1;
            }
            Ok(next < want.end)
        };
        unsafe {
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            for n in first..=last {
                let mut d = s.read(f, n)?;
                if n == first && (s.codec != Codec::Av1 || !starts(&d)) {
                    d.splice(0..0, s.header.iter().copied());
                }
                let b = MFCreateMemoryBuffer(d.len() as u32)?;
                let mut p = std::ptr::null_mut();
                b.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(d.as_ptr(), p, d.len());
                b.Unlock()?;
                b.SetCurrentLength(d.len() as u32)?;
                let x = MFCreateSample()?;
                x.AddBuffer(&b)?;
                x.SetSampleTime(stamp(n))?;
                x.SetSampleDuration(10_000_000 / s.fps() as i64)?;
                if s.video.samples[n].key {
                    x.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
                }
                loop {
                    match self.mft.ProcessInput(self.streams.0, &x, 0) {
                        Ok(()) => break,
                        Err(e) if e.code() == MF_E_NOTACCEPTING => {
                            if self.take(&mut hand)? == 0 {
                                return Err(none("the decoder is stuck"));
                            }
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                self.take(&mut hand)?;
            }
            self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
            self.take(&mut hand)?;
        }
        if next < want.end {
            return Err(Error::Driver(format!("frame {next} did not come")));
        }
        Ok(())
    }

    /// Takes all pictures that are ready. Returns how many there were.
    unsafe fn take(&mut self, hand: &mut dyn FnMut(i64, &ID3D11Texture2D, u32) -> Result<bool>) -> Result<usize> {
        let mut count = 0;
        loop {
            if !self.brings {
                return Err(none("the decoder has no pictures of its own"));
            }
            let mut b = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: self.streams.1, ..Default::default() }];
            let mut status = 0;
            let r = self.mft.ProcessOutput(0, &mut b, &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut b[0].pSample);
            drop(std::mem::ManuallyDrop::take(&mut b[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(count),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    self.choose()?;
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
            let Some(x) = sample else { continue };
            count += 1;
            let b = x.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>()?;
            let mut p = std::ptr::null_mut();
            b.GetResource(&ID3D11Texture2D::IID, &mut p)?;
            hand(x.GetSampleTime()?, &ID3D11Texture2D::from_raw(p), b.GetSubresourceIndex()?)?;
        }
    }
}

/// Hands over the whole sound of a film from its beginning on: two channels, 48 000 a second.
pub fn sound(path: &Path, each: &mut dyn FnMut(&[[f32; 2]]) -> Result<()>) -> Result<()> {
    start()?;
    unsafe {
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), None)?;
        let track = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        r.SetStreamSelection(track, true)?;
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        r.SetCurrentMediaType(track, None, &t)?;
        let t = r.GetCurrentMediaType(track)?;
        let rate = t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?.max(1);
        let ch = t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
        let mut line = Resampler::new(rate);
        let mut out = Vec::new();
        let mut first = true;
        loop {
            let (mut flags, mut time, mut x) = (0, 0, None);
            r.ReadSample(track, 0, None, Some(&mut flags), Some(&mut time), Some(&mut x))?;
            if let Some(x) = x {
                let mut raw = Vec::new();
                if std::mem::take(&mut first) {
                    // What comes late begins with silence.
                    raw.resize((time.max(0) as f64 / 1e7 * rate as f64).round() as usize, [0.0; 2]);
                }
                let b = x.ConvertToContiguousBuffer()?;
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n))?;
                let v = std::slice::from_raw_parts(p as *const f32, n as usize / 4);
                raw.extend(v.chunks_exact(ch).map(|c| match ch {
                    1 => [c[0], c[0]],
                    // Front left and right, the middle, and those at the back.
                    6 => [c[0] + 0.7 * c[2] + 0.7 * c[4], c[1] + 0.7 * c[2] + 0.7 * c[5]].map(|v| v * 0.6),
                    _ => [c[0], c[1]],
                }));
                b.Unlock()?;
                line.push(&raw, &mut out);
            }
            let end = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            if end {
                line.push(&[[0.0; 2]; 16], &mut out);
            }
            if end || out.len() >= 1 << 15 {
                each(&out)?;
                out.clear();
            }
            if end {
                return Ok(());
            }
        }
    }
}

/// Brings sound to 48 000 samples a second.
struct Resampler {
    rate: u32,
    /// The weights of the sixteen samples around a place, for each place between two samples that comes up.
    table: Vec<[f32; 16]>,
    held: Vec<[f32; 2]>,
    /// The next place, in parts of `table.len()` of a sample of `held`.
    at: usize,
    step: usize,
}

impl Resampler {
    fn new(rate: u32) -> Self {
        let (mut a, mut b) = (rate, 48_000);
        while b > 0 {
            (a, b) = (b, a % b);
        }
        let (parts, step) = ((48_000 / a) as usize, (rate / a) as usize);
        // Going down, what cannot be kept has to be taken out first.
        let cut = (48_000.0 / rate as f64).min(1.0);
        let table = (0..parts)
            .map(|p| {
                let w: Vec<f64> = (0..16)
                    .map(|k| {
                        let x = (k as f64 - 7.0 - p as f64 / parts as f64) * std::f64::consts::PI;
                        let s = if x.abs() < 1e-9 { cut } else { (x * cut).sin() / x };
                        s * (0.5 + 0.5 * (x / 8.5).cos())
                    })
                    .collect();
                let all: f64 = w.iter().sum();
                std::array::from_fn(|k| (w[k] / all) as f32)
            })
            .collect();
        Self { rate, table, held: vec![[0.0; 2]; 7], at: 0, step }
    }

    fn push(&mut self, v: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        if self.rate == 48_000 {
            out.extend_from_slice(v);
            return;
        }
        self.held.extend_from_slice(v);
        let parts = self.table.len();
        while self.at / parts + 16 <= self.held.len() {
            let i = self.at / parts;
            let mut s = [0.0f32; 2];
            for (h, w) in self.held[i..i + 16].iter().zip(&self.table[self.at % parts]) {
                s[0] += h[0] * w;
                s[1] += h[1] * w;
            }
            out.push(s);
            self.at += self.step;
        }
        let gone = (self.at / parts).min(self.held.len());
        self.held.drain(..gone);
        self.at -= gone * parts;
    }
}

#[cfg(test)]
mod tests {
    use super::Resampler;

    #[test]
    fn a_tone_keeps_its_shape_at_another_rate() {
        for rate in [44_100u32, 32_000, 96_000, 48_000] {
            let tone = |t: f64| (t * 1000.0 * std::f64::consts::TAU).sin() as f32;
            let v: Vec<[f32; 2]> = (0..rate / 5).map(|n| [tone(n as f64 / rate as f64); 2]).collect();
            let (mut r, mut out) = (Resampler::new(rate), Vec::new());
            v.chunks(777).for_each(|c| r.push(c, &mut out));
            assert!(out.len() > 9500 && out.len() <= 9600, "{rate}: {}", out.len());
            for (n, s) in out.iter().enumerate().skip(200) {
                assert!((s[0] - tone(n as f64 / 48_000.0)).abs() < 0.02, "{rate} {n}");
            }
        }
    }
}
