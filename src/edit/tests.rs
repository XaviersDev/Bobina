//! With BOBINA_FILMS set to a folder with films, cuts them and writes the results into its folder "out".

use super::source::Source;
use super::write::{write, Film, Piece, Progress};
use std::path::PathBuf;

#[test]
fn real_films() {
    let Some(d) = std::env::var_os("BOBINA_FILMS").filter(|d| !d.is_empty()).map(PathBuf::from) else { return };
    let to = d.join("out");
    std::fs::create_dir_all(&to).unwrap();
    for f in std::fs::read_dir(&d).unwrap().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "mp4")) {
        let s = Source::open(&f).unwrap();
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        println!("{name}: {} frames, {} fps, {}x{}, mixed {}, sound {}", s.frames(), s.fps(), s.w, s.h, s.mixed(), s.sound.len());
        // From one whole picture to somewhere, twice, so that nothing has to be made anew.
        let keys: Vec<usize> = (0..s.frames()).filter(|n| s.video.samples[s.shown[*n] as usize].key).collect();
        let n = s.frames();
        let films = [std::sync::Arc::new(s)];
        let all = [Piece { src: 0, frames: 0..n, ..Default::default() }];
        let cut = [Piece { src: 0, frames: keys[2]..keys[4], ..Default::default() }, Piece { src: 0, frames: keys[1]..keys[2], ..Default::default() }];
        for (kind, pieces) in [("all", &all[..]), ("cut", &cut[..])] {
            let r = write(&Film { films: &films, pieces, drawn: &[], side: (films[0].w, films[0].h) }, &to.join(format!("{name} {kind}.mp4")), None, &Progress::default());
            println!("{name} {kind}: {pieces:?} {r:?}");
        }
    }
}
