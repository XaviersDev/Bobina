use crate::error::{Error, Result};
use crate::settings::Codec;
use crate::storage::{
    annex_b_to_length_prefixed, build_av1c_record, build_avcc_record, build_hvcc_record,
    AudioTrackConfig, MuxConfig, Muxer, Packet,
};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const VIDEO_TIMESCALE: u32 = 90_000;
const MOVIE_TIMESCALE: u32 = 1000;

pub struct SampleEntry {
    pub offset: u64,
    pub size: u32,
    pub duration: u32,
    pub is_sync: bool,
}

struct AudioTrackState {
    config: AudioTrackConfig,
    samples: Vec<SampleEntry>,
    first_pts_100ns: Option<u64>,
    emitted_ticks: u64,
}

/// Pure-Rust ISO BMFF MP4 muxer with 64-bit `co64` offsets and atomic moov finalization.
pub struct Mp4Muxer {
    writer: BufWriter<File>,
    config: MuxConfig,
    mdat_start: u64,
    bytes_written: u64,
    video_samples: Vec<SampleEntry>,
    first_video_pts_100ns: Option<u64>,
    emitted_video_ticks: u64,
    path: PathBuf,
    index: PathBuf,
    audio_tracks: Vec<AudioTrackState>,
    default_video_sample_dur: u32,
    video_codec_config: Vec<u8>,
}

impl Mp4Muxer {
    pub fn create(path: &Path, config: MuxConfig) -> Result<Self> {
        let dir = index_dir();
        let _ = std::fs::create_dir_all(&dir);
        let index = dir.join(path.file_name().unwrap_or_default()).with_extension("idx");
        let file = File::create(path)?;
        let mut writer = BufWriter::with_capacity(256 * 1024, file);

        let ftyp = build_ftyp(config.codec);
        writer.write_all(&ftyp)?;
        let mdat_start = ftyp.len() as u64;

        // Reserve 16-byte extended-size mdat header (size=1, 'mdat', largesize=u64).
        writer.write_all(&1u32.to_be_bytes())?;
        writer.write_all(b"mdat")?;
        writer.write_all(&0u64.to_be_bytes())?;
        let mdat_data_start = mdat_start + 16;

        let fps = (config.fps_num.max(1) as f64) / (config.fps_den.max(1) as f64);
        let default_video_sample_dur = ((VIDEO_TIMESCALE as f64) / fps).round().max(1.0) as u32;

        let audio_tracks = config
            .audio_tracks
            .iter()
            .cloned()
            .map(|cfg| AudioTrackState {
                config: cfg,
                samples: Vec::with_capacity(4096),
                first_pts_100ns: None,
                emitted_ticks: 0,
            })
            .collect();

        let video_codec_config = config.video_codec_config.clone();

        Ok(Self {
            writer,
            config,
            mdat_start,
            bytes_written: mdat_data_start,
            video_samples: Vec::with_capacity(4096),
            first_video_pts_100ns: None,
            emitted_video_ticks: 0,
            path: path.to_path_buf(),
            index,
            audio_tracks,
            default_video_sample_dur,
            video_codec_config,
        })
    }

    fn write_sample_bytes(&mut self, data: &[u8]) -> Result<(u64, u32)> {
        let offset = self.bytes_written;
        self.writer.write_all(data)?;
        let size = data.len() as u32;
        self.bytes_written += data.len() as u64;
        Ok((offset, size))
    }

