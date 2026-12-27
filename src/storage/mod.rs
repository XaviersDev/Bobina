mod mkv;
pub mod mp4;
pub mod verify;

pub use mp4::recover;

use crate::error::Result;
use crate::settings::{Format, Codec};
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

/// One encoded unit. Times are in 100 ns ticks.
#[derive(Debug, Clone)]
pub struct Packet {
    /// 0 is the video, 1 and up are the sound tracks.
    pub track: u8,
    pub key: bool,
    pub pts: u64,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct AudioTrackConfig {
    pub sample_rate: u32,
    pub channels: u16,
    pub audio_specific_config: Vec<u8>,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct MuxConfig {
    pub format: Format,
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    /// Codec-specific header bytes:
    /// - H.264: Annex B SPS/PPS bytes (converted to avcC automatically)
    /// - HEVC: Annex B VPS/SPS/PPS bytes (converted to hvcC automatically)
    /// - AV1: Sequence header OBU bytes
    pub video_codec_config: Vec<u8>,
    pub audio_tracks: Vec<AudioTrackConfig>,
}

pub trait Muxer: Send {
    /// `pts` counts from the start of the file and may differ from the packet's own.
    fn write(&mut self, p: &Packet, pts: u64) -> Result<()>;
    /// Makes what is written so far recoverable after a crash.
    fn checkpoint(&mut self) -> Result<()> {
        Ok(())
    }
    fn finish(self: Box<Self>) -> Result<()>;
}

pub fn create_muxer(path: &Path, config: MuxConfig) -> Result<Box<dyn Muxer>> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match config.format {
        Format::Mp4 => Ok(Box::new(mp4::Mp4Muxer::create(path, config)?)),
        Format::Mkv => Ok(Box::new(mkv::MkvMuxer::create(path, config)?)),
    }
}

pub fn free_mb(path: &Path) -> u64 {
    let mut p = path;
    while !p.exists() {
        match p.parent() {
            Some(up) => p = up,
            None => return u64::MAX,
        }
    }
    let mut free = 0u64;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(p.as_os_str()), Some(&mut free), None, None) }
        .map_or(u64::MAX, |_| free >> 20)
}

/// Splits an Annex B bitstream into individual NAL units (without start codes).
pub fn split_annex_b_nals(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut i = 0;
    let mut start: Option<usize> = None;

    while i + 2 < data.len() {
        let is_4 = i + 3 < data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1;
        let is_3 = !is_4 && data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1;
        if is_4 || is_3 {
            if let Some(s) = start {
                if s < i {
                    nals.push(&data[s..i]);
                }
            }
            let sc_len = if is_4 { 4 } else { 3 };
            i += sc_len;
            start = Some(i);
            continue;
        }
        i += 1;
    }

    if let Some(s) = start {
        if s < data.len() {
            nals.push(&data[s..]);
        }
    } else if !data.is_empty() {
        nals.push(data);
    }

    nals
}

