//! Turns the screen's colours into the encoder's without steps.
//!
//! The encoder knows fewer shades than the screen, most of all in the dark. Rounded, a night sky falls into patches
//! of slightly wrong colour, and no bitrate brings back what was lost before the encoder. So what rounding takes off
//! one point is given to those around it, and on average the colour is right. Areas of one colour, as windows have, stay
//! as they are: there is nothing to smooth, and it would only take space.

use crate::error::{Error, Result};
use std::sync::OnceLock;
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// `base`, `along` and `down` lead from a point of the video to one of the image. `tap` is how far around it
/// to look, if several points of the image become one, and `near` two points of the image.
const SHADER: &str = "
Texture2D<float4> image : register(t0);
SamplerState smooth : register(s0);
cbuffer Way : register(b0) { float2 base, along, down, tap; float spread; float2 near; float ten; };

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}

float3 at(float2 p) {
    float2 u = base + p.x * along + p.y * down, a = along * tap.x, b = down * tap.y;
    if (tap.x + tap.y == 0) return image.SampleLevel(smooth, u, 0).rgb;
    return (image.SampleLevel(smooth, u + a + b, 0).rgb + image.SampleLevel(smooth, u + a - b, 0).rgb
          + image.SampleLevel(smooth, u - a + b, 0).rgb + image.SampleLevel(smooth, u - a - b, 0).rgb) / 4;
}

float spreads(float2 p) {
    float2 u = base + p.x * along + p.y * down;
    float3 c = image.SampleLevel(smooth, u, 0).rgb;
    float3 d = abs(image.SampleLevel(smooth, u + float2(near.x, 0), 0).rgb - c) + abs(image.SampleLevel(smooth, u - float2(near.x, 0), 0).rgb - c)
             + abs(image.SampleLevel(smooth, u + float2(0, near.y), 0).rgb - c) + abs(image.SampleLevel(smooth, u - float2(0, near.y), 0).rgb - c);
    return d.r + d.g + d.b > 0.002 ? spread : 0;
}

float noise(float2 p) {
    return frac(52.9829189 * frac(dot(floor(p), float2(0.06711056, 0.00583715)))) - 0.5;
}

// From steps of 8 bits to what the plane takes. One of 10 bits keeps them at the top of 16.
float2 put(float2 v, float2 n) {
    return ten ? floor(v * 4 + n + 0.5) * 64 / 65535 : (v + n) / 255;
}

// BT.709 from 16 to 235.
float light(float4 p : SV_Position) : SV_Target {
    return put(dot(at(p.xy), float3(46.5594, 156.6289, 15.8118)) + 16, spreads(p.xy) * noise(p.xy)).x;
}

float2 colour(float4 p : SV_Position) : SV_Target {
    float3 c = at(p.xy);
    return put(float2(dot(c, float3(-25.6642, -86.3359, 112.0)), dot(c, float3(112.0, -101.7303, -10.2699))) + 128,
        spreads(p.xy) * float2(noise(p.xy + 47), noise(p.xy + 113)));
}";

type Code = std::result::Result<[Vec<u8>; 3], String>;

fn code() -> &'static Code {
    static CODE: OnceLock<Code> = OnceLock::new();
    CODE.get_or_init(|| {
        let make = |entry: PCSTR, model: PCSTR| unsafe {
            let (mut code, mut log) = (None, None);
            D3DCompile(SHADER.as_ptr() as _, SHADER.len(), None, None, None, entry, model, 0, 0, &mut code, Some(&mut log)).map_err(|e| e.to_string())?;
            let b: ID3DBlob = code.ok_or("no shader")?;
            Ok::<_, String>(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
        };
        Ok([make(s!("vs"), s!("vs_5_0"))?, make(s!("light"), s!("ps_5_0"))?, make(s!("colour"), s!("ps_5_0"))?])
    })
}

/// The two planes of an encoder's picture.
type Planes = [ID3D11RenderTargetView; 2];

fn deep(t: &ID3D11Texture2D) -> bool {
    let mut d = D3D11_TEXTURE2D_DESC::default();
    unsafe { t.GetDesc(&mut d) };
    d.Format == DXGI_FORMAT_P010
}

pub struct Fine {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: [ID3D11PixelShader; 2],
    smooth: ID3D11SamplerState,
    way: ID3D11Buffer,
    /// How much of a step is spread: 1, or 0 for a picture that is only measured.
    spread: f32,
    turn: i32,
    images: Vec<(ID3D11Texture2D, ID3D11ShaderResourceView, (f32, f32))>,
    /// An encoder has a few pictures and takes turns with them.
    pictures: Vec<(usize, Planes)>,
}

/// How far from the middle to look, in points of the image, if so many of them become one.
fn reach(points: f32) -> f32 {
    match points {
        p if p <= 1.0 => 0.0,
        p if p <= 2.0 => (p - 1.0) / 2.0,
        p => p / 4.0,
    }
}