    fn write_video(&mut self, data: &[u8], pts: u64, key: bool) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        if self.video_codec_config.is_empty() && key {
            self.video_codec_config = data.to_vec();
        }
        let payload = match self.config.codec {
            Codec::H264 | Codec::Hevc => annex_b_to_length_prefixed(data),
            Codec::Av1 => data.to_vec(),
        };
        // The running total is rounded, not every frame, so nothing adds up over hours.
        match self.first_video_pts_100ns {
            Some(origin) => {
                let target = ((pts.saturating_sub(origin) as u128 * u128::from(VIDEO_TIMESCALE) + 5_000_000) / 10_000_000) as u64;
                let dur = target.saturating_sub(self.emitted_video_ticks).clamp(1, u64::from(VIDEO_TIMESCALE) * 10);
                if let Some(prev) = self.video_samples.last_mut() {
                    prev.duration = dur as u32;
                    self.emitted_video_ticks += dur;
                }
            }
            None => self.first_video_pts_100ns = Some(pts),
        }
        let (offset, size) = self.write_sample_bytes(&payload)?;
        self.video_samples.push(SampleEntry { offset, size, duration: 0, is_sync: key });
        Ok(())
    }

    fn write_audio(&mut self, index: usize, data: &[u8], pts: u64) -> Result<()> {
        if index >= self.audio_tracks.len() || data.is_empty() {
            return Ok(());
        }
        let (offset, size) = self.write_sample_bytes(data)?;
        let track = &mut self.audio_tracks[index];
        match track.first_pts_100ns {
            Some(origin) => {
                let rate = u128::from(track.config.sample_rate);
                let target = ((pts.saturating_sub(origin) as u128 * rate + 5_000_000) / 10_000_000) as u64;
                let dur = target.saturating_sub(track.emitted_ticks).max(1);
                if let Some(prev) = track.samples.last_mut() {
                    prev.duration = dur as u32;
                    track.emitted_ticks += dur;
                }
            }
            None => track.first_pts_100ns = Some(pts),
        }
        track.samples.push(SampleEntry { offset, size, duration: 0, is_sync: true });
        Ok(())
    }

    fn finish_internal(mut self) -> Result<()> {
        let mdat_size = self.bytes_written.saturating_sub(self.mdat_start);

        let moov = self.build_moov();
        self.writer.write_all(&moov)?;
        self.bytes_written += moov.len() as u64;

        // Patch mdat largesize.
        self.writer.seek(SeekFrom::Start(self.mdat_start + 8))?;
        self.writer.write_all(&mdat_size.to_be_bytes())?;
        self.writer.flush()?;
        Ok(())
    }

    /// Works at any moment: the last frame of a track counts with its usual length.
    fn build_moov(&self) -> Vec<u8> {
        let video_ticks = total(&self.video_samples, self.default_video_sample_dur);
        let video_dur_ms = video_ticks * u64::from(MOVIE_TIMESCALE) / u64::from(VIDEO_TIMESCALE);
        // Tracks that start later are shifted by an edit list; without it they would all start at zero.
        let firsts = self.audio_tracks.iter().map(|t| t.first_pts_100ns).chain([self.first_video_pts_100ns]);
        let begin = firsts.flatten().min().unwrap_or(0);
        let shift = |first: Option<u64>| first.map_or(0, |f| (f - begin) / 10_000);
        let video_shift = shift(self.first_video_pts_100ns);
        let mut movie_dur_ms = video_dur_ms + video_shift;
        for t in &self.audio_tracks {
            let d = total(&t.samples, 1024) * u64::from(MOVIE_TIMESCALE) / u64::from(t.config.sample_rate.max(1));
            movie_dur_ms = movie_dur_ms.max(d + shift(t.first_pts_100ns));
        }

        let mut payload = Vec::with_capacity(4096);
        let next_track_id = 2 + self.audio_tracks.len() as u32;
        payload.extend_from_slice(&build_mvhd(movie_dur_ms, next_track_id));
        payload.extend_from_slice(&self.build_video_trak(1, video_dur_ms, video_shift, video_ticks));
        // Media Foundation reverses moov trak boxes into a LIFO list and defaults to Stream 0;
        // emit System Audio (track 2, flags 0x03) last for Windows players, preserving its ID elsewhere.
        for (idx, track) in self.audio_tracks.iter().enumerate().rev() {
            let ticks = total(&track.samples, 1024);
            let track_dur_ms = ticks * u64::from(MOVIE_TIMESCALE) / u64::from(track.config.sample_rate.max(1));
            payload.extend_from_slice(&build_audio_trak(
                (idx + 2) as u32,
                track_dur_ms,
                shift(track.first_pts_100ns),
                ticks,
                track,
                idx == 0,
            ));
        }
        make_box(b"moov", &payload)
    }

    fn build_video_trak(&self, track_id: u32, duration_ms: u64, shift_ms: u64, ticks: u64) -> Vec<u8> {
        let mut trak = Vec::with_capacity(2048);
        trak.extend_from_slice(&build_tkhd(
            track_id,
            duration_ms + shift_ms,
            self.config.width,
            self.config.height,
            false,
            true,
        ));
        trak.extend_from_slice(&build_edts(shift_ms, duration_ms));

        let mut mdia = Vec::with_capacity(1536);
        mdia.extend_from_slice(&build_mdhd(VIDEO_TIMESCALE, ticks));
        mdia.extend_from_slice(&build_hdlr(b"vide", "Video"));

        let mut minf = Vec::with_capacity(1024);
        minf.extend_from_slice(&build_vmhd());
        minf.extend_from_slice(&build_dinf());

        let mut stbl = Vec::with_capacity(1024);
        stbl.extend_from_slice(&self.build_video_stsd());
        stbl.extend_from_slice(&build_stts(&self.video_samples, self.default_video_sample_dur));
        stbl.extend_from_slice(&build_stss(&self.video_samples));
        stbl.extend_from_slice(&build_stsc_one_per_chunk());
        stbl.extend_from_slice(&build_stsz(&self.video_samples));
        stbl.extend_from_slice(&build_co64(&self.video_samples));
        minf.extend_from_slice(&make_box(b"stbl", &stbl));

        mdia.extend_from_slice(&make_box(b"minf", &minf));
        trak.extend_from_slice(&make_box(b"mdia", &mdia));
        make_box(b"trak", &trak)
    }

    fn build_video_stsd(&self) -> Vec<u8> {
        let fourcc = match self.config.codec {
            Codec::H264 => b"avc1",
            Codec::Hevc => b"hvc1",
            Codec::Av1 => b"av01",
        };
        let config_box = config_box(self.config.codec, &self.video_codec_config);

        let mut entry = Vec::with_capacity(128 + config_box.len());
        entry.extend_from_slice(&[0u8; 6]); // reserved
        entry.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
        entry.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
        entry.extend_from_slice(&(self.config.width as u16).to_be_bytes());
        entry.extend_from_slice(&(self.config.height as u16).to_be_bytes());
        entry.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizres 72 dpi
        entry.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertres 72 dpi
        entry.extend_from_slice(&0u32.to_be_bytes()); // reserved
        entry.extend_from_slice(&1u16.to_be_bytes()); // frame_count
        entry.extend_from_slice(&[0u8; 32]); // compressorname
        entry.extend_from_slice(&0x0018u16.to_be_bytes()); // depth = 24
        entry.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined
        entry.extend_from_slice(&config_box);
        // BT.709 primaries/transfer/matrix with limited-range Y'CbCr.
        let mut color_payload = Vec::with_capacity(11);
        color_payload.extend_from_slice(b"nclx");
        color_payload.extend_from_slice(&1u16.to_be_bytes()); // colour_primaries: BT.709
        color_payload.extend_from_slice(&1u16.to_be_bytes()); // transfer_characteristics: BT.709
        color_payload.extend_from_slice(&1u16.to_be_bytes()); // matrix_coefficients: BT.709
        color_payload.push(0); // full_range_flag = 0
        entry.extend_from_slice(&make_box(b"colr", &color_payload));

        let mut stsd = Vec::with_capacity(16 + entry.len());
        stsd.extend_from_slice(&1u32.to_be_bytes()); // entry_count
        stsd.extend_from_slice(&make_box(fourcc, &entry));
        make_full_box(b"stsd", 0, 0, &stsd)
    }
}

