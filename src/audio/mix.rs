//! Puts the sound of several devices on one timeline.

use std::collections::VecDeque;

pub const RATE: u64 = 48_000;
/// Samples in one AAC frame.
pub const FRAME: usize = 1024;

/// 5 ms: closer than that, a block simply continues the previous one.
const NEAR: i64 = 240;
/// 100 ms: further than that, the device really paused or jumped.
const FAR: i64 = 4800;

pub fn samples(ticks: u64) -> i64 {
    (ticks as u128 * RATE as u128 / 10_000_000) as i64
}

pub fn ticks(samples: i64) -> u64 {
    (samples.max(0) as u128 * 10_000_000 / RATE as u128) as u64
}

/// The queued sound of one device, positioned by sample number.
#[derive(Default)]
pub struct Lane {
    q: VecDeque<[i16; 2]>,
    /// Number of the sample that follows the last queued one.
    tail: Option<i64>,
}

impl Lane {
    pub fn put(&mut self, at: i64, block: &[[i16; 2]]) {
        if block.is_empty() {
            return;
        }
        let tail = *self.tail.get_or_insert(at);
        let off = at - tail;
        let mut block = block;
        if off.abs() > FAR {
            if off > 0 {
                if off <= RATE as i64 {
                    self.q.extend(std::iter::repeat_n([0; 2], off as usize));
                } else {
                    self.q.clear(); // played long ago
                }
            } else {
                let cut = (-off) as usize;
                if cut >= block.len() {
                    return;
                }
                block = &block[cut..];
            }
            self.tail = Some(at.max(tail));
        } else if off > NEAR {
            // The device clock runs a little slow or fast: one sample per block is not audible.
            self.q.push_back(block[0]);
            self.tail = Some(tail + 1);
        } else if off < -NEAR {
            block = &block[1..];
        }
        self.q.extend(block);
        self.tail = self.tail.map(|t| t + block.len() as i64);
    }

    /// Adds `out.len()` samples from number `at` on. What has not arrived counts as silence.
    pub fn take(&mut self, at: i64, out: &mut [[i32; 2]]) {
        let Some(tail) = self.tail else { return };
        let head = tail - self.q.len() as i64;
        let late = (at - head).clamp(0, self.q.len() as i64) as usize;
        self.q.drain(..late);
        let head = tail - self.q.len() as i64;
        let from = (head - at).max(0);
        if from >= out.len() as i64 {
            return;
        }
        let out = &mut out[from as usize..];
        let n = out.len().min(self.q.len());
        for (o, s) in out.iter_mut().zip(self.q.drain(..n)) {
            o[0] += s[0] as i32;
            o[1] += s[1] as i32;
        }
    }
}

pub fn to_bytes(mix: &[[i32; 2]]) -> Vec<u8> {
    let mut v = Vec::with_capacity(mix.len() * 4);
    for s in mix {
        for c in s {
            v.extend_from_slice(&(*c).clamp(-32768, 32767).to_le_bytes()[..2]);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(from: i64, n: usize) -> Vec<[i16; 2]> {
        (0..n as i64).map(|i| [((from + i) % 30_000) as i16 + 1, 0]).collect()
    }

    fn read(l: &mut Lane, at: i64, n: usize) -> Vec<i32> {
        let mut o = vec![[0; 2]; n];
        l.take(at, &mut o);
        o.iter().map(|s| s[0]).collect()
    }

    #[test]
    fn jitter_leaves_no_holes() {
        let mut l = Lane::default();
        let mut got = Vec::new();
        for n in 0..400i64 {
            // Time stamps wander by up to 3 ms, the samples are continuous.
            let wobble = (n * 7919 % 289) - 144;
            l.put(n * 480 + if n == 0 { 0 } else { wobble }, &ramp(n * 480, 480));
            if n >= 10 && (n * 480) as usize >= got.len() + FRAME + 4800 {
                got.extend(read(&mut l, got.len() as i64, FRAME));
            }
        }
        assert!(got.len() > 150_000);
        for (i, v) in got.iter().enumerate() {
            assert_eq!(*v, (i as i64 % 30_000) as i32 + 1, "sample {i}");
        }
    }

    #[test]
    fn a_drifting_device_stays_in_time() {
        let mut l = Lane::default();
        let mut at = 0f64;
        // 0.05 % slow for ten minutes: 300 ms if nobody corrected it.
        for n in 0..60_000i64 {
            l.put(at as i64, &ramp(n * 480, 480));
            at += 480.24;
            let _ = read(&mut l, at as i64 - 9600, 480);
        }
        assert!((l.tail.unwrap() - at as i64).abs() < FAR, "{} {at}", l.tail.unwrap());
    }

    #[test]
    fn a_pause_becomes_silence_and_sound_returns_in_place() {
        let mut l = Lane::default();
        l.put(0, &ramp(0, 480));
        l.put(20_000, &[[500, 500]; 480]);
        assert_eq!(read(&mut l, 0, 482)[478..], [479, 480, 0, 0]);
        let v = read(&mut l, 19_990, 20);
        assert_eq!((v[9], v[10]), (0, 500));
    }

    #[test]
    fn missing_sound_does_not_shift_what_follows() {
        let mut l = Lane::default();
        l.put(100, &[[7, 7]; 50]);
        let v = read(&mut l, 0, 200);
        assert_eq!((v[99], v[100], v[149], v[150]), (0, 7, 7, 0));
        l.put(150, &[[9, 9]; 100]);
        assert_eq!(read(&mut l, 200, 60)[..50], [9; 50]);
    }

    #[test]
    fn loud_sums_are_clamped() {
        assert_eq!(to_bytes(&[[60_000, -60_000]]), [0xff, 0x7f, 0x00, 0x80]);
    }
}
