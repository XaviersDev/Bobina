//! Codes frames anew, with texts and pictures on them.

use super::decode::{self, Decoder};
use super::source::Source;
use super::write::Make;
use crate::audio::aac::MfAacEncoder;
use crate::encoder::{open_gpu, EncodedPacket, Encoder, EncoderConfig, Gpu, Kept};
use crate::error::{Error, Result};
use crate::settings::Codec;
use std::collections::HashMap;
use std::fs::File;
use std::ops::Range;
use std::path::PathBuf;
use tiny_skia::Pixmap;
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// A picture that lies over the film for a while. Its place and size are even, as the colours of a video are kept for
/// two points at a time.
pub struct Sheet {
    pub time: Range<f64>,
    pub x: i32,
    pub y: i32,
    pub pix: Pixmap,
}

const SHADER: &str = "
Texture2D<float4> image : register(t0);
SamplerState smooth : register(s0);
cbuffer Kind : register(b0) { float full; float3 unused; float2 part; float2 unused2; };
struct P { float4 at : SV_Position; float2 uv : UV; };

P vs(uint id : SV_VertexID) {
    P p;
    p.uv = float2((id << 1) & 2, id & 2);
    p.at = float4(p.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return p;
}

float4 plane(P p) : SV_Target { return float4(image.SampleLevel(smooth, p.uv * part, 0).rg * full, 0, 1); }

// The picture is multiplied with its cover already, so black and grey have to be too.
float4 light(P p) : SV_Target {
    float4 c = image.SampleLevel(smooth, p.uv, 0);
    return float4((dot(c.rgb, float3(46.5594, 156.6289, 15.8118)) + 16 * c.a) / 255 * full, 0, 0, c.a);
}

float4 colour(P p) : SV_Target {
    float4 c = image.SampleLevel(smooth, p.uv, 0);
    float2 v = float2(dot(c.rgb, float3(-25.6642, -86.3359, 112.0)), dot(c.rgb, float3(112.0, -101.7303, -10.2699)));
    return float4((v + 128 * c.a) / 255 * full, 0, c.a);
}";

fn shader(entry: PCSTR, model: PCSTR) -> Result<Vec<u8>> {
    unsafe {
        let (mut code, mut log) = (None, None);
        D3DCompile(SHADER.as_ptr() as _, SHADER.len(), None, None, None, entry, model, 0, 0, &mut code, Some(&mut log))
            .map_err(|e| Error::Driver(format!("shader: {e}")))?;
        let b: ID3DBlob = code.ok_or_else(none)?;
        Ok(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
    }
}

fn none() -> Error {
    Error::Driver("no shader".into())
}

fn desc(t: &ID3D11Texture2D) -> D3D11_TEXTURE2D_DESC {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    unsafe { t.GetDesc(&mut d) };
    d
}

/// The formats in which the two planes are looked at.
fn planes(f: DXGI_FORMAT) -> [DXGI_FORMAT; 2] {
    if f == DXGI_FORMAT_P010 { [DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM] } else { [DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM] }
}

/// Draws into the two planes of an encoder's picture.
struct Painter {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    plane: ID3D11PixelShader,
    over: [ID3D11PixelShader; 2],
    smooth: ID3D11SamplerState,
    kind: ID3D11Buffer,
    blend: ID3D11BlendState,
    /// A copy of the decoded picture that a shader can read.
    copy: Option<(ID3D11Texture2D, [ID3D11ShaderResourceView; 2])>,
    targets: HashMap<usize, [ID3D11RenderTargetView; 2]>,
}

impl Painter {
    fn new(gpu: &Gpu) -> Result<Self> {
        let device = gpu.device.clone();
        let (mut vs, mut smooth, mut kind, mut blend) = (None, None, None, None);
        let pixel = |entry: PCSTR| -> Result<ID3D11PixelShader> {
            let mut p = None;
            unsafe { device.CreatePixelShader(&shader(entry, s!("ps_5_0"))?, None, Some(&mut p))? };
            p.ok_or_else(none)
        };
        let (plane, over) = (pixel(s!("plane"))?, [pixel(s!("light"))?, pixel(s!("colour"))?]);
        unsafe {
            device.CreateVertexShader(&shader(s!("vs"), s!("vs_5_0"))?, None, Some(&mut vs))?;
            let edge = D3D11_TEXTURE_ADDRESS_CLAMP;
            let d = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: edge, AddressV: edge, AddressW: edge, ..Default::default() };
            device.CreateSamplerState(&d, Some(&mut smooth))?;
            let d = D3D11_BUFFER_DESC { ByteWidth: 32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            device.CreateBuffer(&d, None, Some(&mut kind))?;
            let mut d = D3D11_BLEND_DESC::default();
            d.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&d, Some(&mut blend))?;
        }
        Ok(Self {
            context: gpu.context.clone(),
            vs: vs.ok_or_else(none)?,
            plane,
            over,
            smooth: smooth.ok_or_else(none)?,
            kind: kind.ok_or_else(none)?,
            blend: blend.ok_or_else(none)?,
            copy: None,
            targets: HashMap::new(),
            device,
        })
    }

    fn target(&mut self, t: &ID3D11Texture2D) -> Result<[ID3D11RenderTargetView; 2]> {
        let key = t.as_raw() as usize;
        if let Some(v) = self.targets.get(&key) {
            return Ok(v.clone());
        }
        let view = |f: DXGI_FORMAT| {
            let d = D3D11_RENDER_TARGET_VIEW_DESC { Format: f, ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut v = None;
            unsafe { self.device.CreateRenderTargetView(t, Some(&d), Some(&mut v))? };
            v.ok_or_else(none)
        };
        let [a, b] = planes(desc(t).Format);
        let v = [view(a)?, view(b)?];
        self.targets.insert(key, v.clone());
        Ok(v)
    }

    /// The decoded picture, `w` x `h` points of it, onto the encoder's.
    fn base(&mut self, src: &ID3D11Texture2D, sub: u32, (w, h): (u32, u32), dst: &ID3D11Texture2D) -> Result<()> {
        let (a, b) = (desc(src), desc(dst));
        let part = D3D11_BOX { left: 0, top: 0, front: 0, right: w & !1, bottom: h & !1, back: 1 };
        if a.Format == b.Format && (w & !1, h & !1) == (b.Width, b.Height) {
            // Point for point: nothing is lost before the encoder.
            unsafe { self.context.CopySubresourceRegion(dst, 0, 0, 0, 0, src, sub, Some(&part)) };
            return Ok(());
        }
        let fits = |t: &ID3D11Texture2D| {
            let d = desc(t);
            (d.Format, d.Width, d.Height) == (a.Format, a.Width, a.Height)
        };
        if !self.copy.as_ref().is_some_and(|c| fits(&c.0)) {
            let d = D3D11_TEXTURE2D_DESC {
                MipLevels: 1,
                ArraySize: 1,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
                ..a
            };
            let mut t = None;
            unsafe { self.device.CreateTexture2D(&d, None, Some(&mut t))? };
            let t: ID3D11Texture2D = t.ok_or_else(none)?;
            let view = |f: DXGI_FORMAT| {
                let mut d = D3D11_SHADER_RESOURCE_VIEW_DESC { Format: f, ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D, ..Default::default() };
                d.Anonymous.Texture2D.MipLevels = 1;
                let mut v = None;
                unsafe { self.device.CreateShaderResourceView(&t, Some(&d), Some(&mut v))? };
                v.ok_or_else(none)
            };
            let [l, c] = planes(a.Format);
            let v = [view(l)?, view(c)?];
            self.copy = Some((t, v));
        }
        let (copy, views) = self.copy.clone().unwrap();
        unsafe { self.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, src, sub, Some(&part)) };
        // The largest area of the same shape, in the middle.
        let k = (b.Width as f32 / w as f32).min(b.Height as f32 / h as f32);
        let even = |v: f32| (v / 2.0).round() * 2.0;
        let (iw, ih) = (even(w as f32 * k), even(h as f32 * k));
        let at = [even((b.Width as f32 - iw) / 2.0), even((b.Height as f32 - ih) / 2.0), iw, ih];
        let (deep, was) = (b.Format == DXGI_FORMAT_P010, a.Format == DXGI_FORMAT_P010);
        let full = match (was, deep) {
            (false, true) => STEP,
            (true, false) => 1.0 / STEP,
            _ => 1.0,
        };
        let targets = self.target(dst)?;
        for (n, t) in targets.iter().enumerate() {
            let black = if n == 0 { 16.0 / 255.0 } else { 128.0 / 255.0 } * if deep { STEP } else { 1.0 };
            unsafe { self.context.ClearRenderTargetView(t, &[black; 4]) };
        }
        let part = [w as f32 / a.Width as f32, h as f32 / a.Height as f32];
        let ps = [self.plane.clone(), self.plane.clone()];
        self.draw(&views, &targets, &ps, at, full, part, false);
        Ok(())
    }

    fn sheet(&mut self, view: &ID3D11ShaderResourceView, at: [f32; 4], dst: &ID3D11Texture2D) -> Result<()> {
        let full = if desc(dst).Format == DXGI_FORMAT_P010 { STEP } else { 1.0 };
        let targets = self.target(dst)?;
        let ps = self.over.clone();
        self.draw(&[view.clone(), view.clone()], &targets, &ps, at, full, [1.0; 2], true);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn draw(&self, from: &[ID3D11ShaderResourceView; 2], to: &[ID3D11RenderTargetView; 2], ps: &[ID3D11PixelShader; 2], at: [f32; 4], full: f32, part: [f32; 2], mix: bool) {
        let c = &self.context;
        let v = [full, 0.0, 0.0, 0.0, part[0], part[1], 0.0, 0.0];
        unsafe {
            c.UpdateSubresource(&self.kind, 0, None, v.as_ptr() as _, 0, 0);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.kind.clone())]));
            if mix {
                c.OMSetBlendState(&self.blend, None, u32::MAX);
            } else {
                c.OMSetBlendState(None, None, u32::MAX);
            }
            for n in 0..2 {
                let half = 1.0 + n as f32;
                let [x, y, w, h] = at.map(|v| v / half);
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 }]));
                c.OMSetRenderTargets(Some(&[Some(to[n].clone())]), None);
                c.PSSetShaderResources(0, Some(&[Some(from[n].clone())]));
                c.PSSetShader(&ps[n], None);
                c.Draw(3, 0);
            }
            c.OMSetRenderTargets(None, None);
            c.OMSetBlendState(None, None, u32::MAX);
            c.PSSetShaderResources(0, Some(&[None]));
        }
    }
}

