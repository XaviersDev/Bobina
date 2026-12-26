use super::mix::{samples, RATE};
use super::{Block, Controls};
use crate::clock::Clock;
use crossbeam_channel::Sender;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info};
use windows::core::{implement, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    ActivateAudioInterfaceAsync, IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    eCapture, eConsole, eMultimedia, eRender, IAudioCaptureClient, IAudioClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE,
    WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 0x0003;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SampleFormat {
    Float32,
    Int8,
    Int16,
    Int24,
    Int32,
}

/// Set once Windows turned out to be too old to leave our own sounds out.
static WHOLE_DEVICE: AtomicBool = AtomicBool::new(false);

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _: Option<&IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// Everything the computer plays except the sounds of this program. Follows the default device by
/// itself. Needs Windows 10 2004.
unsafe fn everything_but_us() -> windows::core::Result<(IAudioClient, HANDLE)> {
    /// A PROPVARIANT that holds a blob.
    #[repr(C)]
    struct Blob {
        vt: u16,
        reserved: [u16; 3],
        size: u32,
        data: *const AUDIOCLIENT_ACTIVATION_PARAMS,
    }
    const VT_BLOB: u16 = 65;
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: std::process::id(),
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = Blob {
        vt: VT_BLOB,
        reserved: [0; 3],
        size: size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
        data: &params,
    };
    let (tx, rx) = crossbeam_channel::bounded(1);
    let done: IActivateAudioInterfaceCompletionHandler = Activated(tx).into();
    let op = ActivateAudioInterfaceAsync(
        VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
        &IAudioClient::IID,
        Some(&blob as *const Blob as *const _),
        &done,
    )?;
    let _ = rx.recv_timeout(Duration::from_secs(2));
    let (mut hr, mut unknown) = (windows::core::HRESULT(0), None);
    op.GetActivateResult(&mut hr, &mut unknown)?;
    hr.ok()?;
    let client: IAudioClient = unknown.ok_or(windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?.cast()?;
    let f = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
        nChannels: 2,
        nSamplesPerSec: RATE as u32,
        nAvgBytesPerSec: RATE as u32 * 8,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    };
    let flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM;
    client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &f, None)?;
    let event = CreateEventW(None, false, false, PCWSTR::null())?;
    if let Err(e) = client.SetEventHandle(event) {
        let _ = CloseHandle(event);
        return Err(e);
    }
    Ok((client, event))
}

/// PKEY_Device_FriendlyName
const PKEY_DEVICE_FRIENDLY_NAME: windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY =
    windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY {
        fmtid: windows::core::GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0),
        pid: 14,
    };

/// Ids and names of the active microphones.
pub fn microphones() -> Vec<(String, String)> {
    let mut v = Vec::new();
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let mut list = || -> windows::core::Result<()> {
            let e: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let all = e.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
            for i in 0..all.GetCount()? {
                let d = all.Item(i)?;
                if let (Some(id), Some(name)) = (get_device_id(&d), get_device_name(&d)) {
                    v.push((id, name));
                }
            }
            Ok(())
        };
        if let Err(e) = list() {
            debug!("microphones: {e}");
        }
        if com {
            CoUninitialize();
        }
    }
    v
}

unsafe fn get_device_id(dev: &IMMDevice) -> Option<String> {
    let raw = dev.GetId().ok()?;
    let s = raw.to_string().ok();
    CoTaskMemFree(Some(raw.0 as *const _));
    s
}

unsafe fn get_device_name(dev: &IMMDevice) -> Option<String> {
    let store = dev.OpenPropertyStore(STGM_READ).ok()?;
    let prop = store.GetValue(&PKEY_DEVICE_FRIENDLY_NAME).ok()?;
    let pwstr = PropVariantToStringAlloc(&prop).ok()?;
    let name = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const _));
    name
}

/// Reads one device until `stop`, reopening it when it goes away or the default device changes.
pub fn run(is_loopback: bool, device_id: String, controls: Arc<Controls>, clock: Clock, stop: Arc<AtomicBool>, out: Sender<Block>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = read(is_loopback, &device_id, &controls, clock, &stop, &out) {
            debug!("sound device, loopback {is_loopback}: {e}");
            std::thread::sleep(Duration::from_millis(350));
        }
    }
    unsafe { CoUninitialize() };
}

