mod convert;
mod detect;
mod fine;
mod mf;
mod nvenc;
#[allow(non_snake_case, non_camel_case_types, dead_code)]
mod nvenc_sys;
mod shade;

pub use detect::{cards, open_gpu, Card, Gpu, NVIDIA};

use crate::capture::Image;
use crate::error::{Error, Result};
use crate::settings::Codec;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

#[derive(Debug, Clone)]
pub struct EncoderConfig {
    pub codec: Codec,
    pub input_width: u32,
    pub input_height: u32,
    /// How the image is turned, as in DXGI_MODE_ROTATION.
    pub turn: i32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub mbps: u32,
    pub kept: Option<Kept>,
}

/// For frames that will stand beside others that were coded before.
#[derive(Debug, Clone)]
pub struct Kept {
    /// Many frames in a row: as fast as it goes and as good as a recording. Otherwise better than one, as the
    /// frames beside them have been through this only once.
    pub long: bool,
    /// 10 bits a colour.
    pub deep: bool,
    /// Level and tier.
    pub level: Option<(u32, u32)>,
}

#[derive(Debug, Clone)]
pub struct EncodedPacket {
    pub data: Vec<u8>,
    pub pts_100ns: u64,
    pub is_keyframe: bool,
}

pub enum Encoder {
    Nvenc(Box<nvenc::NvencEncoder>),
    Mf(Box<mf::MfEncoder>),
}

impl Encoder {
    pub fn new(gpu: &Gpu, config: EncoderConfig) -> Result<Self> {
        if gpu.vendor == NVIDIA {
            match nvenc::NvencEncoder::new(&gpu.device, &gpu.context, config.clone()) {
                Ok(e) => return Ok(Self::Nvenc(Box::new(e))),
                Err(e @ Error::CodecUnsupported(_)) => return Err(e),
                Err(e) if config.kept.is_some() => return Err(e),
                Err(e) => {
                    tracing::warn!("nvenc: {e}");
                    // The driver also offers its encoder the common way.
                    return mf::MfEncoder::new(gpu, config).map(|e| Self::Mf(Box::new(e))).map_err(|_| e);
                }
            }
        }
        mf::MfEncoder::new(gpu, config).map(|e| Self::Mf(Box::new(e)))
    }

    /// Takes over an image of the screen.
    pub fn load(&mut self, image: &Image, out: &mut Vec<EncodedPacket>) -> Result<()> {
        match self {
            Self::Nvenc(e) => e.load(image),
            Self::Mf(e) => e.load(image, out),
        }
    }

    /// Has the encoder's own picture drawn by `draw`, in place of an image of the screen.
    pub fn fill(&mut self, draw: &mut dyn FnMut(&ID3D11Texture2D) -> Result<()>, out: &mut Vec<EncodedPacket>) -> Result<()> {
        match self {
            Self::Nvenc(e) => draw(e.input()),
            Self::Mf(e) => e.fill(draw, out),
        }
    }

    /// Waits for all that is still with the encoder.
    pub fn drain(&mut self, out: &mut Vec<EncodedPacket>) -> Result<()> {
        match self {
            Self::Nvenc(e) => e.drain(out),
            Self::Mf(e) => e.drain(out),
        }
    }

    /// Encodes the image taken over last.
    pub fn encode(&mut self, pts: u64, key: bool, out: &mut Vec<EncodedPacket>) -> Result<()> {
        match self {
            Self::Nvenc(e) => e.encode(pts, key).map(|p| out.extend(p)),
            Self::Mf(e) => e.encode(pts, key, out),
        }
    }

    pub fn set_input(&mut self, gpu: &Gpu, w: u32, h: u32, turn: i32) -> Result<()> {
        match self {
            Self::Nvenc(e) => e.set_input(&gpu.device, &gpu.context, w, h, turn),
            Self::Mf(e) => e.set_input(gpu, w, h, turn),
        }
    }

    pub fn config(&self) -> &EncoderConfig {
        match self {
            Self::Nvenc(e) => &e.config,
            Self::Mf(e) => &e.config,
        }
    }

    /// Parameter sets for the head of the file. May be empty until the first key frame.
    pub fn header(&self) -> &[u8] {
        match self {
            Self::Nvenc(e) => e.sequence_params(),
            Self::Mf(e) => &e.header,
        }
    }
}