impl Muxer for Mp4Muxer {
    fn write(&mut self, p: &Packet, pts: u64) -> Result<()> {
        if p.track == 0 {
            self.write_video(&p.data, pts, p.key)
        } else {
            self.write_audio(p.track as usize - 1, &p.data, pts)
        }
    }

    fn checkpoint(&mut self) -> Result<()> {
        self.writer.flush()?;
        self.writer.get_ref().sync_data()?;
        let moov = self.build_moov();
        let mut v = Vec::with_capacity(moov.len() + 1024);
        let name = self.path.to_string_lossy();
        v.extend_from_slice(&(name.len() as u32).to_le_bytes());
        v.extend_from_slice(name.as_bytes());
        v.extend_from_slice(&self.mdat_start.to_le_bytes());
        v.extend_from_slice(&self.bytes_written.to_le_bytes());
        v.extend_from_slice(&moov);
        let tmp = self.index.with_extension("tmp");
        std::fs::write(&tmp, v)?;
        std::fs::rename(tmp, &self.index)?;
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<()> {
        let index = self.index.clone();
        self.finish_internal()?;
        let _ = std::fs::remove_file(index);
        Ok(())
    }
}

fn index_dir() -> PathBuf {
    crate::settings::data_dir().join("unfinished")
}

/// Closes the files that a crash or a power cut left open. Returns how many were saved.
pub fn recover() -> usize {
    recover_in(&index_dir())
}

fn recover_in(dir: &Path) -> usize {
    let Ok(list) = std::fs::read_dir(dir) else { return 0 };
    let mut n = 0;
    for f in list.flatten() {
        if f.path().extension().is_some_and(|e| e == "idx") {
            match close_file(&f.path()) {
                Ok(p) => {
                    tracing::info!("recovered {}", p.display());
                    n += 1;
                }
                Err(e) => tracing::warn!("not recovered: {e}"),
            }
        }
        let _ = std::fs::remove_file(f.path());
    }
    n
}

fn close_file(index: &Path) -> Result<PathBuf> {
    let bad = || Error::Mux("broken index".into());
    let v = std::fs::read(index)?;
    let n = u32::from_le_bytes(v.get(..4).ok_or_else(bad)?.try_into().unwrap()) as usize;
    let path = PathBuf::from(String::from_utf8_lossy(v.get(4..4 + n).ok_or_else(bad)?).as_ref());
    let num = |at: usize| v.get(at..at + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap())).ok_or_else(bad);
    let (start, end) = (num(4 + n)?, num(12 + n)?);
    let mut f = std::fs::OpenOptions::new().write(true).open(&path)?;
    if f.metadata()?.len() < end {
        return Err(Error::Mux("the file is shorter than its index".into()));
    }
    f.set_len(end)?;
    f.seek(SeekFrom::Start(end))?;
    f.write_all(&v[20 + n..])?;
    f.seek(SeekFrom::Start(start + 8))?;
    f.write_all(&(end - start).to_be_bytes())?;
    f.sync_all()?;
    Ok(path)
}

