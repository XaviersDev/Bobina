//! `bobina --check report.txt` records for a few seconds on this computer and says what came out.

use crate::audio::Controls;
use crate::encoder::{cards, open_gpu, Card, NVIDIA};
use crate::engine::{Cmd, Engine, Event};
use crate::settings::{Codec, Format, Settings};
use crate::storage::verify::{seek_points, verify_media_file};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Memory of this process in MB, on the card and beside it, and processor time in ms.
fn load(card: &Card) -> ([u64; 2], u64) {
    use windows::core::Interface;
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let (mut a, mut b, mut kernel, mut user) = Default::default();
    let ms = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) / 10_000;
    let mut m = [0; 2];
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user);
        if let Ok(ad) = card.adapter.cast::<IDXGIAdapter3>() {
            for (m, group) in m.iter_mut().zip([DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL]) {
                let mut i = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                let _ = ad.QueryVideoMemoryInfo(0, group, &mut i);
                *m = i.CurrentUsage >> 20;
            }
        }
    }
    (m, ms(kernel) + ms(user))
}

/// Draws an HDR image with known colours and returns what comes out for ordinary grey, white and a lamp.
fn tone(card: &Card) -> crate::error::Result<[u8; 3]> {
    use crate::capture::{read_pixels, tone::Tone};
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = open_gpu(&card.name, card.luid)?;
    let half = |v: f32| -> u16 {
        // Only for the few plain numbers used here.
        let b = v.to_bits();
        (((b >> 23 & 255) as i32 - 112) as u16) << 10 | (b >> 13 & 1023) as u16
    };
    let white = 200.0f32;
    let px: Vec<u16> = [0.2159, 1.0, 5.0].iter().flat_map(|v| [half(v * white / 80.0), half(v * white / 80.0), half(v * white / 80.0), half(1.0)]).collect();
    let mut d = D3D11_TEXTURE2D_DESC {
        Width: 3,
        Height: 1,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA { pSysMem: px.as_ptr() as _, SysMemPitch: 24, SysMemSlicePitch: 0 };
    let (mut src, mut dst) = (None, None);
    unsafe {
        gpu.device.CreateTexture2D(&d, Some(&init), Some(&mut src))?;
        d.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
        d.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        gpu.device.CreateTexture2D(&d, None, Some(&mut dst))?;
    }
    let (src, dst) = (src.unwrap(), dst.unwrap());
    Tone::new(&gpu.device, &gpu.context, &dst, white)?.draw(&src)?;
    let (_, _, p) = read_pixels(&gpu.device, &gpu.context, &dst)?;
    Ok([p[0], p[4], p[8]])
}

pub fn run(report: Option<PathBuf>) -> i32 {
    let dir = std::env::temp_dir().join(format!("bobina-check-{}", std::process::id()));
    let report = report.unwrap_or_else(|| PathBuf::from("check.txt"));
    let mut out = String::new();
    let mut bad = 0;
    let mut line = |ok: bool, s: String| {
        let _ = writeln!(out, "{} {s}", if ok { "ok  " } else { "FAIL" });
        bad += !ok as i32;
        let _ = std::fs::write(&report, &out);
    };
    let sub = std::fs::File::create(report.with_extension("log"));
    if let Ok(f) = sub {
        let _ = tracing_subscriber::fmt().with_writer(std::sync::Mutex::new(f)).with_ansi(false).with_max_level(tracing::Level::DEBUG).try_init();
    }

    let mut jobs = Vec::new();
    for card in cards() {
        match tone(&card) {
            // 0.2159 of white is the middle grey 128.
            Ok(t) => line(t[0].abs_diff(128) < 3 && t[1] > 240 && t[2] > t[1], format!("{}: hdr {t:?}", card.name)),
            Err(e) => line(false, format!("{}: hdr {e}", card.name)),
        }
        jobs.push((card.clone(), Codec::H264, Format::Mp4, 0, false, 60, 40));
        jobs.push((card.clone(), Codec::Hevc, Format::Mkv, 720, true, 60, 40));
        jobs.push((card.clone(), Codec::Av1, Format::Mp4, 0, false, 60, 40));
        if card.vendor == NVIDIA {
            jobs.push((card, Codec::H264, Format::Mp4, 0, false, 240, 150));
        }
    }
    for (card, codec, format, size, separate, fps, mbps) in jobs {
        let name = format!("{} {} {} {size} {fps} fps {mbps} Mbps", card.name, codec.label(), format.label());
        let cfg = Settings { codec, format, size, separate, fps, mbps, gpu: card.name.clone(), folder: dir.clone(), ..Default::default() };
        let c = Arc::new(Controls::default());
        c.sound.store(100, Ordering::Relaxed);
        let (tx, rx) = crossbeam_channel::unbounded();
        let notify = Arc::new(move |e| {
            let _ = tx.send(e);
        });
        let engine = match Engine::start(cfg, c, notify) {
            Ok(e) => e,
            Err(e) => {
                line(false, format!("{name}: {e}"));
                continue;
            }
        };
        engine.send(Cmd::Replay(Some(30)));
        let file = dir.join(format!("{:x} {} {fps}.{}", card.vendor, codec.label(), format.ext()));
        let begin = Instant::now();
        engine.send(Cmd::Record(file.clone()));
        std::thread::sleep(Duration::from_secs(1));
        let (_, cpu) = load(&card);
        std::thread::sleep(Duration::from_secs(3));
        let ([memory, beside], after) = load(&card);
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
        line(true, format!("{name}: video memory {memory} MB and {beside} MB of ordinary, processor {:.2} %", (after - cpu) as f64 / 30.0 / cores as f64));
        let again = dir.join(format!("replay {:x} {} {fps}.{}", card.vendor, codec.label(), format.ext()));
        engine.send(Cmd::Save(again.clone(), Duration::ZERO));
        std::thread::sleep(Duration::from_millis(500));
        engine.send(Cmd::Stop);
        let mut left = 3;
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(8)) {
            match e {
                Event::Started => line(true, format!("{name}: started {:?} ago", begin.elapsed())),
                Event::Stopped(Ok(p)) | Event::Saved(Ok(p)) => match verify_media_file(&p) {
                    Ok(v) => {
                        let len = std::fs::metadata(&p).map_or(0, |m| m.len());
                        // Four and a half seconds with one a second.
                        let points = seek_points(&p);
                        let ok = v.samples_read > 3 && v.audio_samples_read > 3 && points.is_none_or(|n| n >= 4);
                        line(ok, format!("{name}: {}x{} picture {} sound {} seek {points:?} {} KB {}", v.width, v.height, v.samples_read, v.audio_samples_read, len >> 10, p.file_name().unwrap().to_string_lossy()));
                    }
                    // Windows may lack a decoder or a reader for the container; the file itself exists.
                    Err(e) => line(false, format!("{name}: {e}")),
                },
                Event::Stopped(Err(e)) | Event::Saved(Err(e)) => line(false, format!("{name}: {e}")),
                Event::Shot(_) => {}
                Event::Failed(e) => {
                    // An older card may do without a codec.
                    line(matches!(e, crate::error::Error::CodecUnsupported(_)), format!("{name}: {e}"));
                    break;
                }
            }
            left -= 1;
            if left == 0 {
                break;
            }
        }
        engine.finish();
    }
    let p = dir.join("shot.png");
    match crate::shot::take("", true, &p) {
        Ok(l) => line(l > 0, format!("screenshot {} KB light {l}", std::fs::metadata(&p).map_or(0, |m| m.len()) >> 10)),
        Err(e) => line(false, format!("screenshot: {e}")),
    }
    let _ = std::fs::remove_dir_all(dir);
    bad
}

