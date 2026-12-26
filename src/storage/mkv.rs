use crate::error::Result;
use crate::settings::Codec;
use crate::storage::{
    annex_b_to_length_prefixed, build_av1c_record, build_avcc_record, build_hvcc_record,
    MuxConfig, Muxer, Packet,
};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

const MAX_CLUSTER_DURATION_MS: u64 = 2000;

/// Streaming EBML/Matroska MKV muxer.
/// Clusters are written incrementally so recordings remain recoverable even on abrupt exit.
pub struct MkvMuxer {
    writer: BufWriter<File>,
    config: MuxConfig,
    bytes_written: u64,
    segment_size_pos: u64,
    segment_data_start: u64,
    duration_pos: u64,
    current_cluster_start: Option<u64>,
    current_cluster_size_pos: u64,
    current_cluster_data_start: u64,
    current_cluster_tc_ms: u64,
    last_pts_ms: u64,
    cues: Vec<(u64, u64)>,
}

impl MkvMuxer {
    pub fn create(path: &Path, config: MuxConfig) -> Result<Self> {
        let file = File::create(path)?;
        let mut writer = BufWriter::with_capacity(256 * 1024, file);

        // EBML header
        let mut ebml_body = Vec::with_capacity(48);
        write_ebml_uint(&mut ebml_body, 0x4286, 1); // EBMLVersion
        write_ebml_uint(&mut ebml_body, 0x42F7, 1); // EBMLReadVersion
        write_ebml_uint(&mut ebml_body, 0x42F2, 4); // EBMLMaxIDLength
        write_ebml_uint(&mut ebml_body, 0x42F3, 8); // EBMLMaxSizeLength
        write_ebml_str(&mut ebml_body, 0x4282, "matroska");
        write_ebml_uint(&mut ebml_body, 0x4287, 4); // DocTypeVersion
        write_ebml_uint(&mut ebml_body, 0x4285, 2); // DocTypeReadVersion
        let ebml_hdr = make_ebml_element(0x1A45_DFA3, &ebml_body);
        writer.write_all(&ebml_hdr)?;
        let mut pos = ebml_hdr.len() as u64;

        // Segment header with 8-byte placeholder size (patched on finalize).
        writer.write_all(&[0x18, 0x53, 0x80, 0x67])?;
        pos += 4;
        let segment_size_pos = pos;
        writer.write_all(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])?; // unknown size
        pos += 8;
        let segment_data_start = pos;

        // Room for the seek table, filled in at the end.
        let room = seek_head(0).len();
        writer.write_all(&make_ebml_element(0xEC, &vec![0; room - 2]))?;
        pos += room as u64;

        // Segment Info
        let mut info_body = Vec::with_capacity(96);
        write_ebml_uint(&mut info_body, 0x2AD7B1, 1_000_000); // TimecodeScale = 1ms
        write_ebml_str(&mut info_body, 0x4D80, "Bobina");
        write_ebml_str(&mut info_body, 0x5741, "Bobina");
        let duration_rel_offset = info_body.len() + 3; // ID (2) + size byte (1)
        info_body.extend_from_slice(&[0x44, 0x89, 0x88]); // Duration (f64)
        info_body.extend_from_slice(&0f64.to_be_bytes());
        let info_el = make_ebml_element(0x1549_A966, &info_body);
        let duration_pos =
            pos + info_header_len(info_body.len()) as u64 + duration_rel_offset as u64;
        writer.write_all(&info_el)?;
        pos += info_el.len() as u64;

        // Tracks
        let tracks_el = build_tracks_element(&config);
        writer.write_all(&tracks_el)?;
        pos += tracks_el.len() as u64;
        writer.flush()?;

