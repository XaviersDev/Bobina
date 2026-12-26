//! The last minutes of video. Short ones stay in memory; long ones are spooled to the disk.

use crate::error::Result;
use crate::settings::data_dir;
use crate::storage::Packet;
use std::collections::VecDeque;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Up to this size nothing is written until the replay is saved.
const IN_MEMORY: u64 = 600 << 20;

enum Data {
    Memory(Vec<Arc<Packet>>),
    Disk(PathBuf),
}

impl Drop for Data {
    fn drop(&mut self) {
        if let Data::Disk(p) = self {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Starts with a key frame and holds everything up to the next one.
struct Part {
    data: Mutex<Data>,
    start: u64,
    bytes: u64,
}

pub struct Ring {
    parts: VecDeque<Arc<Part>>,
    open: Vec<Arc<Packet>>,
    length: u64,
    spool: Option<crossbeam_channel::Sender<Arc<Part>>>,
}

/// What was taken out to be saved, up to the time `until`.
pub struct Snapshot {
    parts: Vec<Arc<Part>>,
    until: u64,
}

fn spool_dir() -> PathBuf {
    data_dir().join("replay")
}

/// Parts of a session that did not end properly.
pub fn clean() {
    let _ = std::fs::remove_dir_all(spool_dir());
}

impl Ring {
    pub fn new(sec: u32, mbps: u32) -> Self {
        let size = sec as u64 * (mbps as u64 + 1) * 125_000;
        Self::with_spool(sec, (size > IN_MEMORY).then(spool_dir))
    }

    fn with_spool(sec: u32, dir: Option<PathBuf>) -> Self {
        let spool = dir.and_then(|dir| {
            std::fs::create_dir_all(&dir).ok()?;
            let (tx, rx) = crossbeam_channel::unbounded::<Arc<Part>>();
            std::thread::Builder::new()
                .name("spool".into())
                .spawn(move || {
                    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                    for part in rx {
                        // Already dropped from the ring: nothing left to write.
                        if Arc::strong_count(&part) == 1 {
                            continue;
                        }
                        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let path = dir.join(format!("{}-{n}", std::process::id()));
                        let list = match &*part.data.lock().unwrap() {
                            Data::Memory(v) => v.clone(),
                            Data::Disk(_) => continue,
                        };
                        match write_part(&path, &list) {
                            Ok(()) => *part.data.lock().unwrap() = Data::Disk(path),
                            Err(e) => {
                                tracing::warn!("replay stays in memory: {e}");
                                let _ = std::fs::remove_file(path);
                            }
                        }
                    }
                })
                .ok()?;
            Some(tx)
        });
        Self { parts: VecDeque::new(), open: Vec::new(), length: sec as u64 * 10_000_000, spool }
    }

    pub fn push(&mut self, p: &Arc<Packet>) {
        if p.track == 0 && p.key {
            if let Some(part) = close(std::mem::take(&mut self.open)) {
                if let Some(s) = &self.spool {
                    let _ = s.send(part.clone());
                }
                self.parts.push_back(part);
            }
            // The oldest part goes once the rest alone is long enough.
            while self.parts.get(1).is_some_and(|next| p.pts.saturating_sub(next.start) >= self.length) {
                self.parts.pop_front();
            }
        } else if self.open.is_empty() {
            return; // nothing decodable yet
        }
        self.open.push(p.clone());
    }

    /// Takes everything out, so the next replay starts where this one ends. The next key frame has
    /// to come right after this. Leaves out what is later than `until`, unless nothing would remain.
    pub fn take(&mut self, until: u64) -> Option<Snapshot> {
        let mut parts: Vec<_> = self.parts.drain(..).collect();
        parts.extend(close(std::mem::take(&mut self.open)));
        let start = parts.first()?.start;
        Some(Snapshot { parts, until: if until >= start + 10_000_000 { until } else { u64::MAX } })
    }

    pub fn bytes(&self) -> u64 {
        self.parts.iter().map(|p| p.bytes).sum::<u64>() + self.open.iter().map(|p| p.data.len() as u64).sum::<u64>()
    }
}

fn close(open: Vec<Arc<Packet>>) -> Option<Arc<Part>> {
    let start = open.first()?.pts;
    let bytes = open.iter().map(|p| p.data.len() as u64).sum();
    Some(Arc::new(Part { data: Mutex::new(Data::Memory(open)), start, bytes }))
}

impl Snapshot {
    pub fn each(&self, mut f: impl FnMut(&Packet) -> Result<()>) -> Result<()> {
        let until = self.until;
        let mut f = |p: &Packet| if p.pts <= until { f(p) } else { Ok(()) };
        for part in self.parts.iter().filter(|p| p.start <= until) {
            let data = part.data.lock().unwrap();
            match &*data {
                Data::Memory(v) => {
                    let v = v.clone();
                    drop(data);
                    v.iter().try_for_each(|p| f(p))?;
                }
                // The lock is held, so the file cannot go away; only this part waits for it.
                Data::Disk(p) => read_part(p, &mut f)?,
            }
        }
        Ok(())
    }
}

fn write_part(path: &Path, list: &[Arc<Packet>]) -> std::io::Result<()> {
    let mut v = Vec::with_capacity(list.iter().map(|p| p.data.len() + 14).sum());
    for p in list {
        v.extend_from_slice(&[p.track, p.key as u8]);
        v.extend_from_slice(&p.pts.to_le_bytes());
        v.extend_from_slice(&(p.data.len() as u32).to_le_bytes());
        v.extend_from_slice(&p.data);
    }
    std::fs::File::create(path)?.write_all(&v)
}

fn read_part(path: &Path, f: &mut impl FnMut(&Packet) -> Result<()>) -> Result<()> {
    let mut r = BufReader::with_capacity(1 << 20, std::fs::File::open(path)?);
    let mut h = [0u8; 14];
    while r.read_exact(&mut h).is_ok() {
        let mut data = vec![0; u32::from_le_bytes(h[10..].try_into().unwrap()) as usize];
        r.read_exact(&mut data)?;
        f(&Packet { track: h[0], key: h[1] != 0, pts: u64::from_le_bytes(h[2..10].try_into().unwrap()), data })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(r: &mut Ring, from: u64, sec: u64) {
        for n in from * 10..(from + sec) * 10 {
            let p = Packet { track: 0, key: n % 20 == 0, pts: n * 1_000_000, data: vec![n as u8; 100] };
            r.push(&Arc::new(p));
            r.push(&Arc::new(Packet { track: 1, key: true, pts: n * 1_000_000, data: vec![1] }));
        }
    }

    fn times(s: &Snapshot) -> Vec<u64> {
        let mut v = Vec::new();
        s.each(|p| {
            if p.track == 0 {
                assert_eq!(p.data, vec![(p.pts / 1_000_000) as u8; 100]);
                v.push(p.pts / 1_000_000);
            }
            Ok(())
        })
        .unwrap();
        v
    }

    #[test]
    fn keeps_the_length_and_starts_with_a_key_frame() {
        let mut r = Ring::with_spool(30, None);
        assert!(r.take(u64::MAX).is_none());
        feed(&mut r, 0, 100);
        let t = times(&r.take(u64::MAX).unwrap());
        assert_eq!(t[0] % 20, 0);
        assert_eq!(*t.last().unwrap(), 999);
        assert!((300..=340).contains(&t.len()), "{}", t.len());
        assert!(t.windows(2).all(|w| w[1] == w[0] + 1));
    }

    #[test]
    fn a_snapshot_on_disk_survives_the_ring() {
        let dir = std::env::temp_dir().join(format!("bobina-ring-{}", std::process::id()));
        let mut r = Ring::with_spool(30, Some(dir.clone()));
        feed(&mut r, 0, 40);
        let s = r.take(u64::MAX).unwrap();
        for _ in 0..200 {
            if std::fs::read_dir(&dir).unwrap().count() >= 14 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let before = times(&s);
        feed(&mut r, 40, 100);
        drop(r);
        assert_eq!(times(&s), before);
        drop(s);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_save_holds_only_what_is_new() {
        let mut r = Ring::with_spool(30, None);
        feed(&mut r, 0, 20);
        assert_eq!(times(&r.take(u64::MAX).unwrap()).len(), 200);
        assert!(r.take(u64::MAX).is_none());
        feed(&mut r, 20, 10);
        let t = times(&r.take(u64::MAX).unwrap());
        assert_eq!((t[0], t.len()), (200, 100));
    }

    #[test]
    fn the_end_can_be_cut_off() {
        let mut r = Ring::with_spool(30, None);
        feed(&mut r, 0, 10);
        assert_eq!(times(&r.take(80_000_000).unwrap()).last(), Some(&80));
        feed(&mut r, 20, 10);
        // The cut lies before the start: everything stays.
        assert_eq!(times(&r.take(80_000_000).unwrap()).len(), 100);
    }
}
