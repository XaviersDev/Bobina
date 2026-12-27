use crate::capture::Image;
use crate::encoder::convert::Converter;
use crate::encoder::detect::load_nvenc_api;
use crate::encoder::shade::Shade;
use crate::encoder::nvenc_sys::*;
use crate::encoder::{EncodedPacket, EncoderConfig};
use crate::error::{Error, Result};
use crate::settings::Codec;
use libloading::Library;
use std::collections::VecDeque;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_BIND_RENDER_TARGET,
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_SAMPLE_DESC};

/// Hardware-accelerated NVIDIA NVENC encoder backed by `nvEncodeAPI64.dll`.
pub struct NvencEncoder {
    _lib: Library,
    fn_list: Box<NV_ENCODE_API_FUNCTION_LIST>,
    profile: NvencApiProfile,
    encoder: NvEncPtr,
    bitstream_buf: NvEncOutputPtr,
    /// One is enough: an encode is waited for before the next image comes.
    input: ID3D11Texture2D,
    registered: NvEncRegisteredPtr,
    converter: Converter,
    shade: Option<Shade>,
    pub config: EncoderConfig,
    frame_idx: u32,
    sequence_params: Vec<u8>,
    /// Only for frames that are not live: more pictures, so that the card never waits for the next one.
    spare: Vec<Slot>,
    busy: VecDeque<(Slot, NvEncInputPtr)>,
}

/// A picture for the encoder and the place for what comes out.
struct Slot {
    input: ID3D11Texture2D,
    registered: NvEncRegisteredPtr,
    bits: NvEncOutputPtr,
}

