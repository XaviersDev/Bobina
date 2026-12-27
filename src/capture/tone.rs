//! Turns the image of an HDR screen into ordinary colours. Taken as it is, it comes out glaring or grey.

use crate::error::{Error, Result};
use windows::core::{s, Interface};
use windows::Win32::Devices::Display::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;

const SHADER: &str = "
Texture2D<float4> image : register(t0);
cbuffer Screen : register(b0) { float white; float3 unused; };

float4 vs(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * float2(2, -2) + float2(-1, 1), 0, 1);
}

float4 ps(float4 at : SV_Position) : SV_Target {
    // 1 is the white of an ordinary window. What is brighter is squeezed in above 0.8.
    float3 c = max(image.Load(int3(at.xy, 0)).rgb * 80 / white, 0);
    float m = max(c.r, max(c.g, c.b));
    if (m > 0.8) c *= (0.8 + 0.2 * (1 - exp(-1.4 * (m - 0.8) / 0.2))) / m;
    c = c <= 0.0031308 ? c * 12.92 : 1.055 * pow(abs(c), 1 / 2.4) - 0.055;
    return float4(c, 1);
}";

pub struct Tone {
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    screen: ID3D11Buffer,
    target: ID3D11RenderTargetView,
    size: (u32, u32),
    /// Used if the captured image cannot be read by a shader directly.
    copy: Option<ID3D11Texture2D>,
}

fn compile(entry: windows::core::PCSTR, model: windows::core::PCSTR) -> Result<ID3DBlob> {
    let (mut code, mut log) = (None, None);
    let r = unsafe {
        D3DCompile(SHADER.as_ptr() as _, SHADER.len(), None, None, None, entry, model, 0, 0, &mut code, Some(&mut log))
    };
    r.map_err(|e| Error::Capture(format!("shader: {e}")))?;
    code.ok_or_else(|| Error::Capture("no shader".into()))
}

fn bytes(b: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

impl Tone {
    /// Draws into `target`. `white` is the brightness of ordinary white on that screen in nits.
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, target: &ID3D11Texture2D, white: f32) -> Result<Self> {
        let none = || Error::Capture("no shader".into());
        unsafe {
            let (mut vs, mut ps, mut screen, mut view) = (None, None, None, None);
            device.CreateVertexShader(bytes(&compile(s!("vs"), s!("vs_5_0"))?), None, Some(&mut vs))?;
            device.CreatePixelShader(bytes(&compile(s!("ps"), s!("ps_5_0"))?), None, Some(&mut ps))?;
            let v = [white, 0.0, 0.0, 0.0];
            let d = D3D11_BUFFER_DESC { ByteWidth: 16, Usage: D3D11_USAGE_IMMUTABLE, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            let init = D3D11_SUBRESOURCE_DATA { pSysMem: v.as_ptr() as _, ..Default::default() };
            device.CreateBuffer(&d, Some(&init), Some(&mut screen))?;
            device.CreateRenderTargetView(target, None, Some(&mut view))?;
            let mut t = D3D11_TEXTURE2D_DESC::default();
            target.GetDesc(&mut t);
            Ok(Self {
                context: context.clone(),
                device: device.clone(),
                vs: vs.ok_or_else(none)?,
                ps: ps.ok_or_else(none)?,
                screen: screen.ok_or_else(none)?,
                target: view.ok_or_else(none)?,
                size: (t.Width, t.Height),
                copy: None,
            })
        }
    }

    pub fn draw(&mut self, image: &ID3D11Texture2D) -> Result<()> {
        unsafe {
            let mut view = None;
            if self.copy.is_some() || self.device.CreateShaderResourceView(image, None, Some(&mut view)).is_err() {
                if self.copy.is_none() {
                    let mut d = D3D11_TEXTURE2D_DESC::default();
                    image.GetDesc(&mut d);
                    (d.BindFlags, d.MiscFlags, d.Usage, d.CPUAccessFlags) = (D3D11_BIND_SHADER_RESOURCE.0 as u32, 0, D3D11_USAGE_DEFAULT, 0);
                    self.device.CreateTexture2D(&d, None, Some(&mut self.copy))?;
                }
                let c = self.copy.as_ref().ok_or_else(|| Error::Capture("no texture".into()))?;
                self.context.CopyResource(c, image);
                self.device.CreateShaderResourceView(c, None, Some(&mut view))?;
            }
            let c = &self.context;
            let port = D3D11_VIEWPORT { Width: self.size.0 as f32, Height: self.size.1 as f32, MaxDepth: 1.0, ..Default::default() };
            c.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            c.RSSetViewports(Some(&[port]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.vs, None);
            c.PSSetShader(&self.ps, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.screen.clone())]));
            c.PSSetShaderResources(0, Some(&[view]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
            Ok(())
        }
    }
}

/// The brightness of ordinary white on an HDR screen, as set in Windows, in nits.
pub fn white(name: &str) -> f32 {
    unsafe {
        let (mut np, mut nm) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
            return 200.0;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).is_err() {
            return 200.0;
        }
        for p in &paths[..np as usize] {
            let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            s.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            s.header.size = size_of_val(&s) as u32;
            (s.header.adapterId, s.header.id) = (p.sourceInfo.adapterId, p.sourceInfo.id);
            if DisplayConfigGetDeviceInfo(&mut s.header) != 0 || super::display::wide_nul_to_string(&s.viewGdiDeviceName) != name {
                continue;
            }
            let mut l = DISPLAYCONFIG_SDR_WHITE_LEVEL::default();
            l.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL;
            l.header.size = size_of_val(&l) as u32;
            (l.header.adapterId, l.header.id) = (p.targetInfo.adapterId, p.targetInfo.id);
            if DisplayConfigGetDeviceInfo(&mut l.header) == 0 && l.SDRWhiteLevel > 0 {
                return l.SDRWhiteLevel as f32 * 80.0 / 1000.0;
            }
        }
        200.0
    }
}

/// The same, asked of a screen that is not open yet.
pub fn hdr_screen(info: &super::display::DisplayInfo) -> bool {
    let a = super::display::find_adapter_by_luid(info.adapter_luid);
    a.is_ok_and(|a| unsafe { a.EnumOutputs(info.output_index) }.and_then(|o| o.cast()).is_ok_and(|o| is_hdr(&o)))
}

/// Whether an image needs this at all.
pub fn is_hdr(output: &windows::Win32::Graphics::Dxgi::IDXGIOutput1) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
    use windows::Win32::Graphics::Dxgi::IDXGIOutput6;
    let d = output.cast::<IDXGIOutput6>().and_then(|o| unsafe { o.GetDesc1() });
    d.is_ok_and(|d| d.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)
}