        Ok(Self {
            writer,
            config,
            bytes_written: pos,
            segment_size_pos,
            segment_data_start,
            duration_pos,
            current_cluster_start: None,
            current_cluster_size_pos: 0,
            current_cluster_data_start: 0,
            current_cluster_tc_ms: 0,
            last_pts_ms: 0,
            cues: Vec::new(),
        })
    }

    fn close_current_cluster(&mut self) -> Result<()> {
        if self.current_cluster_start.take().is_some() {
            let size = self
                .bytes_written
                .saturating_sub(self.current_cluster_data_start);
            let cur = self.bytes_written;
            self.writer
                .seek(SeekFrom::Start(self.current_cluster_size_pos))?;
            self.writer.write_all(&encode_vint8(size))?;
            self.writer.seek(SeekFrom::Start(cur))?;
        }
        Ok(())
    }

    fn ensure_cluster(&mut self, pts_ms: u64, force_new: bool) -> Result<()> {
        let need_new = self.current_cluster_start.is_none()
            || force_new
            || pts_ms.saturating_sub(self.current_cluster_tc_ms) >= MAX_CLUSTER_DURATION_MS;
        if !need_new {
            return Ok(());
        }
        self.close_current_cluster()?;

        let start = self.bytes_written;
        self.writer.write_all(&[0x1F, 0x43, 0xB6, 0x75])?; // Cluster ID
        let size_pos = start + 4;
        self.writer
            .write_all(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF])?;
        let data_start = start + 12;

        let mut tc_el = Vec::with_capacity(12);
        write_ebml_uint(&mut tc_el, 0xE7, pts_ms);
        self.writer.write_all(&tc_el)?;

        self.bytes_written = data_start + tc_el.len() as u64;
        self.current_cluster_start = Some(start);
        self.current_cluster_size_pos = size_pos;
        self.current_cluster_data_start = data_start;
        self.current_cluster_tc_ms = pts_ms;
        Ok(())
    }

    fn write_simple_block(
        &mut self,
        track_num: u8,
        pts_ms: u64,
        is_keyframe: bool,
        payload: &[u8],
    ) -> Result<()> {
        // The sound arrives a little later than the picture, so it can lie before the cluster: that is allowed.
        let rel_tc = (pts_ms as i64 - self.current_cluster_tc_ms as i64).clamp(-32768, 32767) as i16;
        let flags: u8 = if is_keyframe { 0x80 } else { 0x00 };

        let block_body_len = 4 + payload.len();
        let mut header = Vec::with_capacity(16);
        header.push(0xA3); // SimpleBlock ID
        header.extend_from_slice(&encode_vint(block_body_len as u64));
        header.push(0x80 | track_num); // Track number vint (1..126)
        header.extend_from_slice(&rel_tc.to_be_bytes());
        header.push(flags);

        self.writer.write_all(&header)?;
        self.writer.write_all(payload)?;
        self.bytes_written += (header.len() + payload.len()) as u64;
        self.last_pts_ms = self.last_pts_ms.max(pts_ms);
        Ok(())
    }

    fn finish_internal(mut self) -> Result<()> {
        self.close_current_cluster()?;
        let cues_at = self.bytes_written - self.segment_data_start;
        let mut cues = Vec::new();
        for (ms, at) in std::mem::take(&mut self.cues) {
            let mut place = Vec::new();
            write_ebml_uint(&mut place, 0xF7, 1);
            write_ebml_uint(&mut place, 0xF1, at);
            let mut point = Vec::new();
            write_ebml_uint(&mut point, 0xB3, ms);
            point.extend(make_ebml_element(0xB7, &place));
            cues.extend(make_ebml_element(0xBB, &point));
        }
        let cues = make_ebml_element(0x1C53_BB6B, &cues);
        self.writer.write_all(&cues)?;
        self.bytes_written += cues.len() as u64;
        self.writer.seek(SeekFrom::Start(self.segment_data_start))?;
        self.writer.write_all(&seek_head(cues_at))?;
        let seg_size = self.bytes_written.saturating_sub(self.segment_data_start);

        // Patch duration (f64 ms).
        let dur_ms = self.last_pts_ms as f64;
        self.writer.seek(SeekFrom::Start(self.duration_pos))?;
        self.writer.write_all(&dur_ms.to_be_bytes())?;

        // Patch Segment size.
        self.writer.seek(SeekFrom::Start(self.segment_size_pos))?;
        self.writer.write_all(&encode_vint8(seg_size))?;
        self.writer.flush()?;
        Ok(())
    }
}