/// Cuts a film in several ways into a folder and says how long it took: `--check-cut film folder`.
pub fn cut(args: &[String]) -> i32 {
    use crate::edit::{render::*, source::Source, write::*};
    let (Some(film), Some(to)) = (args.first(), args.get(1).map(PathBuf::from)) else { return 1 };
    let _ = std::fs::create_dir_all(&to);
    if let Ok(f) = std::fs::File::create(to.join("cut.log")) {
        let _ = tracing_subscriber::fmt().with_writer(std::sync::Mutex::new(f)).with_ansi(false).with_max_level(tracing::Level::DEBUG).try_init();
    }
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let mut out = String::new();
    let mut run = || -> crate::error::Result<()> {
        let t = Instant::now();
        let s = Source::open(std::path::Path::new(film))?;
        let _ = writeln!(out, "opened in {:?}: {} {}x{} {} fps, {} frames, mixed {}, sound {}", t.elapsed(), s.codec.label(), s.w, s.h, s.fps(), s.frames(), s.mixed(), s.sound.len());
        let at = |sec: f64| s.frame_at(sec);
        let n = s.frames();
        let long = s.seconds(n);
        let p = |a: usize, b: usize| Piece { src: 0, frames: a..b };
        let mut pix = tiny_skia::Pixmap::new(400, 120).unwrap();
        pix.fill(tiny_skia::Color::from_rgba8(255, 22, 34, 128));
        let sheets = [Sheet { time: 1.3..1.9, x: 200, y: 100, pix }];
        let jobs = [
            ("cut 3 s", vec![p(at(5.35), at(8.42))], false),
            ("two pieces", vec![p(at(5.35), at(6.8)), p(at(long / 2.0 + 0.4), at(long / 2.0 + 2.1))], false),
            ("drawn", vec![p(at(5.35), at(8.42))], true),
            ("all but the start", vec![p(at(1.5), n)], false),
        ];
        let films = [s];
        for (name, pieces, drawn) in jobs {
            let t = Instant::now();
            let sheets = if drawn { &sheets[..] } else { &[] };
            let mut m = Maker::new("", &films[0], sheets)?;
            let ready = t.elapsed();
            let over: Vec<_> = sheets.iter().map(|s| s.time.clone()).collect();
            let file = to.join(format!("{name}.mp4"));
            let r = write(&films, &pieces, &over, &file, Some(&mut m), &Progress::default());
            let _ = writeln!(out, "{name}: {r:?} in {:?}, encoder ready in {ready:?}, {} KB, {pieces:?}", t.elapsed(), std::fs::metadata(&file).map_or(0, |m| m.len()) >> 10);
        }
        Ok(())
    };
    let r = run();
    let _ = writeln!(out, "{r:?}");
    let _ = std::fs::write(to.join("cut.txt"), out);
    r.is_err() as i32
}
