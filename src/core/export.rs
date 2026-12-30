//! Clip export: remux buffered segments into an MP4 (H.264 + AAC) without re-encoding.
//! Streams one segment at a time, so RAM stays flat however long the clip is.

use crate::core::TICKS_PER_SEC;
use crate::core::recorder::ClipJob;
use crate::core::segment::{Sample, Track, read_segment};
use anyhow::{Context, Result, bail};
use bytes::Bytes;
use mp4::{
    AacConfig, AudioObjectType, AvcConfig, ChannelConfig, MediaConfig, Mp4Config, Mp4Sample,
    Mp4Writer, SampleFreqIndex, TrackConfig, TrackType,
};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

pub const AUDIO_RATE: u32 = 48_000;
pub const AAC_FRAME_SAMPLES: i64 = 1024;
pub const AUDIO_KBPS: u32 = 160;
/// One AAC frame in 100 ns units.
pub const AAC_FRAME_TICKS: i64 = AAC_FRAME_SAMPLES * TICKS_PER_SEC / AUDIO_RATE as i64;
const VIDEO_TIMESCALE: u32 = 90_000;
const VIDEO_TRACK: u32 = 1;
const AUDIO_TRACK: u32 = 2;

#[derive(Debug, Default, PartialEq)]
pub struct ExportStats {
    pub video_frames: u32,
    pub audio_frames: u32,
    pub secs: f64,
}

fn to_timescale(ticks: i64, timescale: u32) -> i64 {
    // Round to nearest; i128 avoids overflow on long recordings.
    ((ticks as i128 * timescale as i128 + TICKS_PER_SEC as i128 / 2) / TICKS_PER_SEC as i128) as i64
}

/// Holds back one sample per track so its duration can be computed from the next one's
/// timestamp, which keeps track lengths exact even if the encoder skipped a frame.
struct TrackOut {
    id: u32,
    timescale: u32,
    base: i64,
    pending: Option<(i64, Sample)>,
    count: u32,
    end: i64,
}

impl TrackOut {
    fn new(id: u32, timescale: u32, base: i64) -> Self {
        TrackOut {
            id,
            timescale,
            base,
            pending: None,
            count: 0,
            end: 0,
        }
    }

    fn push(&mut self, w: &mut Mp4Writer<BufWriter<File>>, s: Sample) -> Result<()> {
        let t = to_timescale(s.pts - self.base, self.timescale).max(self.end);
        if let Some((pt, prev)) = self.pending.take() {
            self.write(w, pt, t - pt, prev)?;
        }
        self.pending = Some((t, s));
        Ok(())
    }

    fn finish(&mut self, w: &mut Mp4Writer<BufWriter<File>>) -> Result<()> {
        if let Some((pt, prev)) = self.pending.take() {
            let dur = to_timescale(prev.duration, self.timescale);
            self.write(w, pt, dur, prev)?;
        }
        Ok(())
    }

    fn write(
        &mut self,
        w: &mut Mp4Writer<BufWriter<File>>,
        t: i64,
        dur: i64,
        s: Sample,
    ) -> Result<()> {
        let dur = dur.clamp(1, u32::MAX as i64);
        w.write_sample(
            self.id,
            &Mp4Sample {
                start_time: t as u64,
                duration: dur as u32,
                rendering_offset: 0,
                is_sync: s.keyframe,
                bytes: Bytes::from(s.data),
            },
        )?;
        self.count += 1;
        self.end = t + dur;
        Ok(())
    }
}

/// Write `job` to `out`. The file appears under its final name only when complete.
pub fn export_clip(job: &ClipJob, out: &Path) -> Result<ExportStats> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let part = out.with_extension("mp4.part");
    let result = write_mp4(job, &part);
    match result {
        Ok(stats) => {
            std::fs::rename(&part, out)
                .with_context(|| format!("renaming to {}", out.display()))?;
            Ok(stats)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e)
        }
    }
}