impl NvencEncoder {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, config: EncoderConfig) -> Result<Self> {
        if let Some(k) = &config.kept {
            let deep = k.deep;
            return Self::open(device, context, config, deep);
        }
        if config.codec != Codec::H264 {
            match Self::open(device, context, config.clone(), true) {
                Err(e) => tracing::warn!("10 bits: {e}"),
                done => return done,
            }
        }
        Self::open(device, context, config, false)
    }

    /// `deep` asks for 10 bits a colour. It is not a must.
    fn open(device: &ID3D11Device, context: &ID3D11DeviceContext, config: EncoderConfig, deep: bool) -> Result<Self> {
        let (_lib, fn_list, profile) = load_nvenc_api()?;
        let codec_guid = codec_to_guid(config.codec);
        let long = config.kept.as_ref().is_some_and(|k| k.long);
        let preset_guid = if long { NV_ENC_PRESET_P1_GUID } else { NV_ENC_PRESET_P4_GUID };

        let out_w = config.width & !1;
        let out_h = config.height & !1;
        let converter = Converter::new(device, context, (config.input_width, config.input_height), (out_w, out_h), config.turn);

        unsafe {
            let open_ex = fn_list.nvEncOpenEncodeSessionEx.ok_or_else(|| {
                Error::Driver("nvEncOpenEncodeSessionEx missing".into())
            })?;
            let mut open_params = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS {
                version: profile.open_session_ver,
                deviceType: NV_ENC_DEVICE_TYPE_DIRECTX,
                device: device.as_raw(),
                apiVersion: profile.api_version,
                ..Default::default()
            };
            let mut encoder: NvEncPtr = std::ptr::null_mut();
            let status = open_ex(&mut open_params, &mut encoder);
            if status != NV_ENC_SUCCESS || encoder.is_null() {
                return Err(Error::Nvenc {
                    code: status,
                    message: format!("nvEncOpenEncodeSessionEx failed ({})", status_name(status)),
                });
            }

            // Use LOW_LATENCY tuning at >= 120 FPS to minimize encode turnaround without
            // overriding the user's selected preset or bitrate.
            let mut tuning = if config.fps >= 120 {
                NV_ENC_TUNING_INFO_LOW_LATENCY
            } else {
                NV_ENC_TUNING_INFO_HIGH_QUALITY
            };

            let mut preset_cfg = NV_ENC_PRESET_CONFIG::default();
            preset_cfg.version = profile.preset_config_ver;
            preset_cfg.presetCfg.version = profile.config_ver;

            let mut status = if let Some(get_preset_ex) = fn_list.nvEncGetEncodePresetConfigEx {
                get_preset_ex(encoder, codec_guid, preset_guid, tuning, &mut preset_cfg)
            } else if let Some(get_preset) = fn_list.nvEncGetEncodePresetConfig {
                tuning = NV_ENC_TUNING_INFO_HIGH_QUALITY;
                get_preset(encoder, codec_guid, preset_guid, &mut preset_cfg)
            } else {
                NV_ENC_ERR_UNSUPPORTED_PARAM
            };

            if status != NV_ENC_SUCCESS && tuning == NV_ENC_TUNING_INFO_LOW_LATENCY {
                tuning = NV_ENC_TUNING_INFO_HIGH_QUALITY;
                if let Some(get_preset_ex) = fn_list.nvEncGetEncodePresetConfigEx {
                    status =
                        get_preset_ex(encoder, codec_guid, preset_guid, tuning, &mut preset_cfg);
                }
            }

            if status != NV_ENC_SUCCESS {
                let _ = fn_list.nvEncDestroyEncoder.map(|f| f(encoder));
                return Err(Error::CodecUnsupported(config.codec.label()));
            }

            if deep && config.kept.is_some() && !ten_bits(&fn_list, &profile, encoder, config.codec) {
                let _ = fn_list.nvEncDestroyEncoder.map(|f| f(encoder));
                return Err(Error::CodecUnsupported(config.codec.label()));
            }
            let deep = deep && ten_bits(&fn_list, &profile, encoder, config.codec);
            let gop_frames = config.fps.max(15);
            let mut encode_cfg = preset_cfg.presetCfg;
            encode_cfg.version = profile.config_ver;
            encode_cfg.gopLength = gop_frames;
            encode_cfg.frameIntervalP = 1; // no B-frames: decode order is display order
            // Constant quality with a ceiling: a calm picture takes little, a wild one stops at the
            // chosen bitrate. An average target with a higher peak ends up at the peak in most games.
            encode_cfg.rcParams = NV_ENC_RC_PARAMS::default();
            encode_cfg.rcParams.version = profile.rc_params_ver;
            encode_cfg.rcParams.rateControlMode = NV_ENC_PARAMS_RC_VBR;
            let bps = config.mbps.saturating_mul(1_000_000);
            encode_cfg.rcParams.maxBitRate = bps;
            encode_cfg.rcParams.vbvBufferSize = bps;
            encode_cfg.rcParams.targetQuality = quality(config.codec, deep) - if config.kept.is_some() && !long { 6 } else { 0 };
            if config.codec != Codec::Av1 {
                // Colours are saved on first, and in the dark that shows as patches.
                (encode_cfg.rcParams.cbQPIndexOffset, encode_cfg.rcParams.crQPIndexOffset) = (-6, -6);
            }
            // Two passes and adaptive quantization stay off: either takes 35 MB of video memory. `Shade` does the
            // part of the latter that can be seen.
            let shade = Shade::new(device, context, config.codec, (config.input_width, config.input_height), (out_w, out_h), config.turn)
                .map_err(|e| tracing::warn!("shade: {e}"))
                .ok()
                .filter(|_| config.kept.is_none());
            if shade.is_some() {
                encode_cfg.rcParams.qpMapMode = NV_ENC_QP_MAP_DELTA;
            }

            // Without this only the first frame is one that a player can start from: the presets ask for whole
            // pictures now and then, but not for ones that nothing before them is needed for.
            let at = if config.codec == Codec::H264 { 8 } else { 20 };
            encode_cfg.encodeCodecConfig.bytes[at..at + 4].copy_from_slice(&gop_frames.to_le_bytes());
            // One reference image. More are hardly ever used, and each takes video memory: 10 MB at 60 fps, 50 at 240.
            let at = if config.codec == Codec::H264 { 60 } else { 32 };
            encode_cfg.encodeCodecConfig.bytes[at..at + 4].copy_from_slice(&1u32.to_le_bytes());

            if deep {
                // Four times the shades. H.264 has them too, but hardly anything plays that.
                if config.codec == Codec::Hevc {
                    encode_cfg.profileGUID = NV_ENC_HEVC_PROFILE_MAIN10_GUID;
                }
                let at = if config.codec == Codec::Hevc { 200 } else { 112 };
                for at in [at, at + 4] {
                    encode_cfg.encodeCodecConfig.bytes[at..at + 4].copy_from_slice(&10u32.to_le_bytes());
                }
            }

            // Left to itself the driver stays in the main tier and then refuses the bitrate.
            if config.codec == Codec::Av1 {
                if let Some(level) = av1_high_tier(out_w, out_h, config.fps, bps / 2 * 3) {
                    encode_cfg.encodeCodecConfig.bytes[..4].copy_from_slice(&level.to_le_bytes());
                    encode_cfg.encodeCodecConfig.bytes[4..8].copy_from_slice(&1u32.to_le_bytes());
                }
            }

            if let Some((level, tier)) = config.kept.as_ref().and_then(|k| k.level) {
                let at = if config.codec == Codec::H264 { 4 } else { 0 };
                encode_cfg.encodeCodecConfig.bytes[at..at + 4].copy_from_slice(&level.to_le_bytes());
                if config.codec == Codec::Hevc {
                    encode_cfg.encodeCodecConfig.bytes[4..8].copy_from_slice(&tier.to_le_bytes());
                }
            }

            // Initialize encoder
            let mut init_params = NV_ENC_INITIALIZE_PARAMS {
                version: profile.init_params_ver,
                encodeGUID: codec_guid,
                presetGUID: preset_guid,
                encodeWidth: out_w,
                encodeHeight: out_h,
                darWidth: out_w,
                darHeight: out_h,
                frameRateNum: config.fps.max(1),
                frameRateDen: 1,
                enableEncodeAsync: 0,
                enablePTD: 1,
                encodeConfig: &mut encode_cfg,
                maxEncodeWidth: out_w,
                maxEncodeHeight: out_h,
                tuningInfo: tuning,
                bufferFormat: 0, // Must be 0 for DX11 (DX12 only)
                ..Default::default()
            };

            let init_fn = fn_list.nvEncInitializeEncoder.ok_or_else(|| {
                Error::Driver("nvEncInitializeEncoder missing".into())
            })?;
            let status = init_fn(encoder, &mut init_params);
            if status != NV_ENC_SUCCESS {
                let detail = fn_list
                    .nvEncGetLastErrorString
                    .map(|f| {
                        let p = f(encoder);
                        if p.is_null() {
                            String::new()
                        } else {
                            std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
                        }
                    })
                    .unwrap_or_default();
                let _ = fn_list.nvEncDestroyEncoder.map(|f| f(encoder));
                return Err(Error::Nvenc {
                    code: status,
                    message: format!(
                        "nvEncInitializeEncoder failed ({}) {detail}",
                        status_name(status)
                    ),
                });
            }

            // Create output bitstream buffer
            let create_bs = fn_list.nvEncCreateBitstreamBuffer.ok_or_else(|| {
                Error::Driver("nvEncCreateBitstreamBuffer missing".into())
            })?;
            let mut bs = NV_ENC_CREATE_BITSTREAM_BUFFER {
                version: profile.create_bs_ver,
                ..Default::default()
            };
            let status = create_bs(encoder, &mut bs);
            if status != NV_ENC_SUCCESS || bs.bitstreamBuffer.is_null() {
                let _ = fn_list.nvEncDestroyEncoder.map(|f| f(encoder));
                return Err(Error::Nvenc {
                    code: status,
                    message: format!(
                        "nvEncCreateBitstreamBuffer failed ({})",
                        status_name(status)
                    ),
                });
            }

            // The texture the encoder reads.
            let reg_fn = fn_list.nvEncRegisterResource.ok_or_else(|| {
                Error::Driver("nvEncRegisterResource missing".into())
            })?;
            let (input, registered) = {
                let tex_desc = D3D11_TEXTURE2D_DESC {
                    Width: out_w,
                    Height: out_h,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: if deep { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 },
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let mut tex = None;
                device.CreateTexture2D(&tex_desc, None, Some(&mut tex))?;
                let tex = tex.ok_or_else(|| {
                    Error::Driver("no texture for the encoder".into())
                })?;

                let mut reg = NV_ENC_REGISTER_RESOURCE {
                    version: profile.register_resource_ver,
                    resourceType: NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
                    width: out_w,
                    height: out_h,
                    pitch: 0,
                    subResourceIndex: 0,
                    resourceToRegister: tex.as_raw(),
                    bufferFormat: if deep { NV_ENC_BUFFER_FORMAT_YUV420_10BIT } else { NV_ENC_BUFFER_FORMAT_NV12 },
                    bufferUsage: NV_ENC_BUFFER_USAGE_INPUT_IMAGE,
                    ..Default::default()
                };
                let status = reg_fn(encoder, &mut reg);
                if status != NV_ENC_SUCCESS {
                    let _ = fn_list
                        .nvEncDestroyBitstreamBuffer
                        .map(|f| f(encoder, bs.bitstreamBuffer));
                    let _ = fn_list.nvEncDestroyEncoder.map(|f| f(encoder));
                    return Err(Error::Nvenc {
                        code: status,
                        message: format!("nvEncRegisterResource failed ({})", status_name(status)),
                    });
                }
                (tex, reg.registeredResource)
            };

            // Query sequence header (SPS/PPS/VPS or AV1 sequence header).
            let mut sequence_params = Vec::new();
            if let Some(get_seq) = fn_list.nvEncGetSequenceParams {
                let mut buf = vec![0u8; 1024];
                let mut out_size = 0u32;
                let mut payload = NV_ENC_SEQUENCE_PARAM_PAYLOAD {
                    version: profile.seq_param_payload_ver,
                    inBufferSize: buf.len() as u32,
                    spsppsBuffer: buf.as_mut_ptr() as *mut _,
                    outSPSPPSPayloadSize: &mut out_size,
                    ..Default::default()
                };
                if get_seq(encoder, &mut payload) == NV_ENC_SUCCESS && out_size > 0 {
                    buf.truncate(out_size as usize);
                    sequence_params = buf;
                }
            }

            let mut this = Self {
                _lib,
                fn_list,
                profile,
                encoder,
                bitstream_buf: bs.bitstreamBuffer,
                input,
                registered,
                converter,
                shade,
                config: EncoderConfig {
                    width: out_w,
                    height: out_h,
                    ..config
                },
                frame_idx: 0,
                sequence_params,
                spare: Vec::new(),
                busy: VecDeque::new(),
            };
            if this.config.kept.is_some() {
                for _ in 0..7 {
                    let s = this.slot(device)?;
                    this.spare.push(s);
                }
            }
            Ok(this)
        }
    }

    /// One more picture like the first.
    unsafe fn slot(&self, device: &ID3D11Device) -> Result<Slot> {
        let bad = |what: &str, code| Error::Nvenc { code, message: format!("{what} failed ({})", status_name(code)) };
        let none = || Error::Driver("no texture for the encoder".into());
        let mut d = D3D11_TEXTURE2D_DESC::default();
        self.input.GetDesc(&mut d);
        let mut t = None;
        device.CreateTexture2D(&d, None, Some(&mut t))?;
        let input = t.ok_or_else(none)?;
        let mut bs = NV_ENC_CREATE_BITSTREAM_BUFFER { version: self.profile.create_bs_ver, ..Default::default() };
        let r = self.fn_list.nvEncCreateBitstreamBuffer.ok_or_else(none)?(self.encoder, &mut bs);
        if r != NV_ENC_SUCCESS {
            return Err(bad("nvEncCreateBitstreamBuffer", r));
        }
        let mut reg = NV_ENC_REGISTER_RESOURCE {
            version: self.profile.register_resource_ver,
            resourceType: NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX,
            width: d.Width,
            height: d.Height,
            pitch: 0,
            subResourceIndex: 0,
            resourceToRegister: input.as_raw(),
            bufferFormat: if d.Format == DXGI_FORMAT_P010 { NV_ENC_BUFFER_FORMAT_YUV420_10BIT } else { NV_ENC_BUFFER_FORMAT_NV12 },
            bufferUsage: NV_ENC_BUFFER_USAGE_INPUT_IMAGE,
            ..Default::default()
        };
        let r = self.fn_list.nvEncRegisterResource.ok_or_else(none)?(self.encoder, &mut reg);
        if r != NV_ENC_SUCCESS {
            if let Some(f) = self.fn_list.nvEncDestroyBitstreamBuffer {
                let _ = f(self.encoder, bs.bitstreamBuffer);
            }
            return Err(bad("nvEncRegisterResource", r));
        }
        Ok(Slot { input, registered: reg.registeredResource, bits: bs.bitstreamBuffer })
    }

    /// Waits for the frame that was handed in first and takes it.
    unsafe fn first(&mut self) -> Result<Option<EncodedPacket>> {
        let Some((s, mapped)) = self.busy.pop_front() else { return Ok(None) };
        let none = || Error::Driver("nvenc".into());
        let mut lock = NV_ENC_LOCK_BITSTREAM { version: self.profile.lock_bitstream_ver, outputBitstream: s.bits, ..Default::default() };
        let r = self.fn_list.nvEncLockBitstream.ok_or_else(none)?(self.encoder, &mut lock);
        let mut out = None;
        if r == NV_ENC_SUCCESS {
            let data = std::slice::from_raw_parts(lock.bitstreamBufferPtr as *const u8, lock.bitstreamSizeInBytes as usize).to_vec();
            out = Some(EncodedPacket { data, pts_100ns: lock.outputTimeStamp, is_keyframe: lock.pictureType == NV_ENC_PIC_TYPE_IDR });
            let _ = self.fn_list.nvEncUnlockBitstream.ok_or_else(none)?(self.encoder, s.bits);
        }
        let _ = self.fn_list.nvEncUnmapInputResource.ok_or_else(none)?(self.encoder, mapped);
        self.spare.push(s);
        if r != NV_ENC_SUCCESS {
            return Err(Error::Nvenc { code: r, message: format!("nvEncLockBitstream failed ({})", status_name(r)) });
        }
        Ok(out)
    }

    /// Everything that is still with the card.
    pub fn drain(&mut self, out: &mut Vec<EncodedPacket>) -> Result<()> {
        while !self.busy.is_empty() {
            out.extend(unsafe { self.first()? });
        }
        Ok(())
    }

    /// Frames of another size are fitted into the same video, with black bars where the shape differs.
    pub fn set_input(&mut self, device: &ID3D11Device, context: &ID3D11DeviceContext, w: u32, h: u32, turn: i32) -> Result<()> {
        self.converter = Converter::new(device, context, (w, h), (self.config.width, self.config.height), turn);
        if let Some(s) = &mut self.shade {
            s.set_input(w, h, turn);
        }
        self.config.input_width = w;
        self.config.input_height = h;
        Ok(())
    }

    pub fn sequence_params(&self) -> &[u8] {
        &self.sequence_params
    }

    /// The picture that is encoded next.
    pub fn input(&self) -> &ID3D11Texture2D {
        &self.input
    }

    /// Takes over an image. It is encoded by the next call of `encode`, and by all after it until another comes.
    pub fn load(&mut self, image: &Image) -> Result<()> {
        // The last encode has ended by now, so its input may be overwritten.
        self.converter.convert(image, &self.input)?;
        if let Some(Err(e)) = self.shade.as_mut().map(|s| s.look(image)) {
            tracing::warn!("shade: {e}");
            self.shade = None;
        }
        Ok(())
    }

    pub fn encode(&mut self, pts_100ns: u64, force_idr: bool) -> Result<Option<EncodedPacket>> {
        unsafe {
            let map_fn = self.fn_list.nvEncMapInputResource.ok_or_else(|| {
                Error::Driver("nvEncMapInputResource missing".into())
            })?;
            let unmap_fn = self.fn_list.nvEncUnmapInputResource.ok_or_else(|| {
                Error::Driver("nvEncUnmapInputResource missing".into())
            })?;
            let encode_fn = self.fn_list.nvEncEncodePicture.ok_or_else(|| {
                Error::Driver("nvEncEncodePicture missing".into())
            })?;
            let lock_fn = self.fn_list.nvEncLockBitstream.ok_or_else(|| {
                Error::Driver("nvEncLockBitstream missing".into())
            })?;
            let unlock_fn = self.fn_list.nvEncUnlockBitstream.ok_or_else(|| {
                Error::Driver("nvEncUnlockBitstream missing".into())
            })?;

            let mut map = NV_ENC_MAP_INPUT_RESOURCE {
                version: self.profile.map_input_ver,
                registeredResource: self.registered,
                ..Default::default()
            };
            let status = map_fn(self.encoder, &mut map);
            if status != NV_ENC_SUCCESS {
                return Err(Error::Nvenc {
                    code: status,
                    message: format!("nvEncMapInputResource failed ({})", status_name(status)),
                });
            }

            let flags = if force_idr || self.frame_idx == 0 {
                NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS
            } else {
                0
            };

            let mut pic = NV_ENC_PIC_PARAMS {
                version: self.profile.pic_params_ver,
                inputWidth: self.config.width,
                inputHeight: self.config.height,
                inputPitch: 0,
                encodePicFlags: flags,
                frameIdx: self.frame_idx,
                inputTimeStamp: pts_100ns,
                inputBuffer: map.mappedResource,
                outputBitstream: self.bitstream_buf,
                bufferFmt: map.mappedBufferFmt,
                pictureStruct: NV_ENC_PIC_STRUCT_FRAME,
                ..Default::default()
            };
            if let Some(s) = &self.shade {
                (pic.rest[PIC_QP_MAP], pic.rest[PIC_QP_MAP + 1]) = (s.deltas.as_ptr() as u64, s.deltas.len() as u64);
            }
            self.frame_idx = self.frame_idx.wrapping_add(1);

            let enc_status = encode_fn(self.encoder, &mut pic);
            if enc_status == NV_ENC_SUCCESS && self.config.kept.is_some() {
                // The card goes on by itself; the next frame gets another picture.
                let out = if self.spare.is_empty() { self.first()? } else { None };
                let next = self.spare.remove(0);
                let s = Slot {
                    input: std::mem::replace(&mut self.input, next.input),
                    registered: std::mem::replace(&mut self.registered, next.registered),
                    bits: std::mem::replace(&mut self.bitstream_buf, next.bits),
                };
                self.busy.push_back((s, map.mappedResource));
                return Ok(out);
            }
            let _ = unmap_fn(self.encoder, map.mappedResource);

            if enc_status == NV_ENC_ERR_NEED_MORE_INPUT {
                return Ok(None);
            }
            if enc_status != NV_ENC_SUCCESS {
                return Err(Error::Nvenc {
                    code: enc_status,
                    message: format!("nvEncEncodePicture failed ({})", status_name(enc_status)),
                });
            }

            let mut lock = NV_ENC_LOCK_BITSTREAM {
                version: self.profile.lock_bitstream_ver,
                outputBitstream: self.bitstream_buf,
                ..Default::default()
            };
            let lock_status = lock_fn(self.encoder, &mut lock);
            if lock_status != NV_ENC_SUCCESS {
                return Err(Error::Nvenc {
                    code: lock_status,
                    message: format!("nvEncLockBitstream failed ({})", status_name(lock_status)),
                });
            }

            let data = if !lock.bitstreamBufferPtr.is_null() && lock.bitstreamSizeInBytes > 0 {
                let slice = std::slice::from_raw_parts(
                    lock.bitstreamBufferPtr as *const u8,
                    lock.bitstreamSizeInBytes as usize,
                );
                slice.to_vec()
            } else {
                Vec::new()
            };
            let is_keyframe =
                lock.pictureType == NV_ENC_PIC_TYPE_IDR || force_idr || self.frame_idx == 1;
            let out_pts = lock.outputTimeStamp;
            let _ = unlock_fn(self.encoder, self.bitstream_buf);

            if data.is_empty() {
                return Ok(None);
            }
            if self.sequence_params.is_empty() && is_keyframe {
                self.sequence_params = data.clone();
            }

            Ok(Some(EncodedPacket {
                data,
                pts_100ns: out_pts,
                is_keyframe,
            }))
        }
    }
}

