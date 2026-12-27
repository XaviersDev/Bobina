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
pub fn load(card: &Card) -> ([u64; 2], u64) {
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

fn saved(c: &crate::edit::kitchen::Cook, o: crate::edit::kitchen::Order, to: PathBuf) -> (crate::error::Result<PathBuf>, Duration) {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let from = Instant::now();
    c.save(o, to, Default::default(), Box::new(move |r| drop(tx.send(r))));
    (rx.recv().unwrap_or(Err(crate::error::Error::Stopped)), from.elapsed())
}

/// Cuts a film in several ways into a folder and says how long it took: `--check-cut film folder`.
pub fn cut(args: &[String]) -> i32 {
    use crate::edit::{kitchen::*, look::*, source::Source, write::*};
    let (Some(film), Some(to)) = (args.first(), args.get(1).map(PathBuf::from)) else { return 1 };
    let _ = std::fs::create_dir_all(&to);
    if let Ok(f) = std::fs::File::create(to.join("cut.log")) {
        let _ = tracing_subscriber::fmt().with_writer(std::sync::Mutex::new(f)).with_ansi(false).with_max_level(tracing::Level::DEBUG).try_init();
    }
    let mut out = String::new();
    let mut run = || -> crate::error::Result<()> {
        let t = Instant::now();
        let s = Source::open(std::path::Path::new(film))?;
        let _ = writeln!(out, "opened in {:?}: {} {}x{} {} fps, {} frames, mixed {}, sound {}", t.elapsed(), s.codec.label(), s.w, s.h, s.fps(), s.frames(), s.mixed(), s.sound.len());
        let at = |sec: f64| s.frame_at(sec);
        let n = s.frames();
        let long = s.seconds(n);
        let p = |a: usize, b: usize| Piece { frames: a..b, ..Default::default() };
        let mark = Mark { what: What::Shape(Shape::Frame), time: 0.6..0.9, x: 0.3, y: 0.3, size: 0.2, ink: 2, turn: 20.0, wide: 1.5, ..Default::default() };
        let side = (s.w, s.h);
        let high = ((s.h * 9 / 16) & !1, s.h & !1);
        let wide = |mut p: Piece| {
            p.place.zoom = Place::full(side, high);
            p
        };
        let jobs = [
            ("cut 3 s", vec![p(at(1.35), at(3.42))], false, side),
            ("two pieces", vec![p(at(0.35), at(1.8)), p(at(long / 2.0 + 0.4), at(long / 2.0 + 1.6))], false, side),
            ("drawn", vec![p(at(1.35), at(3.42))], true, side),
            ("all but the start", vec![p(at(0.55), n)], false, side),
            ("upright", vec![wide(p(0, n))], true, high),
        ];
        let films = vec![Arc::new(s)];
        for (name, pieces, drawn, side) in jobs {
            let c = Cook::default();
            let o = Order { films: films.clone(), pieces: pieces.clone(), marks: if drawn { vec![mark.clone()] } else { vec![] }, side, card: String::new() };
            let file = to.join(format!("{name}.mp4"));
            let (r, took) = saved(&c, o.clone(), file.clone());
            let _ = writeln!(out, "{name}: {r:?} in {took:?}, {} KB, {pieces:?}", std::fs::metadata(&file).map_or(0, |m| m.len()) >> 10);
            let (r, took) = saved(&c, o, to.join(format!("{name} again.mp4")));
            let same = std::fs::read(&file).ok() == std::fs::read(to.join(format!("{name} again.mp4"))).ok();
            let _ = writeln!(out, "  again: {} in {took:?}, the same: {same}", r.is_ok());
            c.close();
        }
        Ok(())
    };
    let r = run();
    let _ = writeln!(out, "{r:?}");
    let _ = std::fs::write(to.join("cut.txt"), out);
    r.is_err() as i32
}

/// Goes through the page for cutting without a window and leaves pictures of it: `--check-desk folder film film..`.
pub fn desk(args: &[String]) -> i32 {
    use crate::edit::{self, desk::*, kitchen::Cook, look, source::Source};
    use crate::gfx::{Canvas, Fonts, RED};
    use windows::Win32::Foundation::HWND;
    let Some(to) = args.first().map(PathBuf::from) else { return 1 };
    let _ = std::fs::create_dir_all(&to);
    if let Ok(f) = std::fs::File::create(to.join("desk.log")) {
        let _ = tracing_subscriber::fmt().with_writer(std::sync::Mutex::new(f)).with_ansi(false).with_max_level(tracing::Level::DEBUG).try_init();
    }
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    let mut out = String::new();
    let mut run = || -> crate::error::Result<()> {
        let t = crate::text::pick("ru");
        let open = |n: usize| Source::open(std::path::Path::new(&args[n]));
        let from = Instant::now();
        let mut d = Desk::new("test".into(), open(1)?);
        let _ = writeln!(out, "read in {:?}", from.elapsed());
        d.k = 1.25;
        let card = cards().into_iter().next();
        let memory = || card.as_ref().map_or(0, |c| load(c).0[0]);
        let _ = writeln!(out, "video memory at first: {} MB", memory());
        d.screen = Some(edit::play::Screen::new(HWND::default(), 0x8000));
        let mut fonts = Fonts::default();
        let mut shot = |d: &mut Desk, name: &str| {
            let (w, h) = d.side();
            let mut p = tiny_skia::Pixmap::new((w * 1.25) as u32, (h * 1.25) as u32).unwrap();
            let t0 = Instant::now();
            d.draw(&mut Canvas::new(&mut p, &mut fonts, 1.25), t, RED);
            let took = t0.elapsed();
            if !name.is_empty() {
                let _ = p.save_png(to.join(format!("{name}.png")));
            }
            took
        };
        let still = |d: &mut Desk, out: &mut String, what: &str| {
            let t0 = Instant::now();
            while !d.there() && t0.elapsed().as_secs() < 5 {
                if let Err(e) = d.tick() {
                    let _ = writeln!(out, "FAIL player {e:x}");
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = d.tick();
            let _ = writeln!(out, "{what}: picture {} after {:?}", d.picture.is_some(), t0.elapsed());
        };
        let from = Instant::now();
        d.jump(0.0);
        let _ = writeln!(out, "the window waited {:?}", from.elapsed());
        still(&mut d, &mut out, "opened");
        let from = Instant::now();
        let (src, size) = (d.films[0].src.clone(), d.still_size(0));
        let mut n = 0;
        edit::play::stills(&src, size, &Default::default(), |f, p| {
            d.put_still(0, f, p);
            n += 1;
        })?;
        let _ = writeln!(out, "{n} small pictures in {:?}", from.elapsed());
        let len = d.len();
        for at in [0.5, 0.51, 0.15, 0.9] {
            d.jump(at * len);
            still(&mut d, &mut out, &format!("jump to {:.2}", at * len));
        }
        // Take a part out and look at how it goes over the gap while it plays.
        d.jump(5.0);
        d.key(0x53, false, false, t);
        d.jump(len / 2.0);
        d.key(0x53, false, false, t);
        d.pick = Pick::Piece(1);
        d.key(0x2E, false, false, t);
        d.jump(3.5);
        still(&mut d, &mut out, "before the cut");
        d.play(true);
        let t0 = Instant::now();
        let (mut last, mut worst, mut count, mut draw) = (Instant::now(), Duration::ZERO, 0, Duration::ZERO);
        while t0.elapsed().as_millis() < 3000 {
            if d.tick().unwrap_or(false) {
                worst = worst.max(last.elapsed());
                last = Instant::now();
                count += 1;
                draw = draw.max(shot(&mut d, ""));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = writeln!(out, "played 3 s over a cut: {count} pictures, longest wait {worst:?}, longest drawing {draw:?}, now at {:.2}", d.at);
        d.play(false);
        still(&mut d, &mut out, "stopped");
        let _ = writeln!(out, "drawn in {:?}", shot(&mut d, "1 cut"));
        let cook = Cook::default();
        for n in 2..args.len() {
            let from = Instant::now();
            if edit::is_picture(std::path::Path::new(&args[n])) {
                d.add_picture(look::picture(std::path::Path::new(&args[n]))?);
            } else {
                d.add_film(open(n)?);
            }
            let _ = writeln!(out, "added in {:?}", from.elapsed());
            still(&mut d, &mut out, &args[n]);
        }
        let _ = writeln!(out, "drawn in {:?}", shot(&mut d, "2 all"));
        d.resize(1536.0, 824.0);
        still(&mut d, &mut out, "larger");
        std::thread::sleep(Duration::from_millis(300));
        let _ = d.tick();
        let _ = writeln!(out, "drawn in {:?}", shot(&mut d, "3 whole screen"));
        let len = d.len();
        let (r, took) = saved(&cook, d.order(""), to.join("at once.mp4"));
        let _ = writeln!(out, "written at once: {r:?} in {took:?}, {len:.2} s of film");
        let (r, took) = saved(&cook, d.order(""), to.join("ready.mp4"));
        let _ = writeln!(out, "when all is ready: {} in {took:?}", r.is_ok());
        d.jump(1.0);
        d.key(0x53, false, false, t);
        d.key(0x51, false, false, t);
        d.jump(2.0);
        let (r, took) = saved(&cook, d.order(""), to.join("changed.mp4"));
        let _ = writeln!(out, "after one more cut: {} in {took:?}", r.is_ok());
        d.jump(3.0);
        still(&mut d, &mut out, "at last");
        let _ = writeln!(out, "video memory of the open page: {} MB", memory());
        d.sleep();
        cook.rest();
        std::thread::sleep(Duration::from_millis(1500));
        let _ = writeln!(out, "video memory once it sleeps: {} MB", memory());
        d.screen = Some(edit::play::Screen::new(HWND::default(), 0x8000));
        d.jump(4.0);
        still(&mut d, &mut out, "awake again");
        cook.close();
        d.rest();
        std::thread::sleep(Duration::from_millis(1000));
        let _ = writeln!(out, "video memory in the end: {} MB", memory());
        Ok(())
    };
    let r = run();
    let _ = writeln!(out, "{r:?}");
    let _ = std::fs::write(to.join("desk.txt"), out);
    r.is_err() as i32
}

/// Records a few seconds in every codec and cuts them: `--check-own folder`.
pub fn own(args: &[String]) -> i32 {
    let Some(to) = args.first().map(PathBuf::from) else { return 1 };
    let mut bad = 0;
    for codec in Codec::ALL {
        let file = to.join(format!("{}.mp4", codec.label()));
        let _ = std::fs::create_dir_all(&to);
        let c = Arc::new(Controls::default());
        c.sound.store(100, Ordering::Relaxed);
        let (tx, rx) = crossbeam_channel::unbounded();
        let cfg = Settings { codec, format: Format::Mp4, fps: 90, mbps: 80, ..Default::default() };
        let Ok(engine) = Engine::start(cfg, c, Arc::new(move |e| drop(tx.send(e)))) else { continue };
        engine.send(Cmd::Record(file.clone()));
        std::thread::sleep(Duration::from_secs(5));
        engine.send(Cmd::Stop);
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(5)) {
            if !matches!(e, Event::Started) {
                break;
            }
        }
        engine.finish();
        bad += cut(&[file.to_string_lossy().into_owned(), to.join(codec.label()).to_string_lossy().into_owned()]);
    }
    bad
}

/// How the card is to treat this program: as any other, or ahead of the game. Tells what Windows said to it.
fn ahead(device: &windows::Win32::Graphics::Direct3D11::ID3D11Device, on: bool) -> String {
    use windows::core::Interface;
    use windows::Wdk::Graphics::Direct3D::*;
    use windows::Win32::Graphics::Dxgi::IDXGIDevice;
    use windows::Win32::System::Threading::GetCurrentProcess;
    unsafe {
        let class = if on { D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH } else { D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL };
        let a = D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), class);
        let b = device.cast::<IDXGIDevice>().and_then(|d| d.SetGPUThreadPriority(if on { 7 } else { 0 }));
        format!("class {:08x} thread {:08x}", a.0, b.map_or_else(|e| e.code().0, |_| 0))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Work {
    /// No capture at all.
    None,
    /// Images are fetched and given back, the card does nothing with them.
    Fetch,
    /// Like a recording.
    All,
}

/// Measures beside a running game what each part of the way to the video does to it: `--check-way report.txt`.
pub fn way(args: &[String]) -> i32 {
    use crate::capture::display::find_display;
    use crate::capture::guard::{front, Through};
    use crate::capture::Screen;
    use crate::encoder::{Encoder, EncoderConfig};
    use crate::stats::Stats;
    use windows::Win32::System::SystemInformation::GetSystemTime;
    const FPS: u32 = 60;
    let Some(report) = args.first().map(PathBuf::from) else { return 1 };
    let mut out = String::new();
    let mut say = |s: String| {
        let t = unsafe { GetSystemTime() };
        let _ = writeln!(out, "{:02}:{:02}:{:02} {s}", t.wHour, t.wMinute, t.wSecond);
        let _ = std::fs::write(&report, &out);
    };
    let Some(mut stats) = Stats::new() else { return 1 };
    // Until something draws fast in front, for two seconds without a break.
    let (mut calm, begin) = (0, Instant::now());
    while calm < 4 {
        std::thread::sleep(Duration::from_millis(500));
        calm = if stats.pace().is_some_and(|p| p > 25.0) { calm + 1 } else { 0 };
        if begin.elapsed().as_secs() > 300 {
            say("no game".into());
            return 1;
        }
    }
    let game = front();
    use Work::*;
    let list: [(&str, bool, i32, Work, bool); 9] = [
        ("compositor alone        ", true, 0, None, false),
        ("compositor, dup, fetched", true, 0, Fetch, false),
        ("compositor, dup, all    ", true, 0, All, false),
        ("compositor, dup, all, ahead", true, 0, All, true),
        ("compositor, wgc 1, all  ", true, 1, All, false),
        ("compositor, wgc 3, all  ", true, 3, All, false),
        ("compositor, wgc 3, all, ahead", true, 3, All, true),
        ("own way, dup, all       ", false, 0, All, false),
        ("nothing                 ", false, 0, None, false),
    ];
    say("begins".into());
    let first = [("nothing                 ", false, 0, None, false)];
    for (name, through, images, work, high) in first.into_iter().chain(list).chain(list) {
        while front() != game {
            std::thread::sleep(Duration::from_millis(300));
            if begin.elapsed().as_secs() > 900 {
                return 1;
            }
        }
        let mut run = || -> crate::error::Result<String> {
            let gpu = open_gpu("", find_display("")?.adapter_luid)?;
            let told = ahead(&gpu.device, high);
            let _t = if through { Through::new() } else { Option::None };
            let mut screen = if work == None { Option::None } else { Some(Screen::forced(&gpu, FPS, images)?) };
            let mut enc = match (&screen, work) {
                (Some(s), All) => Some(Encoder::new(
                    &gpu,
                    EncoderConfig { codec: Codec::H264, input_width: s.w, input_height: s.h, turn: s.turn, width: s.w, height: s.h, fps: FPS, mbps: 50, kept: Option::None },
                )?),
                _ => Option::None,
            };
            let settle = Instant::now() + Duration::from_secs(2);
            let end = settle + Duration::from_secs(10);
            let step = Duration::from_micros(1_000_000 / FPS as u64);
            let (mut next, mut ready) = (Instant::now(), Vec::new());
            let (mut news, mut frames, mut grabs, mut codes, mut paces) = (0u32, 0u32, Vec::new(), Vec::new(), Vec::new());
            let (mut asked, mut n, mut left) = (Instant::now(), 0u64, false);
            stats.pace();
            while Instant::now() < end {
                next += step;
                match next.checked_duration_since(Instant::now()) {
                    Some(d) => std::thread::sleep(d),
                    Option::None => next = Instant::now(),
                }
                left |= front() != game;
                let count = Instant::now() >= settle;
                if let Some(s) = &mut screen {
                    let t = Instant::now();
                    let new = s.grab(&gpu, false, 0, &mut |i| match &mut enc {
                        Some(e) => e.load(i, &mut ready),
                        Option::None => Ok(()),
                    })?;
                    let a = t.elapsed();
                    if let (Some(e), true) = (&mut enc, new || n > 0) {
                        e.encode(n * 10_000_000 / FPS as u64, n % 60 == 0, &mut ready)?;
                        n += 1;
                    }
                    ready.clear();
                    if count {
                        news += new as u32;
                        frames += 1;
                        grabs.push(a.as_secs_f32() * 1000.0);
                        codes.push((t.elapsed() - a).as_secs_f32() * 1000.0);
                    }
                }
                if asked.elapsed().as_millis() >= 1000 {
                    asked = Instant::now();
                    if let (Some(p), true) = (stats.pace(), count) {
                        paces.push(p);
                    }
                }
            }
            let of = |v: &mut Vec<f32>| {
                v.sort_by(f32::total_cmp);
                let at = |k: usize| v.get(v.len() * k / 100).copied().unwrap_or(0.0);
                format!("{:.1} {:.1} {:.1}", at(50), at(95), at(99))
            };
            let shown = paces.iter().sum::<f32>() / paces.len().max(1) as f32;
            let r = stats.read();
            Ok(format!(
                "shown {shown:5.1} new {:4.1} of {:4.1} grab ms {} encode ms {} card {} % memory {} MB {told}{}",
                news as f32 / 10.0, frames as f32 / 10.0, of(&mut grabs), of(&mut codes), r.gpu, r.video.0 >> 20, if left { " LEFT" } else { "" }
            ))
        };
        let r = run().unwrap_or_else(|e| format!("FAIL {e}"));
        say(format!("{name} {r}"));
        // The game comes to itself.
        std::thread::sleep(Duration::from_secs(1));
    }
    say("done".into());
    unsafe {
        let _ = windows::Win32::System::Diagnostics::Debug::MessageBeep(windows::Win32::UI::WindowsAndMessaging::MB_OK);
    }
    0
}
