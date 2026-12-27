//! Decides what of a film can be taken over as it is, and what has to be made anew.
//!
//! A frame mostly says only what has changed since the one before, so a copy can begin at whole pictures alone.
//! Between the cut and the next of those, a second at most, the frames are coded again. All the rest is copied
//! byte for byte.

use super::source::{Source, NEVER};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Samples as they are decoded, but for those that are shown before the first of them.
    Copy { samples: Range<usize>, frames: Range<usize> },
    /// Shown frames.
    Make(Range<usize>),
}

impl Part {
    pub fn frames(&self) -> &Range<usize> {
        match self {
            Self::Copy { frames, .. } => frames,
            Self::Make(f) => f,
        }
    }
}

/// The parts for the frames `want`, of which those in `drawn` get something drawn on them.
pub fn plan(s: &Source, want: Range<usize>, drawn: &[Range<usize>]) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    let make = |out: &mut Vec<Part>, r: Range<usize>| {
        if r.is_empty() {
            return;
        }
        if let Some(Part::Make(l)) = out.last_mut() {
            if l.end == r.start {
                l.end = r.end;
                return;
            }
        }
        out.push(Part::Make(r));
    };
    let mut drawn: Vec<_> = drawn.iter().map(|d| d.start.max(want.start)..d.end.min(want.end)).filter(|d| !d.is_empty()).collect();
    drawn.sort_by_key(|d| d.start);
    let mut at = want.start;
    for d in drawn.into_iter().chain([want.end..want.end]) {
        if at < d.start {
            let copy = longest(s, at..d.start);
            match copy {
                Some(Part::Copy { samples, frames }) => {
                    make(&mut out, at..frames.start);
                    let end = frames.end;
                    out.push(Part::Copy { samples, frames });
                    make(&mut out, end..d.start);
                }
                _ => make(&mut out, at..d.start),
            }
        }
        make(&mut out, at.max(d.start)..d.end);
        at = at.max(d.end);
    }
    out
}

/// The most that can be copied of the frames `want`.
fn longest(s: &Source, want: Range<usize>) -> Option<Part> {
    // The whole picture that is shown first, not before the start.
    let (first, begin) = s.shown[want.clone()]
        .iter()
        .enumerate()
        .find(|(_, n)| s.video.samples[**n as usize].key && s.video.samples[**n as usize].clean)
        .map(|(i, n)| (*n as usize, want.start + i))?;
    // A copy may end where all that was decoded so far has been shown, without a gap.
    let (mut count, mut high, mut best) = (0, begin, None);
    for n in first..s.rank.len() {
        let r = s.rank[n];
        if r == NEVER || (r as usize) < begin {
            continue;
        }
        let r = r as usize;
        if r >= want.end {
            // Later ones may still belong here if the order is mixed, but not behind another whole picture.
            if s.video.samples[n].key || r > want.end + 32 {
                break;
            }
        }
        count += 1;
        high = high.max(r + 1);
        if high == begin + count && high <= want.end {
            best = Some((n + 1, high));
        }
        if high > want.end + 32 {
            break;
        }
    }
    best.map(|(n, end)| Part::Copy { samples: first..n, frames: begin..end })
}