/// A stream that is ready to start.
struct Opened {
    client: IAudioClient,
    event: Option<HANDLE>,
    /// The default device at the time, to notice when another one takes its place.
    watch: Option<(IMMDeviceEnumerator, String)>,
    channels: usize,
    rate: u32,
    align: usize,
    format: SampleFormat,
    bits: u16,
}

fn open_device(is_loopback: bool, device_id: &str) -> std::result::Result<Opened, String> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator: {e}"))?;

        let flow = if is_loopback { eRender } else { eCapture };
        let use_default = device_id.trim().is_empty();
        let device: IMMDevice = if use_default {
            enumerator
                .GetDefaultAudioEndpoint(flow, eMultimedia)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
                .map_err(|e| format!("GetDefaultAudioEndpoint: {e}"))?
        } else {
            let h = HSTRING::from(device_id);
            enumerator
                .GetDevice(&h)
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eMultimedia))
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(flow, eConsole))
                .map_err(|e| format!("GetDevice: {e}"))?
        };

        let active_id = get_device_id(&device).unwrap_or_default();
        let active_name = get_device_name(&device).unwrap_or_else(|| "Audio Device".into());

        let client: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Activate IAudioClient: {e}"))?;

        let mix_fmt_ptr = client
            .GetMixFormat()
            .map_err(|e| format!("GetMixFormat: {e}"))?;
        let mix_fmt = *mix_fmt_ptr;
        let format_tag = mix_fmt.wFormatTag;
        let sample_format = sample_format(&mix_fmt, mix_fmt_ptr);
        let bits_per_sample = mix_fmt.wBitsPerSample;
        let src_channels = mix_fmt.nChannels.max(1) as usize;
        let src_rate = mix_fmt.nSamplesPerSec.max(1);
        let block_align = mix_fmt.nBlockAlign.max(1) as usize;
        info!(endpoint = %active_name, is_loopback, wFormatTag = format_tag, nChannels = src_channels, nSamplesPerSec = src_rate, wBitsPerSample = bits_per_sample, ?sample_format, "Opened WASAPI endpoint");

        // Loopback capture MUST NOT require AUDCLNT_STREAMFLAGS_EVENTCALLBACK on many Windows
        // headphone/USB drivers (Initialize fails or never signals events). Use a lightweight
        // 10 ms drain loop for loopback; prefer event callback for microphone with fallback.
        let buffer_duration_100ns = 1_000_000i64; // 100 ms shared-mode buffer
        let mut use_event = !is_loopback;
        let init_flags = if is_loopback {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        } else {
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
        };

        if let Err(e) = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            init_flags,
            buffer_duration_100ns,
            0,
            mix_fmt_ptr,
            None,
        ) {
            if !is_loopback {
                // Retry microphone without event callback if the driver rejected it.
                use_event = false;
                client
                    .Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        0,
                        buffer_duration_100ns,
                        0,
                        mix_fmt_ptr,
                        None,
                    )
                    .map_err(|e2| {
                        CoTaskMemFree(Some(mix_fmt_ptr as *const _));
                        format!("IAudioClient::Initialize fallback failed: {e2}")
                    })?;
            } else {
                CoTaskMemFree(Some(mix_fmt_ptr as *const _));
                return Err(format!("IAudioClient::Initialize loopback failed: {e}"));
            }
        }
        CoTaskMemFree(Some(mix_fmt_ptr as *const _));

        let event = if use_event {
            let ev = CreateEventW(None, false, false, PCWSTR::null())
                .map_err(|e| format!("CreateEventW: {e}"))?;
            if let Err(e) = client.SetEventHandle(ev) {
                let _ = CloseHandle(ev);
                return Err(format!("SetEventHandle: {e}"));
            }
            Some(ev)
        } else {
            None
        };

        Ok(Opened {
            client,
            event,
            watch: use_default.then_some((enumerator, active_id)),
            channels: src_channels,
            rate: src_rate,
            align: block_align,
            format: sample_format,
            bits: bits_per_sample,
        })
    }
}