/// What a player has to know about the coding, from the parameter sets.
pub fn config_box(codec: Codec, header: &[u8]) -> Vec<u8> {
    match codec {
        Codec::H264 => make_box(b"avcC", &build_avcc_record(header)),
        Codec::Hevc => make_box(b"hvcC", &build_hvcc_record(header)),
        Codec::Av1 => make_box(b"av1C", &build_av1c_record(header)),
    }
}

/// Writes the start of a file. Returns where the box with the data begins; its length goes 8 bytes behind that.
pub fn head(f: &mut File, codec: Codec) -> Result<u64> {
    let ftyp = build_ftyp(codec);
    f.write_all(&ftyp)?;
    f.write_all(&[0, 0, 0, 1])?;
    f.write_all(b"mdat")?;
    f.write_all(&[0; 8])?;
    Ok(ftyp.len() as u64)
}

/// A finished track for `build_index`.
#[derive(Default)]
pub struct OutTrack {
    pub scale: u32,
    pub entry: Vec<u8>,
    pub name: String,
    /// Width and height; nothing for sound.
    pub side: (u32, u32),
    pub samples: Vec<SampleEntry>,
    /// How much later than decoded each sample is shown, if that is not at once.
    pub later: Vec<u32>,
    /// Where in the track the film begins, in its units.
    pub from: i64,
    /// How much later than the film the track begins, in its units.
    pub late: u64,
}

pub fn build_index(tracks: &[OutTrack]) -> Vec<u8> {
    let ms = |t: &OutTrack, v: u64| v * u64::from(MOVIE_TIMESCALE) / u64::from(t.scale.max(1));
    let long = |t: &OutTrack| t.samples.iter().map(|s| u64::from(s.duration)).sum::<u64>();
    let all = tracks.iter().map(|t| ms(t, long(t) + t.late)).max().unwrap_or(0);
    let mut body = build_mvhd(all, tracks.len() as u32 + 1);
    let mut traks = Vec::new();
    for (n, t) in tracks.iter().enumerate() {
        let sound = t.side == (0, 0);
        let (length, late) = (ms(t, long(t)), ms(t, t.late));
        let mut trak = build_tkhd(n as u32 + 1, length + late, t.side.0, t.side.1, sound, n < 2);
        let mut edits = Vec::new();
        if late > 0 {
            edits.push((late, -1i64));
        }
        if late > 0 || t.from > 0 {
            edits.push((length, t.from));
        }
        trak.extend(edit_list(&edits));
        let mut stbl = Vec::new();
        let mut stsd = 1u32.to_be_bytes().to_vec();
        stsd.extend_from_slice(&t.entry);
        stbl.extend(make_full_box(b"stsd", 0, 0, &stsd));
        stbl.extend(build_stts(&t.samples, 1));
        if !t.later.is_empty() {
            stbl.extend(build_ctts(&t.later));
        }
        if !sound {
            stbl.extend(build_stss(&t.samples));
        }
        stbl.extend(build_stsc_one_per_chunk());
        stbl.extend(build_stsz(&t.samples));
        stbl.extend(build_co64(&t.samples));
        let mut minf = if sound { build_smhd() } else { build_vmhd() };
        minf.extend(build_dinf());
        minf.extend(make_box(b"stbl", &stbl));
        let mut mdia = build_mdhd(t.scale, long(t));
        mdia.extend(build_hdlr(if sound { b"soun" } else { b"vide" }, &t.name));
        mdia.extend(make_box(b"minf", &minf));
        trak.extend(make_box(b"mdia", &mdia));
        traks.push(make_box(b"trak", &trak));
    }
    // The first track of sound goes last: see `build_moov`.
    traks[1..].reverse();
    traks.iter().for_each(|t| body.extend(t));
    make_box(b"moov", &body)
}

/// The description of sound in two channels, 48 000 a second.
pub fn audio_entry(config: &[u8]) -> Vec<u8> {
    let c = AudioTrackConfig { sample_rate: 48_000, channels: 2, audio_specific_config: config.to_vec(), name: String::new() };
    // Without the head of the table around it.
    build_audio_stsd(2, &c)[16..].to_vec()
}