/// The samples of a copy that are written: not those that lean on something before the cut.
pub fn kept<'a>(s: &'a Source, samples: &Range<usize>, frames: &'a Range<usize>) -> impl Iterator<Item = usize> + 'a {
    samples.clone().filter(move |n| {
        let r = s.rank[*n];
        r != NEVER && frames.contains(&(r as usize))
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::edit::source::{Sample, Track};
    use crate::settings::Codec;

    /// `order` is when each decoded frame is shown, `keys` which of them are whole pictures.
    pub fn film(order: &[i64], keys: &[usize]) -> Source {
        let samples: Vec<_> = order.iter().enumerate().map(|(n, p)| Sample { at: n as u64 * 10, size: 10, pts: *p, key: keys.contains(&n), clean: true }).collect();
        let mut shown: Vec<u32> = (0..order.len() as u32).filter(|n| order[*n as usize] >= 0).collect();
        shown.sort_by_key(|n| order[*n as usize]);
        let mut rank = vec![NEVER; order.len()];
        shown.iter().enumerate().for_each(|(r, n)| rank[*n as usize] = r as u32);
        let video = Track { scale: 60, samples, last: 1, ..Default::default() };
        Source {
            keys: crate::edit::source::keys(&video, &shown),
            path: Default::default(),
            codec: Codec::H264,
            w: 16,
            h: 16,
            header: Vec::new(),
            prefix: 4,
            video,
            sound: Vec::new(),
            shown,
            rank,
        }
    }

    fn copy(samples: Range<usize>, frames: Range<usize>) -> Part {
        Part::Copy { samples, frames }
    }

    #[test]
    fn a_plain_film_is_only_made_anew_at_the_cut() {
        let order: Vec<i64> = (0..300).collect();
        let f = film(&order, &[0, 60, 120, 180, 240]);
        assert_eq!(plan(&f, 0..300, &[]), [copy(0..300, 0..300)]);
        assert_eq!(plan(&f, 0..77, &[]), [copy(0..77, 0..77)]);
        assert_eq!(plan(&f, 50..200, &[]), [Part::Make(50..60), copy(60..200, 60..200)]);
        assert_eq!(plan(&f, 60..61, &[]), [copy(60..61, 60..61)]);
        assert_eq!(plan(&f, 61..119, &[]), [Part::Make(61..119)]);
    }

    #[test]
    fn what_is_drawn_on_is_made_anew() {
        let order: Vec<i64> = (0..300).collect();
        let f = film(&order, &[0, 60, 120, 180, 240]);
        assert_eq!(plan(&f, 0..300, &[70..130]), [copy(0..70, 0..70), Part::Make(70..180), copy(180..300, 180..300)]);
        // Two that touch or overlap become one.
        assert_eq!(plan(&f, 0..300, &[100..130, 70..110]), [copy(0..70, 0..70), Part::Make(70..180), copy(180..300, 180..300)]);
        assert_eq!(plan(&f, 0..300, &[0..300]), [Part::Make(0..300)]);
        assert_eq!(plan(&f, 10..20, &[200..220]), [Part::Make(10..20)]);
    }

    #[test]
    fn mixed_order_is_never_torn() {
        // I P B B P B B, then a whole picture that is shown after two frames decoded behind it.
        let order = [0, 3, 1, 2, 6, 4, 5, 9, 7, 8, 12, 10, 11];
        let f = film(&order, &[0, 7]);
        assert_eq!(plan(&f, 0..13, &[]), [copy(0..13, 0..13)]);
        // The two lean on what was cut off.
        let p = plan(&f, 5..13, &[]);
        assert_eq!(p, [Part::Make(5..9), copy(7..13, 9..13)]);
        let Part::Copy { samples, frames } = &p[1] else { panic!() };
        assert_eq!(kept(&f, samples, frames).collect::<Vec<_>>(), [7, 10, 11, 12]);
        // Frame 5 cannot stay without 6.
        assert_eq!(plan(&f, 0..6, &[]), [copy(0..4, 0..4), Part::Make(4..6)]);
        // Every cut there is: no frame twice, none missing, and nothing copied that is not wanted.
        for a in 0..13 {
            for b in a + 1..=13 {
                let mut at = a;
                for p in plan(&f, a..b, &[]) {
                    assert_eq!(p.frames().start, at);
                    at = p.frames().end;
                    if let Part::Copy { samples, frames } = &p {
                        assert!(f.video.samples[samples.start].key);
                        let mut got: Vec<_> = kept(&f, samples, frames).map(|n| f.rank[n] as usize).collect();
                        got.sort();
                        assert_eq!(got, frames.clone().collect::<Vec<_>>());
                    }
                }
                assert_eq!(at, b);
            }
        }
    }

    #[test]
    fn a_copy_begins_only_where_nothing_older_is_needed() {
        let order: Vec<i64> = (0..300).collect();
        let mut f = film(&order, &[0, 60, 120, 180, 240]);
        f.video.samples[60].clean = false;
        assert_eq!(plan(&f, 50..200, &[]), [Part::Make(50..120), copy(120..200, 120..200)]);
        assert_eq!(plan(&f, 0..200, &[]), [copy(0..200, 0..200)]);
    }

    #[test]
    fn frames_that_are_never_shown_stay_out() {
        let f = film(&[-2, -1, 0, 1, 2, 3], &[0, 4]);
        assert_eq!(f.frames(), 4);
        assert_eq!(plan(&f, 0..4, &[]), [Part::Make(0..2), copy(4..6, 2..4)]);
    }
}