/// 10 bits stand at the top of 16: so much less than full is the same shade.
const STEP: f32 = 255.0 * 256.0 / 65535.0;

/// A picture of the film in ordinary memory, small.
pub struct Small {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    plain: ID3D11DeviceContext,
    made: Option<Shrink>,
    size: (u32, u32),
}

struct Shrink {
    from: (u32, u32),
    list: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    target: ID3D11Texture2D,
    view: ID3D11VideoProcessorOutputView,
    stage: ID3D11Texture2D,
}

impl Small {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        Ok(Self { device: gpu.device.cast()?, context: gpu.context.cast()?, plain: gpu.context.clone(), made: None, size })
    }

    pub fn shrink(&mut self, src: &ID3D11Texture2D, sub: u32, (w, h): (u32, u32)) -> Result<Pixmap> {
        let d = desc(src);
        unsafe {
            if self.made.as_ref().is_none_or(|m| m.from != (d.Width, d.Height)) {
                self.made = Some(self.make((d.Width, d.Height))?);
            }
            let m = self.made.as_ref().unwrap();
            let mut i = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
            i.Anonymous.Texture2D.ArraySlice = sub;
            let mut v = None;
            self.device.CreateVideoProcessorInputView(src, &m.list, &i, Some(&mut v))?;
            let from = windows::Win32::Foundation::RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            self.context.VideoProcessorSetStreamSourceRect(&m.processor, 0, true, Some(&from));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: std::mem::ManuallyDrop::new(v), ..Default::default() };
            let r = self.context.VideoProcessorBlt(&m.processor, &m.view, 0, std::slice::from_ref(&stream));
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            r?;
            self.plain.CopyResource(&m.stage, &m.target);
            read(&self.plain, &m.stage)
        }
    }

    unsafe fn make(&self, from: (u32, u32)) -> Result<Shrink> {
        let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
        let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: from.0,
            InputHeight: from.1,
            OutputFrameRate: rate,
            OutputWidth: self.size.0,
            OutputHeight: self.size.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let list = self.device.CreateVideoProcessorEnumerator(&d)?;
        let processor = self.device.CreateVideoProcessor(&list, 0)?;
        self.context.VideoProcessorSetStreamFrameFormat(&processor, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        self.context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
        // From 16 to 235 in BT.709, to all shades.
        self.context.VideoProcessorSetStreamColorSpace(&processor, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 1 << 4 });
        self.context.VideoProcessorSetOutputColorSpace(&processor, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 2 << 4 });
        let device = self.plain.GetDevice()?;
        let target = crate::capture::texture(&device, self.size.0, self.size.1, 0)?;
        let o = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut view = None;
        self.device.CreateVideoProcessorOutputView(&target, &list, &o, Some(&mut view))?;
        let stage = stage(&device, self.size)?;
        Ok(Shrink { from, list, processor, target, view: view.ok_or_else(none)?, stage })
    }
}