fn build_ctts(later: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for l in later {
        match runs.last_mut() {
            Some(r) if r.1 == *l => r.0 += 1,
            _ => runs.push((1, *l)),
        }
    }
    let mut p = (runs.len() as u32).to_be_bytes().to_vec();
    for (n, l) in runs {
        p.extend_from_slice(&n.to_be_bytes());
        p.extend_from_slice(&l.to_be_bytes());
    }
    make_full_box(b"ctts", 0, 0, &p)
}

fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let total = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

fn make_full_box(fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.push(((flags >> 16) & 0xFF) as u8);
    body.push(((flags >> 8) & 0xFF) as u8);
    body.push((flags & 0xFF) as u8);
    body.extend_from_slice(payload);
    make_box(fourcc, &body)
}

fn build_ftyp(codec: Codec) -> Vec<u8> {
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(b"isom");
    payload.extend_from_slice(&0x0000_0200u32.to_be_bytes());
    payload.extend_from_slice(b"isom");
    payload.extend_from_slice(b"iso2");
    match codec {
        Codec::H264 => payload.extend_from_slice(b"avc1"),
        Codec::Hevc => payload.extend_from_slice(b"hvc1"),
        Codec::Av1 => payload.extend_from_slice(b"av01"),
    }
    payload.extend_from_slice(b"mp41");
    make_box(b"ftyp", &payload)
}

fn build_mvhd(duration_ms: u64, next_track_id: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(112);
    p.extend_from_slice(&0u64.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u64.to_be_bytes()); // modification_time
    p.extend_from_slice(&MOVIE_TIMESCALE.to_be_bytes());
    p.extend_from_slice(&duration_ms.to_be_bytes());
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    p.extend_from_slice(&[0u8; 10]); // reserved
                                     // Unity matrix
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    p.extend_from_slice(&[0u8; 24]); // pre_defined
    p.extend_from_slice(&next_track_id.to_be_bytes());
    make_full_box(b"mvhd", 1, 0, &p)
}

fn build_tkhd(
    track_id: u32,
    duration_ms: u64,
    width: u32,
    height: u32,
    is_audio: bool,
    enabled: bool,
) -> Vec<u8> {
    let mut p = Vec::with_capacity(96);
    p.extend_from_slice(&0u64.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u64.to_be_bytes()); // modification_time
    p.extend_from_slice(&track_id.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    p.extend_from_slice(&duration_ms.to_be_bytes());
    p.extend_from_slice(&[0u8; 8]); // reserved
    p.extend_from_slice(&0u16.to_be_bytes()); // layer
    p.extend_from_slice(&(if is_audio { 1u16 } else { 0u16 }).to_be_bytes()); // alternate_group
    p.extend_from_slice(&(if is_audio { 0x0100u16 } else { 0u16 }).to_be_bytes()); // volume
    p.extend_from_slice(&0u16.to_be_bytes()); // reserved
                                              // Unity matrix
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0x4000_0000u32.to_be_bytes());
    p.extend_from_slice(&(width << 16).to_be_bytes());
    p.extend_from_slice(&(height << 16).to_be_bytes());
    let flags = if enabled { 0x0000_0003 } else { 0x0000_0002 };
    make_full_box(b"tkhd", 1, flags, &p)
}

fn build_mdhd(timescale: u32, duration: u64) -> Vec<u8> {
    let mut p = Vec::with_capacity(32);
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes());
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&0x55C4u16.to_be_bytes()); // 'und'
    p.extend_from_slice(&0u16.to_be_bytes());
    make_full_box(b"mdhd", 1, 0, &p)
}

fn build_hdlr(handler_type: &[u8; 4], name: &str) -> Vec<u8> {
    let mut p = Vec::with_capacity(32 + name.len());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(handler_type);
    p.extend_from_slice(&[0u8; 12]);
    p.extend_from_slice(name.as_bytes());
    p.push(0);
    make_full_box(b"hdlr", 0, 0, &p)
}

fn build_vmhd() -> Vec<u8> {
    make_full_box(b"vmhd", 0, 1, &[0u8; 8])
}

fn build_smhd() -> Vec<u8> {
    make_full_box(b"smhd", 0, 0, &[0u8; 4])
}

fn build_dinf() -> Vec<u8> {
    let url = make_full_box(b"url ", 0, 1, &[]);
    let mut dref = Vec::with_capacity(8 + url.len());
    dref.extend_from_slice(&1u32.to_be_bytes());
    dref.extend_from_slice(&url);
    make_box(b"dinf", &make_full_box(b"dref", 0, 0, &dref))
}

