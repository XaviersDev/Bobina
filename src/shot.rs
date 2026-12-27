use crate::capture::{display::find_display, make_device, pointer::baked, read_pixels, Screen};
use crate::encoder::Gpu;
use crate::error::{Error, Result};
use std::path::Path;
use std::time::{Duration, Instant};

/// Saves the screen as PNG. Works on any graphics card. Returns the mean brightness times 100.
pub fn take(display: &str, pointer: bool, path: &Path) -> Result<u64> {
    let info = find_display(display)?;
    let (device, context) = make_device(&info)?;
    let dev = Gpu { device, context, luid: info.adapter_luid, vendor: 0 };
    let mut screen = Screen::open(display, &dev, pointer, 0)?;
    let end = Instant::now() + Duration::from_secs(2);
    let mut image = None;
    while image.is_none() {
        screen.grab(&dev, pointer, 50, &mut |i| {
            let t = baked(&dev.device, &dev.context, i, &mut None)?;
            image = Some(read_pixels(&dev.device, &dev.context, &t)?);
            Ok(())
        })?;
        if Instant::now() > end {
            break;
        }
    }
    let (w, h, bgra) = image.ok_or_else(|| Error::Capture("no image".into()))?;
    let (w, h, rgb) = upright(w as usize, h as usize, &bgra, screen.turn);
    let light = rgb.iter().map(|v| *v as u64).sum::<u64>() * 100 / rgb.len().max(1) as u64;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut e = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(path)?), w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_compression(png::Compression::Fast);
    let bad = |e: png::EncodingError| Error::Mux(e.to_string());
    e.write_header().map_err(bad)?.write_image_data(&rgb).map_err(bad)?;
    Ok(light)
}

/// To RGB, turned the way the screen stands.
fn upright(w: usize, h: usize, bgra: &[u8], turn: i32) -> (usize, usize, Vec<u8>) {
    let (ow, oh) = if matches!(turn, 2 | 4) { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(ow * oh * 3);
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match turn {
                2 => (y, h - 1 - x),
                3 => (w - 1 - x, h - 1 - y),
                4 => (w - 1 - y, x),
                _ => (x, y),
            };
            let i = (sy * w + sx) * 4;
            out.extend_from_slice(&[bgra[i + 2], bgra[i + 1], bgra[i]]);
        }
    }
    (ow, oh, out)
}

#[cfg(test)]
mod tests {
    use super::upright;

    #[test]
    fn a_turned_screen_comes_out_upright() {
        // Two by one: a, b
        let src = [1, 1, 1, 0, 2, 2, 2, 0];
        let first = |t| upright(2, 1, &src, t).2.chunks(3).map(|p| p[0]).collect::<Vec<_>>();
        assert_eq!(first(1), [1, 2]);
        assert_eq!(first(2), [1, 2]); // clockwise: a on top
        assert_eq!(upright(2, 1, &src, 2).0, 1);
        assert_eq!(first(3), [2, 1]);
        assert_eq!(first(4), [2, 1]);
    }
}
