//! Finds the parts of an image in which an encoder saves too much.
//!
//! Dark and even areas, a night sky above all, are nothing to a constant quality: a few steps of brightness fall
//! away and leave squares. The remedy of the driver takes 35 MB of video memory. Told by hand where to take more
//! care, the encoder does as well without any.

use super::convert::Converter;
use crate::capture::Image;
use crate::error::{Error, Result};
use crate::settings::Codec;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

pub struct Shade {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    converter: Converter,
    small: ID3D11Texture2D,
    /// In ordinary memory: what was looked at last, and whether it waits to be read.
    stage: ID3D11Texture2D,
    waits: bool,
    /// Size of the small picture: two by two points for each block of the encoder.
    w: usize,
    h: usize,
    /// What part of the small picture the video takes up, if its last blocks stick out.
    cover: (f32, f32),
    out: (u32, u32),
    /// How much a step counts on the scale of the codec, in tenths.
    scale: i32,
    pub deltas: Vec<i8>,
}

/// The side of a block for which NVENC takes a value of its own.
fn block(c: Codec) -> u32 {
    match c {
        Codec::H264 => 16,
        Codec::Hevc => 32,
        Codec::Av1 => 64,
    }
}

fn nv12(device: &ID3D11Device, w: u32, h: u32, read: bool) -> Result<ID3D11Texture2D> {
    let d = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if read { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        BindFlags: if read { 0 } else { D3D11_BIND_RENDER_TARGET.0 as u32 },
        CPUAccessFlags: if read { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        MiscFlags: 0,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&d, None, Some(&mut t))? };
    t.ok_or_else(|| Error::Driver("no small picture".into()))
}

impl Shade {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, codec: Codec, input: (u32, u32), out: (u32, u32), turn: i32) -> Result<Self> {
        let b = block(codec);
        let (bw, bh) = (out.0.div_ceil(b), out.1.div_ceil(b));
        let (w, h) = (bw * 2, bh * 2);
        let cover = (out.0 as f32 / (bw * b) as f32, out.1 as f32 / (bh * b) as f32);
        Ok(Self {
            device: device.clone(),
            context: context.clone(),
            converter: Converter::shrinking(device, context, input, out, (w, h), cover, turn)?,
            small: nv12(device, w, h, false)?,
            stage: nv12(device, w, h, true)?,
            waits: false,
            w: w as usize,
            h: h as usize,
            cover,
            out,
            scale: match codec {
                Codec::H264 => 10,
                Codec::Hevc => 12,
                Codec::Av1 => 90,
            },
            deltas: vec![0; (bw * bh) as usize],
        })
    }

    pub fn set_input(&mut self, w: u32, h: u32, turn: i32) -> Result<()> {
        self.converter = Converter::shrinking(&self.device, &self.context, (w, h), self.out, (self.w as u32, self.h as u32), self.cover, turn)?;
        Ok(())
    }

    /// Looks at an image. What it finds counts for the next one: by then the card is done, and nobody waits for it.
    pub fn look(&mut self, image: &Image) -> Result<()> {
        self.read();
        if self.waits {
            return Ok(());
        }
        self.converter.convert(&Image { pointer: None, ..*image }, &self.small)?;
        unsafe { self.context.CopyResource(&self.stage, &self.small) };
        self.waits = true;
        Ok(())
    }

    fn read(&mut self) {
        if !self.waits {
            return;
        }
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            if self.context.Map(&self.stage, 0, D3D11_MAP_READ, D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32, Some(&mut m)).is_err() {
                return;
            }
            let rows = std::slice::from_raw_parts(m.pData as *const u8, m.RowPitch as usize * self.h);
            weigh(rows, m.RowPitch as usize, self.w, self.h, self.scale, &mut self.deltas);
            self.context.Unmap(&self.stage, 0);
        }
        self.waits = false;
    }
}

/// From the brightness of the small picture to a finer or coarser step for each block.
fn weigh(y: &[u8], pitch: usize, w: usize, h: usize, scale: i32, out: &mut [i8]) {
    let at = |x: usize, r: usize| y[r.min(h - 1) * pitch + x.min(w - 1)] as i32;
    for (n, d) in out.iter_mut().enumerate() {
        let (x, r) = (n % (w / 2) * 2, n / (w / 2) * 2);
        let (mut low, mut high, mut sum) = (255, 0, 0);
        // The four points of the block and those around it.
        for r in r.saturating_sub(1)..r + 3 {
            for x in x.saturating_sub(1)..x + 3 {
                let v = at(x, r);
                (low, high, sum) = (low.min(v), high.max(v), sum + v);
            }
        }
        let count = ((r + 3 - r.saturating_sub(1)) * (x + 3 - x.saturating_sub(1))) as i32;
        // All of it up to a difference of 5, nothing from 13 on.
        let even = (13 - (high - low)).clamp(0, 8);
        // Black is 16. All of it up to 50, nothing from 110 on.
        let dark = (110 - sum / count).clamp(0, 60);
        *d = -((even * (30 + dark) * scale) / 800) as i8;
    }
}

#[cfg(test)]
mod tests {
    use super::weigh;

    #[test]
    fn dark_and_even_parts_get_more_care() {
        // Left a night sky, in the middle a bright one, right something busy.
        let (w, h) = (24, 4);
        let y: Vec<u8> = (0..w * h).map(|n| match n % w { x if x < 8 => 22 + (n / w) as u8 % 2, x if x < 16 => 170, x => if (x + n / w) % 2 == 0 { 40 } else { 90 } }).collect();
        let mut d = vec![0i8; w / 2 * (h / 2)];
        weigh(&y, w, w, h, 10, &mut d);
        assert_eq!(d[1], -9);
        assert_eq!(d[6], -3);
        assert_eq!(d[10], 0);
        assert!(d.iter().all(|v| (-9..=0).contains(v)));
        weigh(&y, w, w, h, 90, &mut d);
        assert_eq!(d[1], -81);
    }
}