fn build_audio_trak(
    track_id: u32,
    duration_ms: u64,
    shift_ms: u64,
    ticks: u64,
    track: &AudioTrackState,
    is_primary_audio: bool,
) -> Vec<u8> {
    let mut trak = Vec::with_capacity(1024);
    trak.extend_from_slice(&build_tkhd(
        track_id,
        duration_ms + shift_ms,
        0,
        0,
        true,
        is_primary_audio,
    ));
    trak.extend_from_slice(&build_edts(shift_ms, duration_ms));

    let mut mdia = Vec::with_capacity(768);
    mdia.extend_from_slice(&build_mdhd(track.config.sample_rate, ticks));
    mdia.extend_from_slice(&build_hdlr(b"soun", &track.config.name));

    let mut minf = Vec::with_capacity(512);
    minf.extend_from_slice(&build_smhd());
    minf.extend_from_slice(&build_dinf());

    let mut stbl = Vec::with_capacity(512);
    stbl.extend_from_slice(&build_audio_stsd(track_id, &track.config));
    stbl.extend_from_slice(&build_stts(&track.samples, 1024));
    stbl.extend_from_slice(&build_stsc_one_per_chunk());
    stbl.extend_from_slice(&build_stsz(&track.samples));
    stbl.extend_from_slice(&build_co64(&track.samples));
    minf.extend_from_slice(&make_box(b"stbl", &stbl));

    mdia.extend_from_slice(&make_box(b"minf", &minf));
    trak.extend_from_slice(&make_box(b"mdia", &mdia));
    make_box(b"trak", &trak)
}

fn build_audio_stsd(track_id: u32, cfg: &AudioTrackConfig) -> Vec<u8> {
    let esds = build_esds(track_id as u16, &cfg.audio_specific_config);
    let mut entry = Vec::with_capacity(32 + esds.len());
    entry.extend_from_slice(&[0u8; 6]); // reserved
    entry.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    entry.extend_from_slice(&[0u8; 8]); // reserved
    entry.extend_from_slice(&cfg.channels.to_be_bytes());
    entry.extend_from_slice(&16u16.to_be_bytes()); // sampleSize
    entry.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
    entry.extend_from_slice(&0u16.to_be_bytes()); // reserved
    entry.extend_from_slice(&(cfg.sample_rate << 16).to_be_bytes());
    entry.extend_from_slice(&esds);

    let mut stsd = Vec::with_capacity(16 + entry.len());
    stsd.extend_from_slice(&1u32.to_be_bytes());
    stsd.extend_from_slice(&make_box(b"mp4a", &entry));
    make_full_box(b"stsd", 0, 0, &stsd)
}

fn build_esds(es_id: u16, asc: &[u8]) -> Vec<u8> {
    let dec_spec_len = asc.len();
    let dec_cfg_len = 13 + 2 + dec_spec_len;
    let es_len = 3 + 2 + dec_cfg_len + 3;

    let mut p = Vec::with_capacity(es_len + 4);
    p.push(0x03); // ES_DescrTag
    p.push(es_len as u8);
    p.extend_from_slice(&es_id.to_be_bytes()); // ES_ID
    p.push(0x00); // flags

    p.push(0x04); // DecoderConfigDescrTag
    p.push(dec_cfg_len as u8);
    p.push(0x40); // objectTypeIndication = MPEG-4 Audio
    p.push(0x15); // streamType = audio
    p.extend_from_slice(&[0x00, 0x00, 0x00]); // bufferSizeDB
    p.extend_from_slice(&192_000u32.to_be_bytes()); // maxBitrate
    p.extend_from_slice(&192_000u32.to_be_bytes()); // avgBitrate

    p.push(0x05); // DecSpecificInfoTag
    p.push(dec_spec_len as u8);
    p.extend_from_slice(asc);

    p.push(0x06); // SLConfigDescrTag
    p.push(0x01);
    p.push(0x02);
    make_full_box(b"esds", 0, 0, &p)
}

fn total(samples: &[SampleEntry], last: u32) -> u64 {
    samples.iter().map(|s| u64::from(if s.duration == 0 { last } else { s.duration })).sum()
}

fn build_edts(shift_ms: u64, duration_ms: u64) -> Vec<u8> {
    if shift_ms == 0 {
        return Vec::new();
    }
    edit_list(&[(shift_ms, -1), (duration_ms, 0)])
}

/// Each entry is how long something is shown, and from where; from -1 there is nothing.
fn edit_list(list: &[(u64, i64)]) -> Vec<u8> {
    if list.is_empty() {
        return Vec::new();
    }
    let mut p = (list.len() as u32).to_be_bytes().to_vec();
    for (length, from) in list {
        p.extend_from_slice(&length.to_be_bytes());
        p.extend_from_slice(&from.to_be_bytes());
        p.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    }
    make_box(b"edts", &make_full_box(b"elst", 1, 0, &p))
}