impl Drop for NvencEncoder {
    fn drop(&mut self) {
        unsafe {
            while !self.busy.is_empty() {
                let _ = self.first();
            }
            for s in self.spare.drain(..) {
                if let Some(f) = self.fn_list.nvEncUnregisterResource {
                    let _ = f(self.encoder, s.registered);
                }
                if let Some(f) = self.fn_list.nvEncDestroyBitstreamBuffer {
                    let _ = f(self.encoder, s.bits);
                }
            }
            if let Some(unreg) = self.fn_list.nvEncUnregisterResource {
                if !self.registered.is_null() {
                    let _ = unreg(self.encoder, self.registered);
                }
            }
            if !self.bitstream_buf.is_null() {
                if let Some(destroy_bs) = self.fn_list.nvEncDestroyBitstreamBuffer {
                    let _ = destroy_bs(self.encoder, self.bitstream_buf);
                }
                self.bitstream_buf = std::ptr::null_mut();
            }
            if !self.encoder.is_null() {
                if let Some(destroy) = self.fn_list.nvEncDestroyEncoder {
                    let _ = destroy(self.encoder);
                }
                self.encoder = std::ptr::null_mut();
            }
        }
    }
}

/// Whether the card and the driver can store 10 bits a colour with this codec.
fn ten_bits(f: &NV_ENCODE_API_FUNCTION_LIST, profile: &NvencApiProfile, encoder: NvEncPtr, codec: Codec) -> bool {
    // Older drivers are told in another way.
    if codec == Codec::H264 || profile.major < 13 {
        return false;
    }
    let mut ask = [0u32; 64];
    (ask[0], ask[1]) = (nvencapi_struct_version_for(profile.api_version, 1), NV_ENC_CAPS_SUPPORT_10BIT_ENCODE);
    let mut can = 0;
    let Some(caps) = f.nvEncGetEncodeCaps else { return false };
    unsafe { caps(encoder, codec_to_guid(codec), ask.as_mut_ptr() as *mut _, &mut can) == NV_ENC_SUCCESS && can > 0 }
}