impl Muxer for MkvMuxer {
    fn write(&mut self, p: &Packet, pts: u64) -> Result<()> {
        if p.data.is_empty() {
            return Ok(());
        }
        let ms = pts / 10_000;
        self.ensure_cluster(ms, p.track == 0 && p.key)?;
        if p.track == 0 && p.key {
            let at = self.current_cluster_start.unwrap_or(0) - self.segment_data_start;
            self.cues.push((ms, at));
        }
        if p.track == 0 && self.config.codec != Codec::Av1 {
            self.write_simple_block(1, ms, p.key, &annex_b_to_length_prefixed(&p.data))
        } else {
            self.write_simple_block(p.track + 1, ms, p.key, &p.data)
        }
    }

    fn finish(self: Box<Self>) -> Result<()> {
        self.finish_internal()
    }
}

/// Points players to the table of key frames at the end of the file, so that seeking is instant.
fn seek_head(cues_at: u64) -> Vec<u8> {
    let mut seek = Vec::new();
    write_ebml_bin(&mut seek, 0x53AB, &[0x1C, 0x53, 0xBB, 0x6B]);
    write_ebml_bin(&mut seek, 0x53AC, &cues_at.to_be_bytes());
    make_ebml_element(0x114D_9B74, &make_ebml_element(0x4DBB, &seek))
}

fn build_tracks_element(config: &MuxConfig) -> Vec<u8> {
    let mut tracks = Vec::with_capacity(512);

    // Video track (TrackNumber = 1)
    let mut vt = Vec::with_capacity(256);
    write_ebml_uint(&mut vt, 0xD7, 1); // TrackNumber
    write_ebml_uint(&mut vt, 0x73C5, 1); // TrackUID
    write_ebml_uint(&mut vt, 0x83, 1); // TrackType = video
    write_ebml_uint(&mut vt, 0x9C, 0); // FlagLacing = 0

    let (codec_id, codec_private) = match config.codec {
        Codec::H264 => (
            "V_MPEG4/ISO/AVC",
            build_avcc_record(&config.video_codec_config),
        ),
        Codec::Hevc => (
            "V_MPEGH/ISO/HEVC",
            build_hvcc_record(&config.video_codec_config),
        ),
        Codec::Av1 => ("V_AV1", build_av1c_record(&config.video_codec_config)),
    };
    write_ebml_str(&mut vt, 0x86, codec_id);
    if !codec_private.is_empty() {
        write_ebml_bin(&mut vt, 0x63A2, &codec_private);
    }

    let frame_dur_ns =
        (1_000_000_000u64 * u64::from(config.fps_den.max(1))) / u64::from(config.fps_num.max(1));
    write_ebml_uint(&mut vt, 0x23E383, frame_dur_ns);

    let mut video_info = Vec::with_capacity(24);
    write_ebml_uint(&mut video_info, 0xB0, u64::from(config.width));
    write_ebml_uint(&mut video_info, 0xBA, u64::from(config.height));
    let mut color = Vec::with_capacity(24);
    write_ebml_uint(&mut color, 0x55B1, 1); // MatrixCoefficients: BT.709
    write_ebml_uint(&mut color, 0x55B9, 1); // Range: broadcast/limited
    write_ebml_uint(&mut color, 0x55BA, 1); // TransferCharacteristics: BT.709
    write_ebml_uint(&mut color, 0x55BB, 1); // Primaries: BT.709
    video_info.extend_from_slice(&make_ebml_element(0x55B0, &color)); // Colour
    vt.extend_from_slice(&make_ebml_element(0xE0, &video_info));
    tracks.extend_from_slice(&make_ebml_element(0xAE, &vt));

    // Audio tracks (TrackNumber = 2, 3, ...)
    for (idx, a) in config.audio_tracks.iter().enumerate() {
        let tn = (idx + 2) as u64;
        let mut at = Vec::with_capacity(128);
        write_ebml_uint(&mut at, 0xD7, tn);
        write_ebml_uint(&mut at, 0x73C5, tn);
        write_ebml_uint(&mut at, 0x83, 2); // TrackType = audio
        write_ebml_uint(&mut at, 0x9C, 0);
        write_ebml_str(&mut at, 0x536E, &a.name);
        write_ebml_str(&mut at, 0x86, "A_AAC");
        write_ebml_bin(&mut at, 0x63A2, &a.audio_specific_config);

        let mut audio_info = Vec::with_capacity(24);
        write_ebml_f64(&mut audio_info, 0xB5, f64::from(a.sample_rate));
        write_ebml_uint(&mut audio_info, 0x9F, u64::from(a.channels));
        write_ebml_uint(&mut audio_info, 0x6264, 16);
        at.extend_from_slice(&make_ebml_element(0xE1, &audio_info));
        tracks.extend_from_slice(&make_ebml_element(0xAE, &at));
    }

    make_ebml_element(0x1654_AE6B, &tracks)
}

