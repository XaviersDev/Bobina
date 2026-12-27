//! Encoders of AMD and Intel, through the interface every graphics driver brings for Windows.

use super::convert::Converter;
use super::{EncodedPacket, EncoderConfig, Gpu};
use crate::capture::Image;
use crate::error::{Error, Result};
use crate::settings::Codec;
use crate::storage::split_annex_b_nals;
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use windows::core::{Interface, GUID, VARIANT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;

/// How many images may be with the encoder at a time.
const SURFACES: u32 = 10;

pub struct MfEncoder {
    mft: IMFTransform,
    events: IMFMediaEventGenerator,
    api: ICodecAPI,
    surfaces: IMFVideoSampleAllocatorEx,
    converter: Converter,
    pub config: EncoderConfig,
    pub header: Vec<u8>,
    /// Images the encoder has asked for.
    wanted: u32,
    drained: bool,
    next: Option<IMFSample>,
    last: Option<IMFSample>,
    /// Images that were shown more than once: the encoder may still read them.
    shown: VecDeque<IMFSample>,
    /// (input, output) stream numbers.
    streams: (u32, u32),
    duration: i64,
    // Kept for as long as the encoder uses it.
    _manager: IMFDXGIDeviceManager,
}

fn subtype(c: Codec) -> GUID {
    match c {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
        Codec::Av1 => MFVideoFormat_AV1,
    }
}

fn start() -> Result<()> {
    static ONCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let ok = ONCE.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).is_ok() });
    ok.then_some(()).ok_or_else(|| Error::Driver("Media Foundation is missing".into()))
}

/// The hardware encoders of one card for a codec.
fn find(gpu: &Gpu, codec: Codec) -> Result<Vec<IMFActivate>> {
    start()?;
    unsafe {
        let mut at = None;
        MFCreateAttributes(&mut at, 1)?;
        let at = at.ok_or_else(|| Error::Driver("no attributes".into()))?;
        let luid = std::slice::from_raw_parts(&gpu.luid as *const _ as *const u8, 8);
        at.SetBlob(&MFT_ENUM_ADAPTER_LUID, luid)?;
        let out = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
        let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&out),
            &at,
            &mut p,
            &mut n,
        )?;
        let list = (0..n as usize).filter_map(|i| (*p.add(i)).take()).collect();
        windows::Win32::System::Com::CoTaskMemFree(Some(p as *const _));
        Ok(list)
    }
}

impl MfEncoder {
    pub fn new(gpu: &Gpu, config: EncoderConfig) -> Result<Self> {
        let list = find(gpu, config.codec)?;
        let mut fault = Error::CodecUnsupported(config.codec.label());
        for a in list {
            match unsafe { Self::open(gpu, &a, config.clone()) } {
                Ok(e) => return Ok(e),
                Err(e) => {
                    tracing::warn!("encoder: {e}");
                    fault = e;
                    let _ = unsafe { a.ShutdownObject() };
                }
            }
        }
        Err(fault)
    }

    unsafe fn open(gpu: &Gpu, a: &IMFActivate, mut config: EncoderConfig) -> Result<Self> {
        config.width &= !1;
        config.height &= !1;
        if config.kept.as_ref().is_some_and(|k| k.deep) {
            return Err(Error::CodecUnsupported(config.codec.label()));
        }
        let (w, h) = (config.width, config.height);
        // The encoder works on the device from its own threads.
        let _ = gpu.context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let mft: IMFTransform = a.ActivateObject()?;
        let at = mft.GetAttributes()?;
        at.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
        let _ = at.SetUINT32(&MF_LOW_LATENCY, 1);

        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.ok_or_else(|| Error::Driver("no device manager".into()))?;
        manager.ResetDevice(&gpu.device, token)?;
        mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

        let api: ICodecAPI = mft.cast()?;
        let bps = config.mbps.saturating_mul(1_000_000);
        let set = |id: &GUID, v: u32| {
            if let Err(e) = api.SetValue(id, &VARIANT::from(v)) {
                tracing::debug!("encoder setting {id:?} = {v}: {}", e.message());
            }
        };
        let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
        // The chosen bitrate is the ceiling here too; on average the encoder aims lower.
        set(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32);
        set(&CODECAPI_AVEncCommonMeanBitRate, bps / 10 * 7);
        set(&CODECAPI_AVEncCommonMaxBitRate, bps);
        set(&CODECAPI_AVEncCommonBufferSize, bps);
        set(&CODECAPI_AVEncMPVGOPSize, config.fps.max(15));
        set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);

