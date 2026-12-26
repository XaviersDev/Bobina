use super::dxgi::texture;
use crate::error::{Error, Result};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

/// Carries frames from the chip that owns the screen to the NVIDIA card through system memory.
pub struct Bridge {
    from: ID3D11DeviceContext,
    to: ID3D11DeviceContext,
    stage: ID3D11Texture2D,
    upload: ID3D11Texture2D,
    out: ID3D11Texture2D,
    row: usize,
    h: usize,
}

fn cpu(device: &ID3D11Device, w: u32, h: u32, read: bool) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if read { D3D11_USAGE_STAGING } else { D3D11_USAGE_DYNAMIC },
        BindFlags: if read { 0 } else { D3D11_BIND_SHADER_RESOURCE.0 as u32 },
        CPUAccessFlags: if read { D3D11_CPU_ACCESS_READ.0 } else { D3D11_CPU_ACCESS_WRITE.0 } as u32,
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t))? };
    t.ok_or_else(|| Error::Capture("no transfer texture".into()))
}

impl Bridge {
    pub fn new(src: &ID3D11Device, from: ID3D11DeviceContext, dst: &ID3D11Device, to: ID3D11DeviceContext, w: u32, h: u32) -> Result<Self> {
        Ok(Self {
            from,
            to,
            stage: cpu(src, w, h, true)?,
            upload: cpu(dst, w, h, false)?,
            out: texture(dst, w, h, 0)?,
            row: w as usize * 4,
            h: h as usize,
        })
    }

    pub fn carry(&mut self, t: &ID3D11Texture2D) -> Result<ID3D11Texture2D> {
        unsafe {
            self.from.CopyResource(&self.stage, t);
            let (mut a, mut b) = (D3D11_MAPPED_SUBRESOURCE::default(), D3D11_MAPPED_SUBRESOURCE::default());
            self.from.Map(&self.stage, 0, D3D11_MAP_READ, 0, Some(&mut a))?;
            if let Err(e) = self.to.Map(&self.upload, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut b)) {
                self.from.Unmap(&self.stage, 0);
                return Err(e.into());
            }
            let (src, dst) = (a.pData as *const u8, b.pData as *mut u8);
            let (sp, dp) = (a.RowPitch as usize, b.RowPitch as usize);
            for y in 0..self.h {
                std::ptr::copy_nonoverlapping(src.add(y * sp), dst.add(y * dp), self.row);
            }
            self.to.Unmap(&self.upload, 0);
            self.from.Unmap(&self.stage, 0);
            self.to.CopyResource(&self.out, &self.upload);
            Ok(self.out.clone())
        }
    }
}