fn read(
    is_loopback: bool,
    device_id: &str,
    controls: &Controls,
    clock: Clock,
    stop: &AtomicBool,
    out: &Sender<Block>,
) -> std::result::Result<(), String> {
    let mut pcm: Vec<[i16; 2]> = Vec::new();
    unsafe {
        let own = if is_loopback && !WHOLE_DEVICE.load(Ordering::Relaxed) {
            everything_but_us()
                .map_err(|e| {
                    tracing::warn!("our own sounds stay in the recording: {e}");
                    WHOLE_DEVICE.store(true, Ordering::Relaxed);
                })
                .ok()
        } else {
            None
        };
        let Opened { client, event, watch, channels: src_channels, rate: src_rate, align: block_align, format: sample_format, bits: bits_per_sample } =
            match own {
                Some((client, event)) => {
                    info!("sound of every program but this one");
                    Opened { client, event: Some(event), watch: None, channels: 2, rate: RATE as u32, align: 8, format: SampleFormat::Float32, bits: 32 }
                }
                None => open_device(is_loopback, device_id)?,
            };

        let capture: IAudioCaptureClient = match client.GetService() {
            Ok(c) => c,
            Err(e) => {
                if let Some(ev) = event {
                    let _ = CloseHandle(ev);
                }
                return Err(format!("GetService IAudioCaptureClient: {e}"));
            }
        };

        if let Err(e) = client.Start() {
            if let Some(ev) = event {
                let _ = CloseHandle(ev);
            }
            return Err(format!("IAudioClient::Start: {e}"));
        }

        let mut last_default_check = Instant::now();
        let loop_res = (|| -> std::result::Result<(), String> {
            while !stop.load(Ordering::Relaxed) {
                if let Some(ev) = event {
                    let wait = WaitForSingleObject(ev, 25);
                    if wait != WAIT_OBJECT_0 {
                        continue;
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(10));
                }

                // Headphones plugged in or out.
                if let Some((list, id)) = watch.as_ref().filter(|_| last_default_check.elapsed() >= Duration::from_secs(2)) {
                    last_default_check = Instant::now();
                    let flow = if is_loopback { eRender } else { eCapture };
                    let now = list.GetDefaultAudioEndpoint(flow, eMultimedia).or_else(|_| list.GetDefaultAudioEndpoint(flow, eConsole));
                    if now.ok().and_then(|d| get_device_id(&d)).is_some_and(|n| !n.is_empty() && n != *id) {
                        return Err("Default audio endpoint changed".into());
                    }
                }

                loop {
                    let next_frames = capture
                        .GetNextPacketSize()
                        .map_err(|e| format!("GetNextPacketSize: {e}"))?;
                    if next_frames == 0 {
                        break;
                    }

                    let mut data_ptr = std::ptr::null_mut();
                    let mut frames_available = 0u32;
                    let mut buf_flags = 0u32;
                    let mut stamp = 0u64;
                    capture
                        .GetBuffer(
                            &mut data_ptr,
                            &mut frames_available,
                            &mut buf_flags,
                            None,
                            Some(&mut stamp),
                        )
                        .map_err(|e| format!("GetBuffer: {e}"))?;

                    let pct = if is_loopback { &controls.sound } else { &controls.mic };
                    let gain = pct.load(Ordering::Relaxed) as f32 / 100.0;
                    let silent = (buf_flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0;
                    let length = u64::from(frames_available) * 10_000_000 / u64::from(src_rate);
                    let bad = (buf_flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32) != 0;
                    let at = clock
                        .from_device(stamp)
                        .filter(|_| !bad && stamp != 0)
                        .unwrap_or_else(|| clock.now().saturating_sub(length));
                    pcm.clear();
                    if frames_available > 0 {
                        let byte_len = frames_available as usize * block_align;
                        let src_bytes = if !silent && !data_ptr.is_null() {
                            std::slice::from_raw_parts(data_ptr, byte_len)
                        } else {
                            &[]
                        };

                        convert_to_48k_stereo_i16(
                            src_bytes,
                            frames_available as usize,
                            src_channels,
                            src_rate,
                            sample_format,
                            bits_per_sample,
                            gain,
                            &mut pcm,
                        );
                    }

                    let _ = capture.ReleaseBuffer(frames_available);

                    if !pcm.is_empty() {
                        let _ = out.try_send(Block { at: samples(at), pcm: std::mem::take(&mut pcm) });
                    }
                }
            }
            Ok(())
        })();

        let _ = client.Stop();
        if let Some(ev) = event {
            let _ = CloseHandle(ev);
        }
        loop_res
    }
}

unsafe fn sample_format(fmt: &WAVEFORMATEX, ptr: *const WAVEFORMATEX) -> SampleFormat {
    let tag = if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE && fmt.cbSize >= 22 {
        let ext_subformat_ptr = (ptr as *const u8).add(std::mem::size_of::<WAVEFORMATEX>() + 6);
        let raw = std::slice::from_raw_parts(ext_subformat_ptr, 16);
        let float = windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00AA00389B71);
        let pcm = windows::core::GUID::from_u128(0x00000001_0000_0010_8000_00AA00389B71);
        if raw == std::slice::from_raw_parts(&float as *const _ as *const u8, 16) {
            WAVE_FORMAT_IEEE_FLOAT
        } else if raw == std::slice::from_raw_parts(&pcm as *const _ as *const u8, 16) {
            WAVE_FORMAT_PCM as u16
        } else {
            fmt.wFormatTag
        }
    } else {
        fmt.wFormatTag
    };
    if tag == WAVE_FORMAT_IEEE_FLOAT {
        SampleFormat::Float32
    } else {
        match fmt.wBitsPerSample {
            8 => SampleFormat::Int8,
            16 => SampleFormat::Int16,
            24 => SampleFormat::Int24,
            _ => SampleFormat::Int32,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn convert_to_48k_stereo_i16(
    src: &[u8],
    frames: usize,
    src_ch: usize,
    src_rate: u32,
    sample_format: SampleFormat,
    bits_per_sample: u16,
    gain: f32,
    out: &mut Vec<[i16; 2]>,
) {
    if frames == 0 {
        return;
    }
    let out_frames = if src_rate == RATE as u32 {
        frames
    } else {
        ((frames as u64 * RATE) / u64::from(src_rate.max(1))) as usize
    };
    if src.is_empty() || gain <= 0.0001 {
        out.resize(out_frames, [0; 2]);
        return;
    }
    out.reserve(out_frames);

    let step = f64::from(src_rate) / RATE as f64;
    for i in 0..out_frames {
        let pos = i as f64 * step;
        let idx = (pos.floor() as usize).min(frames - 1);
        let idx2 = (idx + 1).min(frames - 1);
        let frac = (pos - pos.floor()) as f32;
        let (l0, r0) = read_stereo_sample(src, idx, src_ch, sample_format, bits_per_sample);
        let (l1, r1) = read_stereo_sample(src, idx2, src_ch, sample_format, bits_per_sample);
        let (l, r) = (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac);
        let sl = (l * gain).clamp(-1.0, 1.0);
        let sr = (r * gain).clamp(-1.0, 1.0);
        out.push([(sl * 32767.0) as i16, (sr * 32767.0) as i16]);
    }
}

#[inline]
fn read_stereo_sample(
    src: &[u8],
    frame_idx: usize,
    ch: usize,
    sample_format: SampleFormat,
    bits: u16,
) -> (f32, f32) {
    let bps = if sample_format == SampleFormat::Float32 {
        4
    } else {
        usize::from(bits.div_ceil(8)).clamp(1, 4)
    };
    let base = frame_idx * ch * bps;
    let mut c = [0.0f32; 8];
    for (i, v) in c.iter_mut().enumerate().take(ch.min(8)) {
        let at = base + i * bps;
        if at + bps > src.len() {
            break;
        }
        *v = if sample_format == SampleFormat::Float32 {
            f32::from_le_bytes(src[at..at + 4].try_into().unwrap())
        } else {
            read_pcm_sample(&src[at..at + bps], bits)
        };
    }
    if ch == 1 {
        return (c[0], c[0]);
    }
    if ch <= 2 {
        return (c[0], c[1]);
    }
    const K: f32 = 0.70710677;
    let l = c[0] + c[2] * K + c[4] * K + c[6] * K;
    let r = c[1] + c[2] * K + c[5] * K + c[7] * K;
    (l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0))
}

#[inline]
fn read_pcm_sample(bytes: &[u8], bits: u16) -> f32 {
    match bits {
        8 => (bytes[0] as f32 - 128.0) / 128.0,
        16 if bytes.len() >= 2 => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32768.0,
        24 if bytes.len() >= 3 => {
            let sign = if bytes[2] & 0x80 != 0 { 0xff } else { 0 };
            let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], sign]);
            value as f32 / 8_388_608.0
        }
        32 if bytes.len() >= 4 => {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_format_detects_pcm_float_and_extensible() {
        unsafe {
            let base = [0u8; 18];
            let mut fmt = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
                nChannels: 2,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 384_000,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            assert_eq!(
                sample_format(&fmt, base.as_ptr().cast()),
                SampleFormat::Float32
            );
            fmt.wFormatTag = WAVE_FORMAT_PCM as u16;
            fmt.wBitsPerSample = 16;
            assert_eq!(
                sample_format(&fmt, base.as_ptr().cast()),
                SampleFormat::Int16
            );
            fmt.wBitsPerSample = 24;
            assert_eq!(
                sample_format(&fmt, base.as_ptr().cast()),
                SampleFormat::Int24
            );
            fmt.wBitsPerSample = 32;
            assert_eq!(
                sample_format(&fmt, base.as_ptr().cast()),
                SampleFormat::Int32
            );
            let mut ext = [0u8; 40];
            let f = windows::core::GUID::from_u128(0x00000003_0000_0010_8000_00AA00389B71);
            let p = windows::core::GUID::from_u128(0x00000001_0000_0010_8000_00AA00389B71);
            for (guid, expected) in [(f, SampleFormat::Float32), (p, SampleFormat::Int16)] {
                fmt.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
                fmt.wBitsPerSample = 16;
                fmt.cbSize = 22;
                std::ptr::copy_nonoverlapping(
                    (&fmt as *const WAVEFORMATEX).cast::<u8>(),
                    ext.as_mut_ptr(),
                    18,
                );
                std::ptr::copy_nonoverlapping(
                    (&guid as *const windows::core::GUID).cast::<u8>(),
                    ext.as_mut_ptr().add(24),
                    16,
                );
                assert_eq!(sample_format(&fmt, ext.as_ptr().cast()), expected);
            }
        }
    }
    #[test]
    fn pcm_sample_variants_decode() {
        assert!((read_pcm_sample(&[0, 0, 0], 24)).abs() < 0.001);
        assert_eq!(read_pcm_sample(&[0, 0], 16), 0.0);
        assert_eq!(read_pcm_sample(&[0, 0, 0, 0], 32), 0.0);
    }
    #[test]
    fn multichannel_downmix_includes_center_and_surround() {
        let v: Vec<u8> = [0.0f32, 0.0, 0.5, 0.0, 0.5, 0.5, 0.0, 0.0]
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        let (l, r) = read_stereo_sample(&v, 0, 6, SampleFormat::Float32, 32);
        assert!(l > 0.7 && r > 0.3);
        let (l7, r7) = read_stereo_sample(&v, 0, 8, SampleFormat::Float32, 32);
        assert!(l7 >= l && r7 >= r);
    }
    #[test]
    fn linear_resampling_runs_at_both_rates() {
        for rate in [44_100, 96_000] {
            let n = rate as usize / 100;
            let mut input = Vec::new();
            for i in 0..n {
                let x = (i as f32 / n as f32) * 0.8;
                input.extend(x.to_le_bytes());
                input.extend(x.to_le_bytes());
            }
            let mut out = Vec::new();
            convert_to_48k_stereo_i16(
                &input,
                n,
                2,
                rate,
                SampleFormat::Float32,
                32,
                1.0,
                &mut out,
            );
            assert_eq!(out.len(), 480);
            assert!(out[470][0] > 22_000);
        }
    }
}