/// Converts an Annex B video sample into 4-byte length-prefixed MP4 sample format.
pub fn annex_b_to_length_prefixed(data: &[u8]) -> Vec<u8> {
    let nals = split_annex_b_nals(data);
    let total: usize = nals.iter().map(|n| 4 + n.len()).sum();
    let mut out = Vec::with_capacity(total);
    for nal in nals {
        let len = nal.len() as u32;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

/// Builds an ISO BMFF `avcC` decoder configuration record from Annex B SPS/PPS NALs.
pub fn build_avcc_record(annex_b: &[u8]) -> Vec<u8> {
    let mut sps_list = Vec::new();
    let mut pps_list = Vec::new();
    for nal in split_annex_b_nals(annex_b) {
        if nal.is_empty() {
            continue;
        }
        match nal[0] & 0x1F {
            7 => sps_list.push(nal),
            8 => pps_list.push(nal),
            _ => {}
        }
    }
    if sps_list.is_empty() {
        return Vec::new();
    }
    let sps = sps_list[0];
    let profile = sps.get(1).copied().unwrap_or(100);
    let compat = sps.get(2).copied().unwrap_or(0);
    let level = sps.get(3).copied().unwrap_or(40);

    let mut out = Vec::with_capacity(64);
    out.push(1); // configurationVersion
    out.push(profile);
    out.push(compat);
    out.push(level);
    out.push(0xFF); // 4-byte NAL length size
    out.push(0xE0 | (sps_list.len().min(31) as u8));
    for s in sps_list.iter().take(31) {
        out.extend_from_slice(&(s.len() as u16).to_be_bytes());
        out.extend_from_slice(s);
    }
    out.push(pps_list.len().min(255) as u8);
    for p in pps_list.iter().take(255) {
        out.extend_from_slice(&(p.len() as u16).to_be_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// Builds an ISO BMFF `hvcC` decoder configuration record from Annex B VPS/SPS/PPS NALs.
pub fn build_hvcc_record(annex_b: &[u8]) -> Vec<u8> {
    let mut vps_list = Vec::new();
    let mut sps_list = Vec::new();
    let mut pps_list = Vec::new();
    for nal in split_annex_b_nals(annex_b) {
        if nal.len() < 2 {
            continue;
        }
        let nal_type = (nal[0] >> 1) & 0x3F;
        match nal_type {
            32 => vps_list.push(nal),
            33 => sps_list.push(nal),
            34 => pps_list.push(nal),
            _ => {}
        }
    }

    let mut out = Vec::with_capacity(128);
    out.push(1); // configurationVersion
                 // general_profile_space (2) | general_tier_flag (1) | general_profile_idc (5)
    // Profile, compatibility, constraints and level: twelve bytes, the same as in the sequence header.
    let mut ptl = [0x01, 0x60, 0, 0, 0, 0x90, 0, 0, 0, 0, 0, 153];
    if let Some(real) = sps_list.first().and_then(|s| unescape(s).get(3..15).map(<[u8]>::to_vec)) {
        ptl.copy_from_slice(&real);
    }
    out.extend_from_slice(&ptl);
    out.extend_from_slice(&0xF000u16.to_be_bytes()); // min_spatial_segmentation_idc
    out.push(0xFC); // parallelismType
    out.push(0xFD); // chromaFormat (4:2:0)
    let deep = if ptl[0] & 31 == 2 { 2 } else { 0 }; // Main 10
    out.push(0xF8 | deep); // bitDepthLumaMinus8
    out.push(0xF8 | deep); // bitDepthChromaMinus8
    out.extend_from_slice(&0u16.to_be_bytes()); // avgFrameRate
    out.push(0x0F); // constantFrameRate=0, numTemporalLayers=1, temporalIdNested=1, lengthSizeMinusOne=3

    let mut arrays = Vec::new();
    if !vps_list.is_empty() {
        arrays.push((32u8, vps_list));
    }
    if !sps_list.is_empty() {
        arrays.push((33u8, sps_list));
    }
    if !pps_list.is_empty() {
        arrays.push((34u8, pps_list));
    }
    out.push(arrays.len() as u8);
    for (nal_type, list) in arrays {
        out.push(0x80 | (nal_type & 0x3F)); // array_completeness = 1
        out.extend_from_slice(&(list.len() as u16).to_be_bytes());
        for nal in list {
            out.extend_from_slice(&(nal.len() as u16).to_be_bytes());
            out.extend_from_slice(nal);
        }
    }
    out
}

/// Builds a minimal ISO BMFF `av1C` decoder configuration record.
pub fn build_av1c_record(seq_header_obu: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + seq_header_obu.len());
    out.push(0x81); // marker=1, version=1
    let (level, tier, deep) = av1_shape(seq_header_obu).unwrap_or((8, 0, false));
    out.push(level & 31); // seq_profile=0 (Main)
    out.push(tier << 7 | (deep as u8) << 6 | 0x0C); // 4:2:0
    out.push(0x00);
    out.extend_from_slice(seq_header_obu);
    out
}

/// Whether there are 10 bits a colour.
pub fn ten_bits(codec: Codec, header: &[u8]) -> bool {
    match codec {
        Codec::H264 => false,
        Codec::Hevc => {
            let sps = split_annex_b_nals(header).into_iter().find(|n| n.first().is_some_and(|b| b >> 1 & 63 == 33));
            sps.and_then(|s| unescape(s).get(3).copied()).is_some_and(|b| b & 31 == 2)
        }
        Codec::Av1 => av1_shape(header).is_some_and(|s| s.2),
    }
}

/// Removes the emulation prevention bytes of a NAL unit.
pub fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    for (i, b) in nal.iter().enumerate() {
        if *b == 3 && i >= 2 && nal[i - 1] == 0 && nal[i - 2] == 0 {
            continue;
        }
        out.push(*b);
    }
    out
}

/// Level, tier and whether there are 10 bits a colour, from an AV1 sequence header without timing information.
fn av1_shape(obu: &[u8]) -> Option<(u8, u8, bool)> {
    let head = *obu.first()?;
    if head >> 3 & 15 != 1 {
        return None;
    }
    let mut at = 1 + (head >> 2 & 1) as usize;
    if head & 2 != 0 {
        while obu.get(at)? & 0x80 != 0 {
            at += 1;
        }
        at += 1;
    }
    let mut bit = at * 8;
    let mut take = |n: usize| -> Option<u32> {
        let mut v = 0;
        for _ in 0..n {
            v = v << 1 | (obu.get(bit / 8)? >> (7 - bit % 8) & 1) as u32;
            bit += 1;
        }
        Some(v)
    };
    let (_profile, _still, reduced) = (take(3)?, take(1)?, take(1)?);
    if reduced == 1 {
        return Some((take(5)? as u8, 0, false));
    }
    if take(1)? == 1 {
        return None;
    }
    let (delay, points, _idc) = (take(1)?, take(5)?, take(12)?);
    let level = take(5)? as u8;
    let tier = if level > 7 { take(1)? as u8 } else { 0 };
    let mut deep = || {
        if points > 0 {
            return None;
        }
        if delay == 1 && take(1)? == 1 {
            take(4)?;
        }
        let (w, h) = (take(4)? as usize + 1, take(4)? as usize + 1);
        take(w)?;
        take(h)?;
        if take(1)? == 1 {
            take(7)?;
        }
        take(7)?; // tools that do not matter here
        let hints = take(1)? == 1;
        if hints {
            take(2)?;
        }
        let screen = if take(1)? == 1 { 2 } else { take(1)? };
        if screen > 0 && take(1)? == 0 {
            take(1)?;
        }
        take(if hints { 6 } else { 3 })?;
        Some(take(1)? == 1)
    };
    let deep = deep().unwrap_or(false);
    Some((level, tier, deep))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_bits_are_told_to_the_player() {
        // Both from a GeForce, first with 10 bits, then with 8.
        let av1 = |last: [u8; 4]| {
            let mut o = vec![0x0a, 0x0b, 0, 0, 0, 0x6e, 0xab, 0xbf, 0xc3];
            o.extend(last);
            build_av1c_record(&o)[..4].to_vec()
        };
        assert_eq!(av1([0x70, 0x08, 0x67, 0x01]), [0x81, 0x0d, 0xcc, 0x00]);
        assert_eq!(av1([0x70, 0x08, 0x66, 0x01]), [0x81, 0x0d, 0x8c, 0x00]);
        let hevc = |profile: u8| {
            let mut sps = vec![0, 0, 0, 1, 0x42, 1, 1, profile];
            sps.extend([0x20, 0, 0, 3, 0, 0x90, 0, 0, 3, 0, 0, 3, 0, 0x96, 0xa0]);
            build_hvcc_record(&sps)[17..19].to_vec()
        };
        assert_eq!(hevc(0x22), [0xfa, 0xfa]);
        assert_eq!(hevc(0x21), [0xf8, 0xf8]);
    }
}