/// `from` is an area of an image with the size `all`, `to` one of a plane. Both as x, y, width and height.
fn way(from: [f32; 4], all: (f32, f32), to: [f32; 4], turn: i32, spread: f32) -> [f32; 12] {
    // Seen from the video, the image may lie on its side.
    let side = matches!(turn, 2 | 4);
    let (iw, ih) = if side { (from[3], from[2]) } else { (from[2], from[3]) };
    // From 0 to 1 over the area: where its first corner is, and where the two edges from it lead.
    let (o, a, d) = match turn {
        2 => ((0.0, 1.0), (0.0, -1.0), (1.0, 0.0)),
        3 => ((1.0, 1.0), (-1.0, 0.0), (0.0, -1.0)),
        4 => ((1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)),
        _ => ((0.0, 0.0), (1.0, 0.0), (0.0, 1.0)),
    };
    let (sx, sy) = (from[2] / all.0, from[3] / all.1);
    let along = (a.0 * sx / to[2], a.1 * sy / to[2]);
    let down = (d.0 * sx / to[3], d.1 * sy / to[3]);
    let base = (
        from[0] / all.0 + o.0 * sx - to[0] * along.0 - to[1] * down.0,
        from[1] / all.1 + o.1 * sy - to[0] * along.1 - to[1] * down.1,
    );
    let tap = |points: f32| reach(points) / points;
    [base.0, base.1, along.0, along.1, down.0, down.1, tap(iw / to[2]), tap(ih / to[3]), spread, 2.0 / all.0, 2.0 / all.1, 0.0]
}

