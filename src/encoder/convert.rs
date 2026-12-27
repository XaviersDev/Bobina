use super::fine::Fine;
use super::NVIDIA;
use crate::capture::{pointer::baked, texture, Image};
use crate::error::{Error, Result};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_RATIONAL;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;

/// Turns images of the screen into the encoder's colours and size, all on the card.
pub struct Converter {
    fine: Option<Fine>,
    /// The driver's own way, where a shader will not do.
    plain: Option<Plain>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    turn: i32,
    /// Where the picture goes: the source size and the area of the output.
    from: (i32, i32),
    to: RECT,
    whole: RECT,
    /// Whether the pointer may be drawn on a piece of the screen instead of a copy of all of it.
    piecewise: bool,
    /// A piece of the screen for the pointer to be drawn on.
    patch: Option<(ID3D11Texture2D, i32, i32)>,
    /// The whole screen, only where a piece will not do.
    full: Option<ID3D11Texture2D>,
    copies: bool,
    /// Images since the pointer was last seen.
    without: u32,
}

/// The video processor of the driver.
struct Plain {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    in_views: Vec<(ID3D11Texture2D, ID3D11VideoProcessorInputView)>,
    out_views: Vec<(usize, ID3D11VideoProcessorOutputView)>,
}

fn nvidia(device: &ID3D11Device) -> bool {
    let of = || unsafe { device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc() };
    of().is_ok_and(|d| d.VendorId == NVIDIA)
}

/// One side of the piece around the pointer: the part to take, and which of it is written. Colours are
/// kept for two pixels at a time, so it starts and ends evenly and has a rim that is only read.
fn span(at: i32, len: i32, all: i32) -> Option<[i32; 4]> {
    if at >= all || at + len <= 0 {
        return None;
    }
    let (x, y) = ((at - 2).max(0) & !1, (at + len + 3).min(all) & !1);
    let y = if at + len + 3 >= all { all } else { y };
    Some([(x - 2).max(0), (y + 2).min(all), x, y])
}