        let pair = |a: u32, b: u32| (a as u64) << 32 | b as u64;
        let video = |sub: GUID| -> Result<IMFMediaType> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
            t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w, h))?;
            t.SetUINT64(&MF_MT_FRAME_RATE, pair(config.fps, 1))?;
            t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
            t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
            Ok(t)
        };
        let (mut i, mut o) = ([0u32], [0u32]);
        // Not implemented means: both are 0.
        let _ = mft.GetStreamIDs(&mut i, &mut o);
        let out = video(subtype(config.codec))?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bps / 10 * 7)?;
        if config.codec == Codec::H264 {
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        mft.SetOutputType(o[0], &out, 0)?;
        let input = video(MFVideoFormat_NV12)?;
        mft.SetInputType(i[0], &input, 0)?;

        let mut p = std::ptr::null_mut();
        MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut p)?;
        let surfaces = IMFVideoSampleAllocatorEx::from_raw(p);
        surfaces.SetDirectXManager(&manager)?;
        let mut at = None;
        MFCreateAttributes(&mut at, 1)?;
        let at = at.ok_or_else(|| Error::Driver("no attributes".into()))?;
        at.SetUINT32(&MF_SA_D3D11_BINDFLAGS, (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0) as u32)?;
        surfaces.InitializeSampleAllocatorEx(3, SURFACES, &at, &input)?;

        let converter = Converter::new(&gpu.device, &gpu.context, (config.input_width, config.input_height), (w, h), config.turn);
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
        mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        let mut e = Self {
            events: mft.cast()?,
            mft,
            api,
            surfaces,
            converter,
            header: Vec::new(),
            wanted: 0,
            drained: false,
            next: None,
            last: None,
            shown: VecDeque::new(),
            streams: (i[0], o[0]),
            duration: 10_000_000 / config.fps.max(1) as i64,
            config,
            _manager: manager,
        };
        e.read_header();
        Ok(e)
    }

    pub fn set_input(&mut self, gpu: &Gpu, w: u32, h: u32, turn: i32) -> Result<()> {
        let c = &mut self.config;
        self.converter = Converter::new(&gpu.device, &gpu.context, (w, h), (c.width, c.height), turn);
        (c.input_width, c.input_height, c.turn) = (w, h, turn);
        Ok(())
    }

    fn read_header(&mut self) {
        unsafe {
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            if let Ok(t) = self.mft.GetOutputCurrentType(self.streams.1) {
                if t.GetAllocatedBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut p, &mut n).is_ok() && n > 0 {
                    self.header = std::slice::from_raw_parts(p, n as usize).to_vec();
                    windows::Win32::System::Com::CoTaskMemFree(Some(p as *const _));
                }
            }
        }
    }

    /// Takes over an image for the next call of `encode`.
    pub fn load(&mut self, image: &Image, out: &mut Vec<EncodedPacket>) -> Result<()> {
        let (s, t) = self.free(out)?;
        self.converter.convert(image, &t)?;
        self.next = Some(s);
        Ok(())
    }

    /// The same with a picture that is drawn in place.
    pub fn fill(&mut self, draw: &mut dyn FnMut(&ID3D11Texture2D) -> Result<()>, out: &mut Vec<EncodedPacket>) -> Result<()> {
        let (s, t) = self.free(out)?;
        draw(&t)?;
        self.next = Some(s);
        Ok(())
    }

    /// Has everything encoded that was handed in. Another picture may follow.
    pub fn drain(&mut self, out: &mut Vec<EncodedPacket>) -> Result<()> {
        self.drained = false;
        unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        let from = Instant::now();
        while !self.drained {
            if from.elapsed() > Duration::from_secs(3) {
                return Err(Error::Driver("the encoder does not answer".into()));
            }
            self.collect(out)?;
            std::thread::sleep(Duration::from_micros(300));
        }
        self.wanted = 0;
        self.next = None;
        self.last = None;
        self.shown.clear();
        unsafe { self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)? };
        Ok(())
    }

    fn free(&mut self, out: &mut Vec<EncodedPacket>) -> Result<(IMFSample, ID3D11Texture2D)> {
        unsafe {
            self.next = None;
            let s = self.surface(out)?;
            let buffer = s.GetBufferByIndex(0)?;
            let mut p = std::ptr::null_mut();
            buffer.cast::<IMFDXGIBuffer>()?.GetResource(&ID3D11Texture2D::IID, &mut p)?;
            let t = ID3D11Texture2D::from_raw(p);
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            Ok((s, t))
        }
    }

    /// Hands in an image, or the last one again, and appends what is ready to `out`. The encoder works
    /// a frame or two behind, so the packets belong to earlier images.
    pub fn encode(&mut self, pts: u64, key: bool, out: &mut Vec<EncodedPacket>) -> Result<()> {
        let from = Instant::now();
        self.collect(out)?;
        while self.wanted == 0 {
            if from.elapsed() > Duration::from_millis(400) {
                return Err(Error::Driver("the encoder does not answer".into()));
            }
            std::thread::sleep(Duration::from_micros(300));
            self.collect(out)?;
        }
        unsafe {
            let sample = match self.next.take() {
                Some(s) => {
                    self.last = Some(s.clone());
                    s
                }
                None => {
                    let Some(l) = &self.last else { return Ok(()) };
                    let s = MFCreateSample()?;
                    s.AddBuffer(&l.GetBufferByIndex(0)?)?;
                    self.shown.push_back(l.clone());
                    if self.shown.len() > 4 {
                        self.shown.pop_front();
                    }
                    s
                }
            };
            sample.SetSampleTime(pts as i64)?;
            sample.SetSampleDuration(self.duration)?;
            if key {
                let _ = self.api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
            }
            self.mft.ProcessInput(self.streams.0, &sample, 0)?;
            self.wanted -= 1;
        }
        self.collect(out)
    }

    /// A free image. If all of them are with the encoder, it is given a moment.
    unsafe fn surface(&mut self, out: &mut Vec<EncodedPacket>) -> Result<IMFSample> {
        let from = Instant::now();
        loop {
            match self.surfaces.AllocateSample() {
                Ok(s) => return Ok(s),
                Err(e) if e.code() != MF_E_SAMPLEALLOCATOR_EMPTY || from.elapsed() > Duration::from_millis(400) => return Err(e.into()),
                Err(_) => {
                    self.shown.clear();
                    std::thread::sleep(Duration::from_micros(300));
                    self.collect(out)?;
                }
            }
        }
    }

    #[allow(non_upper_case_globals)]
    fn collect(&mut self, out: &mut Vec<EncodedPacket>) -> Result<()> {
        loop {
            let e = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            unsafe { e.GetStatus()?.ok()? };
            match MF_EVENT_TYPE(unsafe { e.GetType()? } as i32) {
                METransformNeedInput => self.wanted += 1,
                METransformHaveOutput => self.take(out)?,
                METransformDrainComplete => self.drained = true,
                _ => {}
            }
        }
    }

    fn take(&mut self, out: &mut Vec<EncodedPacket>) -> Result<()> {
        unsafe {
            let mut b = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: self.streams.1, ..Default::default() }];
            let mut status = 0;
            let r = self.mft.ProcessOutput(0, &mut b, &mut status);
            let sample = std::mem::ManuallyDrop::take(&mut b[0].pSample);
            drop(std::mem::ManuallyDrop::take(&mut b[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let t = self.mft.GetOutputAvailableType(self.streams.1, 0)?;
                    self.mft.SetOutputType(self.streams.1, &t, 0)?;
                    self.read_header();
                    return Ok(());
                }
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(e.into()),
            }
            let Some(s) = sample else { return Ok(()) };
            let buffer = s.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut p, None, Some(&mut n))?;
            let mut data = std::slice::from_raw_parts(p, n as usize).to_vec();
            let _ = buffer.Unlock();
            // The mark between two images has no place in a file.
            if self.config.codec == Codec::Av1 && data.starts_with(&[0x12, 0]) {
                data.drain(..2);
            }
            let key = s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            if key && self.header.is_empty() {
                self.header = header(self.config.codec, &data);
            }
            if !data.is_empty() {
                out.push(EncodedPacket { data, pts_100ns: s.GetSampleTime()?.max(0) as u64, is_keyframe: key });
            }
            Ok(())
        }
    }
}