pub fn stage(device: &ID3D11Device, (w, h): (u32, u32)) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t))? };
    t.ok_or_else(none)
}

/// What lies in a texture that the processor can read.
pub fn read(c: &ID3D11DeviceContext, t: &ID3D11Texture2D) -> Result<Pixmap> {
    let d = desc(t);
    let mut p = Pixmap::new(d.Width, d.Height).ok_or_else(none)?;
    unsafe {
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        c.Map(t, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let row = d.Width as usize * 4;
        for (y, out) in p.data_mut().chunks_exact_mut(row).enumerate() {
            let line = std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), row);
            for (o, i) in out.chunks_exact_mut(4).zip(line.chunks_exact(4)) {
                o.copy_from_slice(&[i[2], i[1], i[0], 255]);
            }
        }
        c.Unmap(t, 0);
    }
    Ok(p)
}

pub struct Maker {
    gpu: Gpu,
    painter: Painter,
    encoder: Encoder,
    decoders: HashMap<PathBuf, (Decoder, File)>,
    sheets: Vec<(Range<f64>, [f32; 4], ID3D11ShaderResourceView)>,
    fps: u32,
}

impl Maker {
    /// Makes frames that stand beside those of `like`.
    pub fn new(card: &str, like: &Source, sheets: &[Sheet]) -> Result<Self> {
        let screen = crate::capture::display::find_display("").map(|d| d.adapter_luid).unwrap_or_default();
        let gpu = open_gpu(card, screen)?;
        let fps = like.fps();
        let deep = crate::storage::ten_bits(like.codec, &like.header);
        let mut fault = None;
        let mut open = |mbps: u32, level: Option<(u32, u32)>| {
            let c = EncoderConfig {
                codec: like.codec,
                input_width: like.w,
                input_height: like.h,
                turn: 1,
                width: like.w,
                height: like.h,
                fps,
                mbps,
                kept: Some(Kept { deep, level }),
            };
            Encoder::new(&gpu, c).map_err(|e| fault = Some(e)).ok()
        };
        // Best is an encoder that writes the very same parameter sets: then no player can tell where it was cut.
        // The higher the bitrate, the less is lost, but a level may forbid it.
        const RATES: [u32; 6] = [300, 200, 120, 80, 50, 20];
        let own = level(like).and_then(|l| RATES.into_iter().find_map(|r| open(r, Some(l)))).filter(|e| e.header() == like.header);
        let encoder = match own.or_else(|| RATES.into_iter().find_map(|r| open(r, None))) {
            Some(e) => e,
            None => return Err(fault.unwrap_or(Error::CodecUnsupported(like.codec.label()))),
        };
        tracing::info!("the same parameter sets: {}", like.header == encoder.header());
        let painter = Painter::new(&gpu)?;
        let sheets = sheets
            .iter()
            .map(|s| {
                let d = D3D11_TEXTURE2D_DESC {
                    Width: s.pix.width(),
                    Height: s.pix.height(),
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                };
                let init = D3D11_SUBRESOURCE_DATA { pSysMem: s.pix.data().as_ptr() as _, SysMemPitch: s.pix.width() * 4, SysMemSlicePitch: 0 };
                let (mut t, mut v) = (None, None);
                unsafe {
                    gpu.device.CreateTexture2D(&d, Some(&init), Some(&mut t))?;
                    let t: ID3D11Texture2D = t.ok_or_else(none)?;
                    gpu.device.CreateShaderResourceView(&t, None, Some(&mut v))?;
                }
                Ok((s.time.clone(), [s.x as f32, s.y as f32, s.pix.width() as f32, s.pix.height() as f32], v.ok_or_else(none)?))
            })
            .collect::<Result<_>>()?;
        Ok(Self { gpu, painter, encoder, decoders: HashMap::new(), sheets, fps })
    }
}