impl Fine {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, turn: i32, spread: f32) -> Result<Self> {
        let none = || Error::Driver("no shader".into());
        let [v, l, c] = code().as_ref().map_err(|e| Error::Driver(format!("shader: {e}")))?;
        unsafe {
            let (mut vs, mut light, mut colour, mut smooth, mut way) = (None, None, None, None, None);
            device.CreateVertexShader(v, None, Some(&mut vs))?;
            device.CreatePixelShader(l, None, Some(&mut light))?;
            device.CreatePixelShader(c, None, Some(&mut colour))?;
            let edge = D3D11_TEXTURE_ADDRESS_CLAMP;
            let d = D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, AddressU: edge, AddressV: edge, AddressW: edge, ..Default::default() };
            device.CreateSamplerState(&d, Some(&mut smooth))?;
            let d = D3D11_BUFFER_DESC { ByteWidth: 48, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            device.CreateBuffer(&d, None, Some(&mut way))?;
            Ok(Self {
                device: device.clone(),
                context: context.clone(),
                vs: vs.ok_or_else(none)?,
                ps: [light.ok_or_else(none)?, colour.ok_or_else(none)?],
                smooth: smooth.ok_or_else(none)?,
                way: way.ok_or_else(none)?,
                spread,
                turn,
                images: Vec::new(),
                pictures: Vec::new(),
            })
        }
    }

    /// Lets go of the images seen so far.
    pub fn forget(&mut self) {
        self.images.clear();
    }

    /// Scales the part `from` of an image to the area `to`, and writes only what lies within `only`.
    /// With `bars` all else becomes black.
    pub fn blit(&mut self, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, from: RECT, to: RECT, only: RECT, bars: bool) -> Result<()> {
        let (view, all) = self.image(src)?;
        let planes = self.picture(dst)?;
        let ten = deep(dst) as u8 as f32;
        // Beyond the image a shader would go on with its last points.
        let only = RECT { left: only.left.max(to.left), top: only.top.max(to.top), right: only.right.min(to.right), bottom: only.bottom.min(to.bottom) };
        let area = |r: RECT, half: f32| [r.left as f32 / half, r.top as f32 / half, (r.right - r.left) as f32 / half, (r.bottom - r.top) as f32 / half];
        let c = &self.context;
        unsafe {
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetShaderResources(0, Some(&[Some(view)]));
            c.PSSetSamplers(0, Some(&[Some(self.smooth.clone())]));
            c.PSSetConstantBuffers(0, Some(&[Some(self.way.clone())]));
            for (n, (plane, ps)) in planes.iter().zip(&self.ps).enumerate() {
                let half = 1.0 + n as f32;
                let mut v = way(area(from, 1.0), all, area(to, half), self.turn, self.spread);
                v[11] = ten;
                c.UpdateSubresource(&self.way, 0, None, v.as_ptr() as _, 0, 0);
                if bars {
                    let black = if n == 0 { 16.0 / 255.0 } else { 128.0 / 255.0 };
                    c.ClearRenderTargetView(plane, &[black; 4]);
                }
                let [x, y, w, h] = area(only, half);
                c.RSSetViewports(Some(&[D3D11_VIEWPORT { TopLeftX: x, TopLeftY: y, Width: w, Height: h, MinDepth: 0.0, MaxDepth: 1.0 }]));
                c.OMSetRenderTargets(Some(&[Some(plane.clone())]), None);
                c.PSSetShader(ps, None);
                c.Draw(3, 0);
            }
            c.OMSetRenderTargets(None, None);
            c.PSSetShaderResources(0, Some(&[None]));
        }
        Ok(())
    }

    fn image(&mut self, t: &ID3D11Texture2D) -> Result<(ID3D11ShaderResourceView, (f32, f32))> {
        if let Some((_, v, s)) = self.images.iter().find(|(k, ..)| k == t) {
            return Ok((v.clone(), *s));
        }
        let (mut v, mut d) = (None, D3D11_TEXTURE2D_DESC::default());
        unsafe {
            t.GetDesc(&mut d);
            self.device.CreateShaderResourceView(t, None, Some(&mut v))?;
        }
        let v = v.ok_or_else(|| Error::Driver("no view of the image".into()))?;
        let size = (d.Width as f32, d.Height as f32);
        // Windows takes turns with a few textures. A view keeps its texture, so old ones must go.
        if self.images.len() >= 4 {
            self.images.remove(0);
        }
        self.images.push((t.clone(), v.clone(), size));
        Ok((v, size))
    }

    fn picture(&mut self, t: &ID3D11Texture2D) -> Result<Planes> {
        let key = t.as_raw() as usize;
        if let Some((_, v)) = self.pictures.iter().find(|(k, _)| *k == key) {
            return Ok(v.clone());
        }
        let plane = |f: DXGI_FORMAT| {
            let d = D3D11_RENDER_TARGET_VIEW_DESC { Format: f, ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
            let mut v = None;
            unsafe { self.device.CreateRenderTargetView(t, Some(&d), Some(&mut v))? };
            v.ok_or_else(|| Error::Driver("no view of the picture".into()))
        };
        let (light, colour) = if deep(t) { (DXGI_FORMAT_R16_UNORM, DXGI_FORMAT_R16G16_UNORM) } else { (DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM) };
        let v = [plane(light)?, plane(colour)?];
        self.pictures.push((key, v.clone()));
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where in the image a point of the video comes from, in points.
    fn at(v: [f32; 12], all: (f32, f32), p: (f32, f32)) -> (f32, f32) {
        ((v[0] + p.0 * v[2] + p.1 * v[4]) * all.0, (v[1] + p.0 * v[3] + p.1 * v[5]) * all.1)
    }

    fn near(a: (f32, f32), b: (f32, f32)) {
        assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01, "{a:?} {b:?}");
    }

    #[test]
    fn the_same_size_takes_each_point_as_it_is() {
        let all = (1920.0, 1080.0);
        let whole = [0.0, 0.0, 1920.0, 1080.0];
        let v = way(whole, all, whole, 1, 1.0);
        near(at(v, all, (0.5, 0.5)), (0.5, 0.5));
        near(at(v, all, (1919.5, 1079.5)), (1919.5, 1079.5));
        assert_eq!((v[6], v[7]), (0.0, 0.0));
        // Four points become one of colour, half a point around the corner they share.
        let v = way(whole, all, [0.0, 0.0, 960.0, 540.0], 1, 1.0);
        near(at(v, all, (0.5, 0.5)), (1.0, 1.0));
        assert_eq!((v[6], v[7]), (0.25, 0.25));
    }

    #[test]
    fn a_piece_for_the_pointer_lands_where_it_was_taken() {
        // The texture is larger than the piece.
        let all = (128.0, 128.0);
        let v = way([0.0, 0.0, 40.0, 36.0], all, [100.0, 200.0, 40.0, 36.0], 1, 1.0);
        near(at(v, all, (100.5, 200.5)), (0.5, 0.5));
        near(at(v, all, (139.5, 235.5)), (39.5, 35.5));
    }

    #[test]
    fn a_turned_screen_comes_out_upright() {
        // Held upright, the image lies on its side in memory.
        let (all, from, to) = ((1920.0, 1080.0), [0.0, 0.0, 1920.0, 1080.0], [0.0, 0.0, 1080.0, 1920.0]);
        let v = way(from, all, to, 2, 1.0);
        near(at(v, all, (0.5, 0.5)), (0.5, 1079.5));
        near(at(v, all, (1079.5, 0.5)), (0.5, 0.5));
        let v = way(from, all, to, 4, 1.0);
        near(at(v, all, (0.5, 0.5)), (1919.5, 0.5));
        let v = way(from, all, from, 3, 1.0);
        near(at(v, all, (0.5, 0.5)), (1919.5, 1079.5));
    }

    #[test]
    fn smaller_pictures_look_at_all_points() {
        assert_eq!(reach(1.0), 0.0);
        assert_eq!(reach(2.0), 0.5);
        assert_eq!(reach(4.0), 1.0);
    }
}