/// The largest centred area of the same shape. Small differences from rounding are stretched away.
fn fit((iw, ih): (u32, u32), (ow, oh): (u32, u32)) -> RECT {
    let (a, b) = (iw as u64 * oh as u64, ih as u64 * ow as u64);
    let (mut w, mut h) = (ow, oh);
    if a.abs_diff(b) * 200 > a.max(b) {
        if a > b {
            h = (ih as u64 * ow as u64 / iw.max(1) as u64) as u32 & !1;
        } else {
            w = (iw as u64 * oh as u64 / ih.max(1) as u64) as u32 & !1;
        }
    }
    let (x, y) = (((ow - w) / 2 & !1) as i32, ((oh - h) / 2 & !1) as i32);
    RECT { left: x, top: y, right: x + w as i32, bottom: y + h as i32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_piece_for_the_pointer_covers_it() {
        assert_eq!(span(101, 32, 1920), Some([96, 138, 98, 136]));
        assert_eq!(span(-5, 32, 1920), Some([0, 32, 0, 30]));
        assert_eq!(span(1910, 32, 1920), Some([1906, 1920, 1908, 1920]));
        assert_eq!(span(1920, 32, 1920), None);
        for at in -31..1920 {
            let [a, b, x, y] = span(at, 32, 1920).unwrap();
            assert!(a % 2 == 0 && b % 2 == 0 && x % 2 == 0 && y % 2 == 0);
            assert!(0 <= a && a <= x && y <= b && b <= 1920 && x <= at.max(0) && y >= (at + 32).min(1920));
        }
    }

    #[test]
    fn another_shape_gets_bars() {
        let r = |a, b| {
            let r = fit(a, b);
            (r.left, r.top, r.right, r.bottom)
        };
        assert_eq!(r((1280, 720), (1920, 1080)), (0, 0, 1920, 1080));
        assert_eq!(r((1366, 768), (1920, 1080)), (0, 0, 1920, 1080));
        assert_eq!(r((1280, 960), (1920, 1080)), (240, 0, 1680, 1080));
        assert_eq!(r((2560, 1080), (1920, 1080)), (0, 134, 1920, 944));
    }
}

impl Converter {
    pub fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, from: (u32, u32), out: (u32, u32), turn: i32) -> Self {
        Self::with(device, context, from, out, turn, 1.0)
    }

    fn with(device: &ID3D11Device, context: &ID3D11DeviceContext, from: (u32, u32), out: (u32, u32), turn: i32, spread: f32) -> Self {
        // DXGI: 1 is upright, 2, 3 and 4 are 90, 180 and 270 degrees.
        let side = matches!(turn, 2 | 4);
        let fine = Fine::new(device, context, turn, spread).map_err(|e| tracing::warn!("{e}")).ok();
        Self {
            piecewise: turn <= 1 && from == out && (fine.is_some() || nvidia(device)),
            fine,
            plain: None,
            device: device.clone(),
            context: context.clone(),
            turn,
            from: (from.0 as i32, from.1 as i32),
            to: fit(if side { (from.1, from.0) } else { from }, out),
            whole: RECT { left: 0, top: 0, right: out.0 as i32, bottom: out.1 as i32 },
            patch: None,
            full: None,
            copies: false,
            without: 0,
        }
    }

    /// Gives the same picture as one with the size `out`, but small, on the part `cover` of it.
    pub fn shrinking(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        from: (u32, u32),
        out: (u32, u32),
        small: (u32, u32),
        cover: (f32, f32),
        turn: i32,
    ) -> Self {
        let mut c = Self::with(device, context, from, small, turn, 0.0);
        let r = fit(if matches!(turn, 2 | 4) { (from.1, from.0) } else { from }, out);
        let across = |v: i32| (v as f32 / out.0 as f32 * cover.0 * small.0 as f32).round() as i32;
        let down = |v: i32| (v as f32 / out.1 as f32 * cover.1 * small.1 as f32).round() as i32;
        c.to = RECT { left: across(r.left), top: down(r.top), right: across(r.right), bottom: down(r.bottom) };
        c
    }

    /// Turns an image into the encoder's colours, with the pointer on it.
    pub fn convert(&mut self, image: &Image, dst: &ID3D11Texture2D) -> Result<()> {
        let whole = RECT { left: 0, top: 0, right: self.from.0, bottom: self.from.1 };
        let (to, all) = (self.to, self.whole);
        let pointer = image.pointer.as_ref();
        self.without = if pointer.is_some() { 0 } else { self.without.saturating_add(1) };
        if self.copies || pointer.is_some() && !self.piecewise {
            let t = baked(&self.device, &self.context, image, &mut self.full)?;
            let r = self.blit(&t, dst, whole, to, all);
            if r.is_ok() || self.fine.is_none() {
                return r;
            }
            self.fine = None;
            self.copies = false;
            self.piecewise &= nvidia(&self.device);
            return self.convert(image, dst);
        }
        if self.without == 300 && self.full.take().is_some() {
            self.forget();
        }
        if let Err(e) = self.blit(image.texture, dst, whole, to, all) {
            // Should a driver refuse the screen's own texture, a copy will do. Failing that, its own way.
            tracing::warn!("{e}");
            self.copies = true;
            self.forget();
            return self.convert(image, dst);
        }
        let Some(p) = pointer else { return Ok(()) };
        let Some((x, y)) = span(p.x, p.w, self.from.0).zip(span(p.y, p.h, self.from.1)) else { return Ok(()) };
        let (w, h) = (x[1] - x[0], y[1] - y[0]);
        let t = match &self.patch {
            Some((t, pw, ph)) if *pw >= w && *ph >= h => t.clone(),
            _ => {
                let (pw, ph) = ((w.max(128) + 63) & !63, (h.max(128) + 63) & !63);
                let t = texture(&self.device, pw as u32, ph as u32, D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32)?;
                self.patch = Some((t.clone(), pw, ph));
                t
            }
        };
        let part = D3D11_BOX { left: x[0] as u32, top: y[0] as u32, front: 0, right: x[1] as u32, bottom: y[1] as u32, back: 1 };
        unsafe { self.context.CopySubresourceRegion(&t, 0, 0, 0, 0, image.texture, 0, Some(&part)) };
        if let Err(e) = p.draw(&t, x[0], y[0]) {
            tracing::warn!("pointer: {e}");
            return Ok(());
        }
        self.blit(
            &t,
            dst,
            RECT { left: 0, top: 0, right: w, bottom: h },
            RECT { left: x[0], top: y[0], right: x[1], bottom: y[1] },
            RECT { left: x[2], top: y[2], right: x[3], bottom: y[3] },
        )
    }

    /// Scales the part `from` of a texture to the area `to`, and writes only what lies within `only`.
    fn blit(&mut self, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, from: RECT, to: RECT, only: RECT) -> Result<()> {
        if let Some(f) = &mut self.fine {
            return f.blit(src, dst, from, to, only, only == self.whole && to != only);
        }
        let plain = match &mut self.plain {
            Some(p) => p,
            None => {
                let size = |v: i32| v as u32;
                let (i, o) = ((size(self.from.0), size(self.from.1)), (size(self.whole.right), size(self.whole.bottom)));
                self.plain.insert(Plain::new(&self.device, &self.context, i, o, self.turn)?)
            }
        };
        plain.blit(src, dst, from, to, only)
    }

    fn forget(&mut self) {
        if let Some(f) = &mut self.fine {
            f.forget();
        }
        if let Some(p) = &mut self.plain {
            p.in_views.clear();
        }
    }
}