fn build_stts(samples: &[SampleEntry], last: u32) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for s in samples {
        let d = if s.duration == 0 { last } else { s.duration };
        if let Some(run) = runs.last_mut() {
            if run.1 == d {
                run.0 += 1;
                continue;
            }
        }
        runs.push((1, d));
    }
    let mut p = Vec::with_capacity(4 + runs.len() * 8);
    p.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for (count, delta) in runs {
        p.extend_from_slice(&count.to_be_bytes());
        p.extend_from_slice(&delta.to_be_bytes());
    }
    make_full_box(b"stts", 0, 0, &p)
}

fn build_stss(samples: &[SampleEntry]) -> Vec<u8> {
    let sync: Vec<u32> = samples
        .iter()
        .enumerate()
        .filter(|(_, s)| s.is_sync)
        .map(|(i, _)| (i + 1) as u32)
        .collect();
    let mut p = Vec::with_capacity(4 + sync.len() * 4);
    p.extend_from_slice(&(sync.len() as u32).to_be_bytes());
    for idx in sync {
        p.extend_from_slice(&idx.to_be_bytes());
    }
    make_full_box(b"stss", 0, 0, &p)
}

fn build_stsc_one_per_chunk() -> Vec<u8> {
    let mut p = Vec::with_capacity(16);
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(&1u32.to_be_bytes()); // first_chunk
    p.extend_from_slice(&1u32.to_be_bytes()); // samples_per_chunk
    p.extend_from_slice(&1u32.to_be_bytes()); // sample_description_index
    make_full_box(b"stsc", 0, 0, &p)
}

fn build_stsz(samples: &[SampleEntry]) -> Vec<u8> {
    let mut p = Vec::with_capacity(8 + samples.len() * 4);
    p.extend_from_slice(&0u32.to_be_bytes()); // variable sizes
    p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for s in samples {
        p.extend_from_slice(&s.size.to_be_bytes());
    }
    make_full_box(b"stsz", 0, 0, &p)
}

