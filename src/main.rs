#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod capture;
mod check;
mod clock;
mod encoder;
mod edit;
mod engine;
mod error;
mod files;
mod game;
mod gfx;
mod keys;
mod owner;
mod replay;
mod settings;
mod setup;
mod shell;
mod shot;
mod stats;
mod storage;
mod text;
mod update;
mod view;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, LPARAM, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

fn log() {
    let dir = settings::data_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(f) = std::fs::File::create(dir.join("bobina.log")) {
        let _ = tracing_subscriber::fmt()
            .with_writer(std::sync::Mutex::new(f))
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .try_init();
    }
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        tracing::error!("{p}");
        old(p);
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--check") {
        std::process::exit(check::run(args.get(1).map(Into::into)));
    }
    if args.first().is_some_and(|a| a == "--check-cut") {
        std::process::exit(check::cut(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "--check-own") {
        std::process::exit(check::own(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "--check-desk") {
        std::process::exit(check::desk(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "--check-way") {
        std::process::exit(check::way(&args[1..]));
    }
    if args.first().is_some_and(|a| a == "--quit") {
        setup::quit();
        return;
    }
    if args.first().is_some_and(|a| a == "--uninstall") {
        return setup::uninstall();
    }
    let gone = args.get(1).filter(|_| args[0] == "--remove").map(Into::into);
    let name = std::env::current_exe().ok().and_then(|e| Some(e.file_stem()?.to_string_lossy().to_lowercase()));
    if gone.is_some() || args.is_empty() && name.is_some_and(|n| n.contains("setup")) {
        if let Err(e) = setup::run(gone) {
            eprintln!("{e}");
        }
        return;
    }
    // Held until the process ends.
    let one = unsafe { CreateMutexW(None, true, w!("Local\\Bobina")) };
    let mut taken = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if let (true, true, Ok(m)) = (taken, args.iter().any(|a| a == "--updated"), &one) {
        // The old version is about to leave.
        taken = !matches!(unsafe { WaitForSingleObject(*m, 20_000) }, WAIT_OBJECT_0 | WAIT_ABANDONED);
    }
    if taken {
        unsafe {
            if let Ok(h) = FindWindowW(app::CLASS, None) {
                let _ = PostMessageW(h, app::WM_SHOW, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    log();
    update::clean();
    setup::refresh();
    tracing::info!("Bobina {}", env!("CARGO_PKG_VERSION"));
    let has = |s: &str| args.iter().any(|a| a == s);
    let show = if has("--tray") { 0 } else if has("--behind") { 1 } else { 2 };
    // A version that was just put in place does not look for the next one to do the same.
    if let Err(e) = app::run(show, !has("--updated")) {
        tracing::error!("{e}");
    }
    capture::guard::quit();
}