impl Plain {
    fn new(device: &ID3D11Device, context: &ID3D11DeviceContext, (in_w, in_h): (u32, u32), (out_w, out_h): (u32, u32), turn: i32) -> Result<Self> {
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast().map_err(|e| {
                Error::Driver(format!("ID3D11VideoDevice unavailable: {e}"))
            })?;
            let video_context: ID3D11VideoContext = context.cast().map_err(|e| {
                Error::Driver(format!("ID3D11VideoContext unavailable: {e}"))
            })?;

            let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                InputWidth: in_w,
                InputHeight: in_h,
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                OutputWidth: out_w,
                OutputHeight: out_h,
                Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
            };

            let enumerator = video_device
                .CreateVideoProcessorEnumerator(&desc)
                .map_err(|e| {
                    Error::Driver(format!(
                        "CreateVideoProcessorEnumerator failed: {e}"
                    ))
                })?;

            let processor = video_device
                .CreateVideoProcessor(&enumerator, 0)
                .map_err(|e| {
                    Error::Driver(format!("CreateVideoProcessor failed: {e}"))
                })?;

            if turn > 1 {
                video_context.VideoProcessorSetStreamRotation(&processor, 0, true, D3D11_VIDEO_PROCESSOR_ROTATION(turn - 1));
            }
            let black = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } },
            };
            video_context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black);
            video_context.VideoProcessorSetStreamFrameFormat(
                &processor,
                0,
                D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            );
            // Disable driver auto-contrast/color enhancements so recordings match the screen.
            video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            // Capture textures are full-range 0-255 sRGB BGRA; encoded NV12 is studio/limited BT.709.
            // D3D11_VIDEO_PROCESSOR_COLOR_SPACE bit order:
            //   bit 0: Usage (0=playback)
            //   bit 1: RGB_Range (0=full 0-255, 1=limited 16-235)
            //   bit 2: YCbCr_Matrix (0=BT.601, 1=BT.709)
            //   bit 3: YCbCr_xvYCC (0=conventional)
            //   bits 4..5: Nominal_Range (1=16-235 studio, 2=0-255 full)
            let input_color_space = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: (1 << 2) | (2 << 4), // 0x24: full-range 0-255 RGB, BT.709
            };
            let output_color_space = D3D11_VIDEO_PROCESSOR_COLOR_SPACE {
                _bitfield: (1 << 2) | (1 << 4), // 0x14: studio/limited 16-235 YCbCr, BT.709
            };
            video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &input_color_space);
            video_context.VideoProcessorSetOutputColorSpace(&processor, &output_color_space);
            Ok(Self { video_device, video_context, enumerator, processor, in_views: Vec::new(), out_views: Vec::new() })
        }
    }

    fn blit(&mut self, src: &ID3D11Texture2D, dst: &ID3D11Texture2D, from: RECT, to: RECT, only: RECT) -> Result<()> {
        unsafe {
            let view = self.in_view(src)?;
            let out = self.out_view(dst)?;
            let c = &self.video_context;
            c.VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&from));
            c.VideoProcessorSetStreamDestRect(&self.processor, 0, true, Some(&to));
            c.VideoProcessorSetOutputTargetRect(&self.processor, true, Some(&only));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(view)),
                ..Default::default()
            };
            let hr = c.VideoProcessorBlt(&self.processor, &out, 0, std::slice::from_ref(&stream));
            std::mem::ManuallyDrop::drop(&mut stream.pInputSurface);
            hr.map_err(|e| Error::Driver(format!("VideoProcessorBlt failed: {e}")))
        }
    }

    fn in_view(&mut self, t: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorInputView> {
        if let Some((_, v)) = self.in_views.iter().find(|(k, _)| k == t) {
            return Ok(v.clone());
        }
        let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut v = None;
        unsafe { self.video_device.CreateVideoProcessorInputView(t, &self.enumerator, &d, Some(&mut v)) }
            .map_err(|e| Error::Driver(format!("CreateVideoProcessorInputView failed: {e}")))?;
        let v = v.ok_or_else(|| Error::Driver("no input view".into()))?;
        // Windows takes turns with a few textures. A view keeps its texture, so old ones must go.
        if self.in_views.len() >= 4 {
            self.in_views.remove(0);
        }
        self.in_views.push((t.clone(), v.clone()));
        Ok(v)
    }

    fn out_view(&mut self, t: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView> {
        let key = t.as_raw() as usize;
        if let Some((_, v)) = self.out_views.iter().find(|(k, _)| *k == key) {
            return Ok(v.clone());
        }
        let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut v = None;
        unsafe { self.video_device.CreateVideoProcessorOutputView(t, &self.enumerator, &d, Some(&mut v)) }
            .map_err(|e| Error::Driver(format!("CreateVideoProcessorOutputView failed: {e}")))?;
        let v = v.ok_or_else(|| Error::Driver("no output view".into()))?;
        self.out_views.push((key, v.clone()));
        Ok(v)
    }
}