impl Drop for MfEncoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
            let _ = self.surfaces.UninitializeSampleAllocator();
        }
    }
}

/// The parameter sets at the start of the first key frame.
fn header(codec: Codec, data: &[u8]) -> Vec<u8> {
    let keep = |n: &[u8]| match codec {
        Codec::H264 => matches!(n.first().map(|b| b & 31), Some(7 | 8)),
        _ => matches!(n.first().map(|b| b >> 1 & 63), Some(32..=34)),
    };
    if codec == Codec::Av1 {
        return first_obu(data).unwrap_or_default();
    }
    split_annex_b_nals(data).into_iter().filter(|n| keep(n)).flat_map(|n| [&[0, 0, 0, 1], n].concat()).collect()
}

/// The sequence header of an AV1 stream that starts with one.
fn first_obu(d: &[u8]) -> Option<Vec<u8>> {
    let head = *d.first()?;
    if head >> 3 & 15 != 1 || head & 2 == 0 {
        return None;
    }
    let mut at = 1 + (head >> 2 & 1) as usize;
    let (mut len, mut shift) = (0usize, 0);
    loop {
        let b = *d.get(at)?;
        at += 1;
        len |= ((b & 127) as usize) << shift;
        shift += 7;
        if b & 128 == 0 || shift > 28 {
            break;
        }
    }
    d.get(..at + len).map(<[u8]>::to_vec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_sets_are_found() {
        let s = [0, 0, 0, 1, 9, 16, 0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 1, 0x65, 4];
        assert_eq!(header(Codec::H264, &s), [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3]);
        assert_eq!(header(Codec::Av1, &[0x0A, 2, 7, 8, 0x32, 1, 5]), [0x0A, 2, 7, 8]);
    }
}