fn write_mp4(job: &ClipJob, path: &Path) -> Result<ExportStats> {
    let file = File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let config = Mp4Config {
        major_brand: str::parse("isom")?,
        minor_version: 512,
        compatible_brands: vec![
            str::parse("isom")?,
            str::parse("iso2")?,
            str::parse("avc1")?,
            str::parse("mp41")?,
        ],
        // Divides evenly by video frames, which the mp4 crate rounds down one by one.
        timescale: VIDEO_TIMESCALE,
    };
    let mut w = Mp4Writer::write_start(BufWriter::with_capacity(1 << 20, file), &config)?;
    w.add_track(&TrackConfig {
        track_type: TrackType::Video,
        timescale: VIDEO_TIMESCALE,
        language: "und".into(),
        media_conf: MediaConfig::AvcConfig(AvcConfig {
            width: job.video.width as u16,
            height: job.video.height as u16,
            seq_param_set: job.video.sps.clone(),
            pic_param_set: job.video.pps.clone(),
        }),
    })?;
    w.add_track(&TrackConfig {
        track_type: TrackType::Audio,
        timescale: AUDIO_RATE,
        language: "und".into(),
        media_conf: MediaConfig::AacConfig(AacConfig {
            bitrate: AUDIO_KBPS * 1000,
            profile: AudioObjectType::AacLowComplexity,
            freq_index: SampleFreqIndex::Freq48000,
            chan_conf: ChannelConfig::Stereo,
        }),
    })?;

    let mut video = TrackOut::new(VIDEO_TRACK, VIDEO_TIMESCALE, job.start_pts);
    let mut audio = TrackOut::new(AUDIO_TRACK, AUDIO_RATE, job.start_pts);
    let mut started = false;
    let mut last_video = i64::MIN;
    let mut last_audio = i64::MIN;
    // Audio frame that starts within half a frame before the clip still lines up best.
    let audio_from = job.start_pts - AAC_FRAME_TICKS / 2;

    for seg in &job.segments {
        let samples = read_segment(&seg.path)
            .with_context(|| format!("reading buffer segment {}", seg.path.display()))?;
        for s in samples {
            match s.track {
                Track::Video => {
                    if s.pts < job.start_pts || s.pts >= job.end_pts || s.pts <= last_video {
                        continue;
                    }
                    if !started {
                        if !s.keyframe {
                            continue;
                        }
                        started = true;
                    }
                    last_video = s.pts;
                    video.push(&mut w, s)?;
                }
                Track::Audio => {
                    if s.pts < audio_from || s.pts >= job.end_pts || s.pts <= last_audio {
                        continue;
                    }
                    last_audio = s.pts;
                    audio.push(&mut w, s)?;
                }
            }
        }
    }
    video.finish(&mut w)?;
    audio.finish(&mut w)?;
    if video.count == 0 {
        bail!("no video in the selected range");
    }
    w.write_end()?;
    let mut out = w.into_writer();
    std::io::Write::flush(&mut out)?;
    out.into_inner().map_err(|e| e.into_error())?.sync_all()?;

    Ok(ExportStats {
        video_frames: video.count,
        audio_frames: audio.count,
        secs: video.end as f64 / VIDEO_TIMESCALE as f64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::Mode;
    use crate::core::recorder::Recorder;
    use crate::core::recorder::tests::{FRAME, feed, temp_dir};
    use mp4::Mp4Reader;
    use std::io::BufReader;

    fn read_back(path: &Path) -> Mp4Reader<BufReader<File>> {
        let f = File::open(path).unwrap();
        let size = f.metadata().unwrap().len();
        Mp4Reader::read_header(BufReader::new(f), size).unwrap()
    }

    #[test]
    fn exports_a_playable_structure() {
        let dir = temp_dir("export");
        let mut rec = Recorder::new(&dir.join("buf"), 30, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        feed(&mut rec, 0, 40);
        let job = rec.clip_last().unwrap();
        let out = dir.join("clips").join("clip.mp4");
        let stats = export_clip(&job, &out).unwrap();

        assert!(out.exists());
        assert!(!out.with_extension("mp4.part").exists());
        let frames = ((job.end_pts - job.start_pts) / FRAME) as u32;
        assert_eq!(stats.video_frames, frames);
        assert!(
            (stats.secs - job.duration_secs()).abs() < 0.02,
            "{} vs {}",
            stats.secs,
            job.duration_secs()
        );
        // ~46.9 AAC frames per second; the last ~50 ms of audio has not arrived yet.
        let expected_audio = job.duration_secs() * 48_000.0 / 1024.0;
        assert!(
            (stats.audio_frames as f64 - expected_audio).abs() <= 4.0,
            "{}",
            stats.audio_frames
        );

        let mut r = read_back(&out);
        assert_eq!(r.tracks().len(), 2);
        let v = r.tracks().get(&1).unwrap();
        assert_eq!(v.track_type().unwrap(), TrackType::Video);
        assert_eq!((v.width(), v.height()), (1920, 1080));
        assert_eq!(v.sample_count(), frames);
        let a = r.tracks().get(&2).unwrap();
        assert_eq!(a.track_type().unwrap(), TrackType::Audio);
        assert_eq!(a.sample_freq_index().unwrap(), SampleFreqIndex::Freq48000);
        assert_eq!(a.sample_count(), stats.audio_frames);

        // Players such as QuickTime stop at the header length, not at the last frame.
        let header_secs = |ticks: u64| ticks as f64 / r.moov.mvhd.timescale as f64;
        for track in &r.moov.traks {
            let secs = header_secs(track.tkhd.duration);
            assert!((secs - stats.secs).abs() < 0.1, "track header: {secs}");
        }
        assert!(header_secs(r.moov.mvhd.duration) >= stats.secs - 0.001);

        // First sample is a keyframe at t=0 with our AVCC payload.
        let s = r.read_sample(1, 1).unwrap().unwrap();
        assert!(s.is_sync);
        assert_eq!(s.start_time, 0);
        assert_eq!(&s.bytes[4..5], &[0x65]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn continuous_clips_line_up_back_to_back() {
        let dir = temp_dir("export-cont");
        let mut rec = Recorder::new(&dir.join("buf"), 30, Mode::Continuous).unwrap();
        rec.start_stream(1280, 720);
        let jobs = feed(&mut rec, 0, 64);
        assert_eq!(jobs.len(), 2);
        let mut total = 0;
        for (i, job) in jobs.iter().enumerate() {
            let stats = export_clip(job, &dir.join(format!("{i}.mp4"))).unwrap();
            assert_eq!(stats.video_frames, 1800);
            assert!(
                (stats.audio_frames as i64 - 1406).abs() <= 2,
                "{}",
                stats.audio_frames
            );
            total += stats.audio_frames;
        }
        // No audio frame lost or duplicated at the boundary.
        assert!((total as i64 - 2812).abs() <= 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_segment_fails_cleanly() {
        let dir = temp_dir("export-missing");
        let mut rec = Recorder::new(&dir.join("buf"), 30, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        feed(&mut rec, 0, 10);
        let job = rec.clip_last().unwrap();
        std::fs::remove_file(&job.segments[0].path).unwrap();
        let out = dir.join("clip.mp4");
        assert!(export_clip(&job, &out).is_err());
        assert!(!out.exists());
        assert!(!out.with_extension("mp4.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timescale_conversion_rounds() {
        assert_eq!(to_timescale(TICKS_PER_SEC, 90_000), 90_000);
        assert_eq!(to_timescale(FRAME, 90_000), 1500);
        assert_eq!(to_timescale(AAC_FRAME_TICKS, 48_000), 1024);
        assert_eq!(to_timescale(-AAC_FRAME_TICKS / 2, 48_000).max(0), 0);
    }
}
