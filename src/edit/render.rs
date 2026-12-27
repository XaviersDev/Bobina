//! Codes frames anew, with texts and pictures on them.

use super::decode::{self, Decoder};
use super::source::Source;
use super::look::Mark;
use super::write::{Place, Shot};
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

    /// The decoded picture, `w` x `h` points of it, onto the encoder's, where `place` says.
    fn base(&mut self, src: &ID3D11Texture2D, sub: u32, (w, h): (u32, u32), place: Place, dst: &ID3D11Texture2D) -> Result<()> {
        let (a, b) = (desc(src), desc(dst));
        let part = D3D11_BOX { left: 0, top: 0, front: 0, right: w & !1, bottom: h & !1, back: 1 };
        if a.Format == b.Format && (w & !1, h & !1) == (b.Width, b.Height) && place == Place::default() {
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
        let at = place.rect((w, h), (b.Width as f32, b.Height as f32));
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

type Laid = (Range<f64>, [f32; 4], ID3D11ShaderResourceView);

pub struct Maker {
    gpu: Gpu,
    painter: Painter,
    /// For the few frames at a cut, and for all others. Each is made when it is first needed.
    seam: Option<Encoder>,
    long: Option<Encoder>,
    decoders: HashMap<PathBuf, (Decoder, File)>,
    sheets: Vec<Laid>,
    /// What was drawn for the marks, by their names.
    drawn: HashMap<String, Laid>,
    fps: u32,
    side: (u32, u32),
    /// The highest bitrate for the long ones, in megabits.
    most: u32,
    like: (Codec, bool, Option<(u32, u32)>, Vec<u8>),
}

impl Maker {
    /// Makes frames that stand beside those of `like`, `side` points large. `rate` is the most bits a second that any
    /// of the films has.
    pub fn new(card: &str, like: &Source, side: (u32, u32), rate: u64) -> Result<Self> {
        let screen = crate::capture::display::find_display("").map(|d| d.adapter_luid).unwrap_or_default();
        let gpu = open_gpu(card, screen)?;
        let deep = crate::storage::ten_bits(like.codec, &like.header);
        Ok(Self {
            painter: Painter::new(&gpu)?,
            gpu,
            seam: None,
            long: None,
            decoders: HashMap::new(),
            sheets: Vec::new(),
            drawn: HashMap::new(),
            fps: like.fps(),
            side,
            most: (rate * 2 / 1_000_000).clamp(20, 300) as u32,
            like: (like.codec, deep, level(like).filter(|_| side == (like.w, like.h)), like.header.clone()),
        })
    }

    fn encoder(&mut self, long: bool) -> Result<&mut Encoder> {
        if (if long { &self.long } else { &self.seam }).is_none() {
            let (codec, deep, level, header) = &self.like;
            let mut fault = None;
            let mut open = |mbps: u32, level: Option<(u32, u32)>| {
                let c = EncoderConfig {
                    codec: *codec,
                    input_width: self.side.0,
                    input_height: self.side.1,
                    turn: 1,
                    width: self.side.0,
                    height: self.side.1,
                    fps: self.fps,
                    mbps,
                    kept: Some(Kept { long, deep: *deep, level }),
                };
                Encoder::new(&self.gpu, c).map_err(|e| fault = Some(e)).ok()
            };
            // Best is an encoder that writes the very same parameter sets: then no player can tell where it was cut.
            // The higher the bitrate, the less is lost, but a level may forbid it.
            let rates: Vec<u32> = [300, 200, 120, 80, 50, 20].into_iter().map(|r| if long { r.min(self.most) } else { r }).collect();
            let own = level.and_then(|l| rates.iter().find_map(|r| open(*r, Some(l)))).filter(|e| e.header() == &header[..]);
            let e = match own.or_else(|| rates.iter().find_map(|r| open(*r, None))) {
                Some(e) => e,
                None => return Err(fault.unwrap_or(Error::CodecUnsupported(codec.label()))),
            };
            tracing::info!("the same parameter sets: {}", e.header() == &header[..]);
            *(if long { &mut self.long } else { &mut self.seam }) = Some(e);
        }
        Ok((if long { &mut self.long } else { &mut self.seam }).as_mut().unwrap())
    }

    /// Draws what lies over the film from now on.
    pub fn lay(&mut self, marks: &[Mark], fonts: &mut crate::gfx::Fonts) -> Result<()> {
        let mut drawn = HashMap::new();
        self.sheets.clear();
        for m in marks {
            let name = m.name();
            let mut l = match self.drawn.remove(&name) {
                Some(l) => l,
                None => match m.sheet(fonts, self.side) {
                    Some(s) => self.upload(&s)?,
                    None => continue,
                },
            };
            l.0 = m.time.clone();
            self.sheets.push(l.clone());
            drawn.insert(name, l);
        }
        self.drawn = drawn;
        Ok(())
    }

    fn upload(&self, s: &Sheet) -> Result<Laid> {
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
            self.gpu.device.CreateTexture2D(&d, Some(&init), Some(&mut t))?;
            let t: ID3D11Texture2D = t.ok_or_else(none)?;
            self.gpu.device.CreateShaderResourceView(&t, None, Some(&mut v))?;
        }
        Ok((s.time.clone(), [s.x as f32, s.y as f32, s.pix.width() as f32, s.pix.height() as f32], v.ok_or_else(none)?))
    }

    /// Parameter sets of the frames for a cut or of all others.
    pub fn header(&mut self, long: bool) -> Result<Vec<u8>> {
        Ok(self.encoder(long)?.header().to_vec())
    }

    /// Throws away what the encoders still hold after they were stopped.
    pub fn rest(&mut self) -> Result<()> {
        let mut gone = Vec::new();
        [&mut self.seam, &mut self.long].into_iter().flatten().try_for_each(|e| e.drain(&mut gone))
    }

    /// Hands over the coded frames in order. Each of `starts` becomes a whole picture.
    pub fn frames(&mut self, shot: &Shot, starts: &[usize], each: &mut dyn FnMut(EncodedPacket) -> Result<()>) -> Result<()> {
        let s = shot.s;
        if !self.decoders.contains_key(&s.path) {
            self.decoders.insert(s.path.clone(), (Decoder::new(&self.gpu, s)?, File::open(&s.path)?));
        }
        self.encoder(shot.long)?;
        let (decoder, file) = self.decoders.get_mut(&s.path).unwrap();
        let encoder = (if shot.long { &mut self.long } else { &mut self.seam }).as_mut().unwrap();
        let (painter, sheets) = (&mut self.painter, &self.sheets);
        let t0 = s.seconds(shot.frames.start) - shot.begin;
        let mut ready = Vec::new();
        let every = self.fps.max(15) as usize;
        let mut last = shot.frames.start;
        decoder.frames(s, file, shot.frames.clone(), &mut |n, picture, sub| {
            let now = s.seconds(n) - t0;
            encoder.fill(&mut |dst| {
                painter.base(picture, sub, (s.w, s.h), shot.place, dst)?;
                for (_, at, view) in sheets.iter().filter(|x| now >= x.0.start - 1e-6 && now < x.0.end - 1e-6) {
                    painter.sheet(view, *at, dst)?;
                }
                Ok(())
            }, &mut ready)?;
            let key = n == shot.frames.start || starts.contains(&n) || n - last >= every;
            if key {
                last = n;
            }
            encoder.encode((now * 1e7).max(0.0) as u64, key, &mut ready)?;
            ready.drain(..).try_for_each(&mut *each)
        })?;
        encoder.drain(&mut ready)?;
        ready.into_iter().try_for_each(each)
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

/// The sound of a film as AAC, from its beginning on. `go` is asked in between and may end it.
pub fn sound(s: &Source, go: &mut dyn FnMut() -> Result<()>) -> Result<Vec<Vec<u8>>> {
    decode::start()?;
    let e = MfAacEncoder::new(192)?;
    let (mut out, mut pcm) = (Vec::new(), Vec::new());
    let mut feed = |v: &[[f32; 2]]| -> Result<()> {
        pcm.extend(v.iter().flatten().flat_map(|x| ((x.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()));
        let whole = pcm.len() / 4096 * 4096;
        for b in pcm[..whole].chunks_exact(4096) {
            out.extend(e.encode_pcm_i16(b, 0)?.into_iter().map(|p| p.0));
        }
        pcm.drain(..whole);
        go()
    };
    decode::sound(&s.path, &mut feed)?;
    // What the coder keeps for itself has to be pushed out.
    feed(&[[0.0; 2]; 4096])?;
    // It answers one frame late: the first holds nothing but silence.
    Ok(out.into_iter().skip(1).collect())
}

impl Drop for Maker {
    fn drop(&mut self) {
        unsafe { self.gpu.context.ClearState() };
    }
}