fn build_co64(samples: &[SampleEntry]) -> Vec<u8> {
    let mut p = Vec::with_capacity(4 + samples.len() * 8);
    p.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for s in samples {
        p.extend_from_slice(&s.offset.to_be_bytes());
    }
    make_full_box(b"co64", 0, 0, &p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Format;
    use crate::storage::create_muxer;

    fn config(tracks: usize) -> MuxConfig {
        MuxConfig {
            format: Format::Mp4,
            codec: Codec::H264,
            width: 1280,
            height: 720,
            fps_num: 60,
            fps_den: 1,
            video_codec_config: vec![0, 0, 0, 1, 0x67, 0x64, 0x00, 0x20, 0, 0, 0, 1, 0x68, 0xEE],
            audio_tracks: (0..tracks)
                .map(|n| AudioTrackConfig {
                    sample_rate: 48_000,
                    channels: 2,
                    audio_specific_config: vec![0x11, 0x90],
                    name: format!("t{n}"),
                })
                .collect(),
        }
    }

    fn put(m: &mut dyn Muxer, track: u8, pts: u64) {
        let data = if track == 0 { vec![0, 0, 0, 1, 0x65, 0x88] } else { vec![0x21, 0x10] };
        m.write(&Packet { track, key: true, pts, data }, pts).unwrap();
    }

    fn at(raw: &[u8], name: &[u8; 4]) -> usize {
        raw.windows(4).position(|w| w == name).unwrap()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("bobina-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn half_an_hour_stays_in_sync() {
        let d = dir("sync");
        let mut m = Mp4Muxer::create(&d.join("a.mp4"), config(1)).unwrap();
        for i in 0..108_000u64 {
            put(&mut m, 0, i * 10_000_000 / 60);
        }
        for i in 0..84_375u64 {
            put(&mut m, 1, i * 1024 * 10_000_000 / 48_000);
        }
        let v = total(&m.video_samples, m.default_video_sample_dur) as f64 / 90_000.0;
        let a = total(&m.audio_tracks[0].samples, 1024) as f64 / 48_000.0;
        assert!((v - a).abs() < 0.002, "{v} {a}");
        drop(m);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_track_that_starts_later_gets_an_edit() {
        let d = dir("edit");
        let p = d.join("a.mp4");
        let mut m = create_muxer(&p, config(1)).unwrap();
        put(&mut *m, 0, 0);
        put(&mut *m, 1, 500_000);
        put(&mut *m, 0, 166_667);
        m.finish().unwrap();
        let raw = std::fs::read(&p).unwrap();
        assert_eq!(raw.windows(4).filter(|w| *w == b"elst").count(), 1);
        let e = at(&raw, b"elst");
        assert_eq!(&raw[e + 12..e + 20], &50u64.to_be_bytes());
        assert_eq!(&raw[e + 20..e + 28], &(-1i64).to_be_bytes());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_interrupted_file_is_closed_from_its_index() {
        let d = dir("crash");
        let p = d.join("a.mp4");
        let mut m = Mp4Muxer::create(&p, config(1)).unwrap();
        m.index = d.join("i").join("a.idx");
        std::fs::create_dir_all(d.join("i")).unwrap();
        for i in 0..10 {
            put(&mut m, 0, i * 166_667);
        }
        m.checkpoint().unwrap();
        for i in 10..14 {
            put(&mut m, 0, i * 166_667);
        }
        drop(m); // no finish: the frames after the checkpoint are lost, the rest must play
        assert_eq!(recover_in(&d.join("i")), 1);
        let raw = std::fs::read(&p).unwrap();
        let s = at(&raw, b"stsz");
        assert_eq!(&raw[s + 12..s + 16], &10u32.to_be_bytes());
        let mdat = at(&raw, b"mdat");
        let size = u64::from_be_bytes(raw[mdat + 4..mdat + 12].try_into().unwrap());
        assert_eq!(at(&raw, b"moov") as u64, mdat as u64 - 4 + size + 4);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// With BOBINA_STREAMS set to a folder with v.h264, v.hevc, v.obu.ivf and a.adts, writes real files there.
    #[test]
    fn real_streams() {
        let Some(d) = std::env::var_os("BOBINA_STREAMS").map(PathBuf::from) else { return };
        let raw = std::fs::read(d.join("a.adts")).unwrap();
        let mut sound = Vec::new();
        let mut i = 0;
        while i + 7 < raw.len() {
            let n = (raw[i + 3] as usize & 3) << 11 | (raw[i + 4] as usize) << 3 | raw[i + 5] as usize >> 5;
            sound.push(raw[i + 7..i + n].to_vec());
            i += n;
        }
        for (codec, name) in [(Codec::H264, "v.h264"), (Codec::Hevc, "v.hevc"), (Codec::Av1, "v.ivf")] {
            let raw = std::fs::read(d.join(name)).unwrap();
            let mut frames: Vec<(Vec<u8>, bool)> = Vec::new();
            if codec == Codec::Av1 {
                let mut i = 32;
                while i < raw.len() {
                    let n = u32::from_le_bytes(raw[i..i + 4].try_into().unwrap()) as usize;
                    let f = raw[i + 12..i + 12 + n].to_vec();
                    let key = f.len() > 3 && f[2] >> 3 == 1;
                    frames.push((f, key));
                    i += 12 + n;
                }
            } else {
                // Every frame starts with an access unit delimiter.
                let aud: &[u8] = if codec == Codec::H264 { &[0, 0, 0, 1, 9] } else { &[0, 0, 0, 1, 0x46] };
                let mut at: Vec<usize> = raw.windows(5).enumerate().filter(|w| w.1 == aud).map(|w| w.0).collect();
                at.push(raw.len());
                for w in at.windows(2) {
                    let f = &raw[w[0]..w[1]];
                    let key = crate::storage::split_annex_b_nals(f)
                        .iter()
                        .any(|n| if codec == Codec::H264 { n[0] & 31 == 5 } else { matches!(n[0] >> 1 & 63, 19 | 20) });
                    frames.push((f.to_vec(), key));
                }
            }
            let head = if codec == Codec::Av1 {
                let f = &frames[0].0;
                f[2..4 + f[3] as usize].to_vec()
            } else {
                frames[0].0.clone()
            };
            for format in Format::ALL {
                let c = MuxConfig { format, codec, width: 640, height: 360, video_codec_config: head.clone(), ..config(1) };
                let mut m = create_muxer(&d.join(format!("{}.{}", codec.label(), format.ext())), c).unwrap();
                let mut a = sound.iter().enumerate().peekable();
                for (n, (data, key)) in frames.iter().enumerate() {
                    let pts = n as u64 * 10_000_000 / 60;
                    m.write(&Packet { track: 0, key: *key, pts, data: data.clone() }, pts).unwrap();
                    // The sound comes 100 ms behind the picture, as it does live.
                    while let Some((k, s)) = a.next_if(|(k, _)| *k as u64 * 1024 * 10_000_000 / 48_000 + 1_000_000 < pts) {
                        let t = k as u64 * 1024 * 10_000_000 / 48_000;
                        m.write(&Packet { track: 1, key: true, pts: t, data: s.clone() }, t).unwrap();
                    }
                }
                m.finish().unwrap();
            }
        }
    }
}