fn info_header_len(body_len: usize) -> usize {
    4 + encode_vint(body_len as u64).len()
}

fn make_ebml_element(id: u32, payload: &[u8]) -> Vec<u8> {
    let id_bytes = encode_id(id);
    let size_bytes = encode_vint(payload.len() as u64);
    let mut out = Vec::with_capacity(id_bytes.len() + size_bytes.len() + payload.len());
    out.extend_from_slice(&id_bytes);
    out.extend_from_slice(&size_bytes);
    out.extend_from_slice(payload);
    out
}

fn write_ebml_uint(out: &mut Vec<u8>, id: u32, val: u64) {
    let bytes = val.to_be_bytes();
    let first_nz = bytes.iter().position(|&b| b != 0).unwrap_or(7);
    let el = make_ebml_element(id, &bytes[first_nz..]);
    out.extend_from_slice(&el);
}

fn write_ebml_f64(out: &mut Vec<u8>, id: u32, val: f64) {
    let el = make_ebml_element(id, &val.to_be_bytes());
    out.extend_from_slice(&el);
}

fn write_ebml_str(out: &mut Vec<u8>, id: u32, val: &str) {
    let el = make_ebml_element(id, val.as_bytes());
    out.extend_from_slice(&el);
}

fn write_ebml_bin(out: &mut Vec<u8>, id: u32, val: &[u8]) {
    let el = make_ebml_element(id, val);
    out.extend_from_slice(&el);
}

fn encode_id(id: u32) -> Vec<u8> {
    let b = id.to_be_bytes();
    let first = b.iter().position(|&x| x != 0).unwrap_or(3);
    b[first..].to_vec()
}

fn encode_vint(val: u64) -> Vec<u8> {
    if val < (1 << 7) - 1 {
        vec![0x80 | (val as u8)]
    } else if val < (1 << 14) - 1 {
        vec![0x40 | ((val >> 8) as u8), (val & 0xFF) as u8]
    } else if val < (1 << 21) - 1 {
        vec![
            0x20 | ((val >> 16) as u8),
            ((val >> 8) & 0xFF) as u8,
            (val & 0xFF) as u8,
        ]
    } else if val < (1 << 28) - 1 {
        vec![
            0x10 | ((val >> 24) as u8),
            ((val >> 16) & 0xFF) as u8,
            ((val >> 8) & 0xFF) as u8,
            (val & 0xFF) as u8,
        ]
    } else {
        encode_vint8(val).to_vec()
    }
}

fn encode_vint8(val: u64) -> [u8; 8] {
    let mut b = (val & 0x00FF_FFFF_FFFF_FFFF).to_be_bytes();
    b[0] = 0x01;
    b
}