/// The level a stream was coded for, so that the new frames are told the same way.
fn level(s: &Source) -> Option<(u32, u32)> {
    let find = |f: fn(u8) -> bool| crate::storage::split_annex_b_nals(&s.header).into_iter().find(|n| n.first().is_some_and(|b| f(*b))).map(<[u8]>::to_vec);
    match s.codec {
        Codec::H264 => find(|b| b & 31 == 7)?.get(3).map(|l| (*l as u32, 0)),
        Codec::Hevc => {
            let sps = crate::storage::unescape(&find(|b| b >> 1 & 63 == 33)?);
            Some((*sps.get(14)? as u32, sps.get(3)? >> 5 & 1)).map(|(l, t)| (l, t as u32))
        }
        Codec::Av1 => None,
    }
}

impl Make for Maker {
    fn frames(&mut self, s: &Source, frames: Range<usize>, begin: f64, each: &mut dyn FnMut(EncodedPacket) -> Result<()>) -> Result<()> {
        if !self.decoders.contains_key(&s.path) {
            self.decoders.insert(s.path.clone(), (Decoder::new(&self.gpu, s)?, File::open(&s.path)?));
        }
        let (decoder, file) = self.decoders.get_mut(&s.path).unwrap();
        let (painter, encoder, sheets) = (&mut self.painter, &mut self.encoder, &self.sheets);
        let t0 = s.seconds(frames.start) - begin;
        let mut ready = Vec::new();
        let mut first = true;
        let every = self.fps.max(15) as usize;
        let start = frames.start;
        decoder.frames(s, file, frames, &mut |n, picture, sub| {
            let now = s.seconds(n) - t0;
            encoder.fill(&mut |dst| {
                painter.base(picture, sub, (s.w, s.h), dst)?;
                for (_, at, view) in sheets.iter().filter(|x| now >= x.0.start - 1e-6 && now < x.0.end - 1e-6) {
                    painter.sheet(view, *at, dst)?;
                }
                Ok(())
            }, &mut ready)?;
            let key = std::mem::take(&mut first) || (n - start) % every == 0;
            encoder.encode((now * 1e7).max(0.0) as u64, key, &mut ready)?;
            ready.drain(..).try_for_each(&mut *each)
        })?;
        encoder.drain(&mut ready)?;
        ready.into_iter().try_for_each(each)
    }

    fn header(&self) -> Vec<u8> {
        self.encoder.header().to_vec()
    }

    fn sound(&mut self, s: &Source, from: f64, to: f64) -> Result<Vec<Vec<u8>>> {
        sound(s, from, to)
    }
}

/// Sound between two moments as AAC, and a little more, as the coder keeps the last for itself.
pub fn sound(s: &Source, from: f64, to: f64) -> Result<Vec<Vec<u8>>> {
    let v = decode::sound(&s.path, from, to + 0.15)?;
    let pcm: Vec<u8> = v.iter().flatten().flat_map(|x| ((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
    let e = MfAacEncoder::new(192)?;
    let mut out = Vec::new();
    for b in pcm.chunks_exact(4096) {
        out.extend(e.encode_pcm_i16(b, 0)?.into_iter().map(|p| p.0));
    }
    // It answers one frame late: the first holds nothing but silence.
    Ok(out.into_iter().skip(1).collect())
}

impl Drop for Maker {
    fn drop(&mut self) {
        unsafe { self.gpu.context.ClearState() };
    }
}