/// The constant quality, on the scale of each codec: smaller is better and bigger.
fn quality(c: Codec, deep: bool) -> u8 {
    match c {
        Codec::H264 => 21,
        // With 10 bits the same number means less.
        Codec::Hevc => 23 - 6 * deep as u8,
        Codec::Av1 => 30 - 8 * deep as u8,
    }
}

/// The lowest AV1 level whose high tier has some room left (at its very limit the driver refuses it), or None if the main tier is enough.
fn av1_high_tier(w: u32, h: u32, fps: u32, bps: u32) -> Option<u32> {
    // Level number, luma samples of a picture, samples per second, Mbps of the main and the high tier.
    const LEVELS: [(u32, u64, u64, u32, u32); 8] = [
        (8, 2_228_224, 66_846_720, 12, 30),
        (9, 2_228_224, 133_693_440, 20, 50),
        (12, 8_912_896, 267_386_880, 30, 100),
        (13, 8_912_896, 534_773_760, 40, 160),
        (14, 8_912_896, 1_069_547_520, 60, 240),
        (16, 35_651_584, 1_069_547_520, 60, 240),
        (17, 35_651_584, 2_139_095_040, 100, 480),
        (18, 35_651_584, 4_278_190_080, 160, 800),
    ];
    let size = w as u64 * h as u64;
    let fits = |l: &&(u32, u64, u64, u32, u32)| l.1 >= size && l.2 >= size * fps as u64;
    let mbps = bps.div_ceil(1_000_000);
    if LEVELS.iter().find(fits)?.3 >= mbps {
        return None;
    }
    LEVELS.iter().filter(fits).find(|l| l.4 > mbps).map(|l| l.0)
}

#[cfg(test)]
mod level_tests {
    use super::av1_high_tier;

    #[test]
    fn high_bitrates_get_a_level_that_allows_them() {
        assert_eq!(av1_high_tier(1920, 1080, 60, 15_000_000), None);
        assert_eq!(av1_high_tier(1280, 720, 60, 30_000_000), Some(9));
        assert_eq!(av1_high_tier(1920, 1080, 60, 45_000_000), Some(9));
        assert_eq!(av1_high_tier(1920, 1080, 60, 60_000_000), Some(12));
        assert_eq!(av1_high_tier(3840, 2160, 60, 225_000_000), Some(14));
        assert_eq!(av1_high_tier(1920, 1080, 240, 300_000_000), Some(17));
    }
}

fn codec_to_guid(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => NV_ENC_CODEC_H264_GUID,
        Codec::Hevc => NV_ENC_CODEC_HEVC_GUID,
        Codec::Av1 => NV_ENC_CODEC_AV1_GUID,
    }
}

