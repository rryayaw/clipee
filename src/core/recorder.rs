//! The rolling buffer: turns the encoded sample stream into ~2 s segment files on disk,
//! deletes segments that fall out of the clip window, and decides which segments make up
//! a clip (hotkey mode) or the next back-to-back clip (continuous mode).

use crate::core::TICKS_PER_SEC;
use crate::core::annexb;
use crate::core::config::Mode;
use crate::core::segment::{Sample, SegmentWriter, Track};
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

/// Segments are cut at the first keyframe after this much video (encoder GOP = 2 s).
pub const SEGMENT_TARGET: i64 = 2 * TICKS_PER_SEC;
/// Continuous mode does not write a final clip shorter than this on stop.
pub const MIN_REMAINDER: i64 = TICKS_PER_SEC;
/// Frame timestamps are rounded to 100 ns, so "2 s" of 60 fps video is a hair short.
/// Length comparisons allow this much slack.
const SLACK: i64 = TICKS_PER_SEC / 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoParams {
    pub width: u32,
    pub height: u32,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

/// One segment file. The file is deleted when the last reference is dropped, so a clip
/// export that still holds the segment keeps it alive after the buffer moves on.
#[derive(Debug)]
pub struct Segment {
    pub path: PathBuf,
    pub start_pts: i64,
    end_pts: AtomicI64,
}

impl Segment {
    pub fn end_pts(&self) -> i64 {
        self.end_pts.load(Ordering::Relaxed)
    }
}

impl Drop for Segment {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Everything needed to write one clip file. Samples with `start_pts <= pts < end_pts`
/// are included (audio may start up to half a frame early to line up with video).
#[derive(Debug)]
pub struct ClipJob {
    pub segments: Vec<Arc<Segment>>,
    pub start_pts: i64,
    pub end_pts: i64,
    pub video: VideoParams,
}

impl ClipJob {
    pub fn duration_secs(&self) -> f64 {
        (self.end_pts - self.start_pts) as f64 / TICKS_PER_SEC as f64
    }
}

pub struct Recorder {
    dir: PathBuf,
    segments: VecDeque<Arc<Segment>>,
    /// Writer for `segments.back()`.
    writer: Option<SegmentWriter>,
    next_id: u64,
    retention: i64,
    mode: Mode,
    size: Option<(u32, u32)>,
    params: Option<VideoParams>,
    /// End time of the newest video sample written.
    last_video_end: i64,
    /// Continuous mode: start of the next clip.
    cursor: Option<i64>,
    /// Continuous mode: end of a clip that is due, written one segment later so that
    /// late-arriving audio for its last moments is already on disk.
    pending_end: Option<i64>,
}

impl Recorder {
    /// `dir` is emptied of stale segment files left by a previous crash.
    pub fn new(dir: &Path, clip_secs: u32, mode: Mode) -> io::Result<Recorder> {
        std::fs::create_dir_all(dir)?;
        for entry in std::fs::read_dir(dir)?.flatten() {
            let p = entry.path();
            if p.extension().is_some_and(|e| e == "seg") {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(Recorder {
            dir: dir.to_path_buf(),
            segments: VecDeque::new(),
            writer: None,
            next_id: 0,
            retention: clip_secs as i64 * TICKS_PER_SEC,
            mode,
            size: None,
            params: None,
            last_video_end: 0,
            cursor: None,
            pending_end: None,
        })
    }

    #[cfg(test)]
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Seconds of footage currently buffered.
    #[cfg(test)]
    pub fn buffered_secs(&self) -> f64 {
        match self.segments.front() {
            Some(first) => (self.last_video_end - first.start_pts) as f64 / TICKS_PER_SEC as f64,
            None => 0.0,
        }
    }

    #[cfg(test)]
    pub fn segment_count(&self) -> usize {
        self.segments.len()
    }

    pub fn set_clip_secs(&mut self, secs: u32) {
        self.retention = secs as i64 * TICKS_PER_SEC;
    }

    /// Switching away from continuous mode saves what was recorded since the last clip.
    pub fn set_mode(&mut self, mode: Mode) -> Option<ClipJob> {
        if mode == self.mode {
            return None;
        }
        let job = self.continuous_remainder();
        self.mode = mode;
        self.cursor = None;
        self.pending_end = None;
        if mode == Mode::Continuous {
            self.cursor = self.segments.back().map(|s| s.start_pts);
        }
        job
    }

    /// A new video pipeline started (e.g. monitor changed): the old footage cannot be
    /// joined with the new, so the buffer is cleared (continuous mode saves it first).
    pub fn start_stream(&mut self, width: u32, height: u32) -> Option<ClipJob> {
        let job = self.finish();
        self.size = Some((width, height));
        job
    }

    /// Stop: in continuous mode returns the final partial clip. Clears the buffer.
    pub fn finish(&mut self) -> Option<ClipJob> {
        let job = self.continuous_remainder();
        self.clear();
        job
    }

    fn clear(&mut self) {
        self.writer = None;
        self.segments.clear();
        self.params = None;
        self.cursor = None;
        self.pending_end = None;
    }

    fn continuous_remainder(&mut self) -> Option<ClipJob> {
        if self.mode != Mode::Continuous {
            return None;
        }
        let start = self.cursor?;
        let end = self.last_video_end;
        if end - start < MIN_REMAINDER {
            return None;
        }
        self.flush();
        self.job(start, end)
    }

    fn flush(&mut self) {
        if let Some(w) = self.writer.as_mut() {
            let _ = w.flush();
        }
    }

    fn job(&self, start: i64, end: i64) -> Option<ClipJob> {
        let video = self.params.clone()?;
        let mut segments: Vec<Arc<Segment>> = self
            .segments
            .iter()
            .filter(|s| s.start_pts < end && s.end_pts() > start)
            .cloned()
            .collect();
        // Include the segment right after the range: it may hold late audio.
        if let Some(after) = self.segments.iter().find(|s| s.start_pts >= end) {
            segments.push(after.clone());
        }
        if segments.is_empty() {
            return None;
        }
        Some(ClipJob {
            segments,
            start_pts: start,
            end_pts: end,
            video,
        })
    }

    /// Hotkey: the last `clip_secs` seconds, starting at a keyframe at or before that point
    /// (so the clip is up to one segment longer than asked, never shorter).
    pub fn clip_last(&mut self) -> Option<ClipJob> {
        let end = self.last_video_end;
        let target = end - self.retention + SLACK;
        let start = self
            .segments
            .iter()
            .rev()
            .find(|s| s.start_pts <= target)
            .or(self.segments.front())?
            .start_pts;
        self.flush();
        self.job(start, end)
    }

    /// Add one encoded sample. Video data must be Annex B (as the encoder emits it); it
    /// is converted to AVCC here. Returns a clip to save when continuous mode has one due.
    pub fn push(&mut self, sample: Sample) -> io::Result<Option<ClipJob>> {
        match sample.track {
            Track::Video => self.push_video(sample),
            Track::Audio => {
                if let Some(w) = self.writer.as_mut() {
                    w.write(&sample)?;
                }
                Ok(None)
            }
        }
    }

    fn push_video(&mut self, mut sample: Sample) -> io::Result<Option<ClipJob>> {
        let Some((width, height)) = self.size else {
            return Ok(None);
        };
        let is_key = sample.keyframe || annexb::contains_idr(&sample.data);
        let mut job = None;
        if is_key && let Some((sps, pps)) = annexb::find_params(&sample.data) {
            let params = VideoParams {
                width,
                height,
                sps,
                pps,
            };
            if self.params.as_ref().is_some_and(|p| *p != params) {
                // Encoder changed its stream settings mid-way: start a fresh buffer.
                job = self.finish();
            }
            self.params = Some(params);
        }
        if self.params.is_none() || (self.writer.is_none() && !is_key) {
            return Ok(job);
        }
        sample.keyframe = is_key;
        sample.data = annexb::to_avcc(&sample.data);

        let current_len = self
            .segments
            .back()
            .map_or(i64::MAX, |s| sample.pts - s.start_pts);
        if is_key
            && (self.writer.is_none() || current_len.saturating_add(SLACK) >= SEGMENT_TARGET)
            && let Some(j) = self.rotate(sample.pts)?
        {
            job = Some(j);
        }

        if let Some(w) = self.writer.as_mut() {
            w.write(&sample)?;
        }
        let end = sample.pts + sample.duration.max(0);
        self.last_video_end = end;
        if let Some(seg) = self.segments.back() {
            seg.end_pts.store(end, Ordering::Relaxed);
        }
        self.prune();
        Ok(job)
    }

    /// Close the current segment and open a new one starting at `pts`.
    fn rotate(&mut self, pts: i64) -> io::Result<Option<ClipJob>> {
        if let Some(mut w) = self.writer.take() {
            w.flush()?;
        }
        let path = self.dir.join(format!("{:010}.seg", self.next_id));
        self.next_id += 1;
        self.writer = Some(SegmentWriter::create(&path)?);
        self.segments.push_back(Arc::new(Segment {
            path,
            start_pts: pts,
            end_pts: AtomicI64::new(pts),
        }));

        if self.mode != Mode::Continuous {
            return Ok(None);
        }
        let mut job = None;
        if let Some(end) = self.pending_end.take() {
            let start = self.cursor.unwrap_or(end);
            job = self.job(start, end);
            self.cursor = Some(end);
        }
        match self.cursor {
            None => self.cursor = Some(pts),
            Some(c) if pts - c + SLACK >= self.retention => self.pending_end = Some(pts),
            Some(_) => {}
        }
        Ok(job)
    }

    /// Drop segments no clip can need any more (their files go once exports finish).
    fn prune(&mut self) {
        let target = self.last_video_end - self.retention + SLACK;
        while self.segments.len() > 2 {
            let next_start = self.segments[1].start_pts;
            let needed_by_hotkey = next_start > target;
            let needed_by_continuous =
                self.mode == Mode::Continuous && self.cursor.is_some_and(|c| next_start > c);
            if needed_by_hotkey || needed_by_continuous {
                break;
            }
            self.segments.pop_front();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::core::segment::read_segment;

    pub const FRAME: i64 = TICKS_PER_SEC / 60;
    pub const AAC_FRAME: i64 = 1024 * TICKS_PER_SEC / 48_000;

    pub fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clipee-rec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    pub fn annexb_frame(i: i64, key: bool) -> Vec<u8> {
        let mut v = Vec::new();
        if key {
            v.extend_from_slice(&[
                0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, 0, 0, 0, 1, 0x68, 0xEE, 0x3C,
            ]);
            v.extend_from_slice(&[0, 0, 0, 1, 0x65]);
        } else {
            v.extend_from_slice(&[0, 0, 0, 1, 0x41]);
        }
        v.extend_from_slice(&(i as u32).to_be_bytes());
        v
    }

    /// Feed `secs` seconds of 60 fps video (keyframe every 2 s) plus matching audio, which
    /// arrives slightly late like the real audio thread. Returns continuous-mode jobs.
    pub fn feed(rec: &mut Recorder, from_frame: i64, secs: i64) -> Vec<ClipJob> {
        let mut jobs = Vec::new();
        let mut audio_next = (from_frame * FRAME + AAC_FRAME - 1) / AAC_FRAME * AAC_FRAME;
        for i in from_frame..from_frame + secs * 60 {
            let pts = i * FRAME;
            let key = i % 120 == 0;
            let s = Sample {
                track: Track::Video,
                pts,
                duration: FRAME,
                keyframe: key,
                data: annexb_frame(i, key),
            };
            jobs.extend(rec.push(s).unwrap());
            // Audio lags ~50 ms behind video.
            while audio_next + 3 * AAC_FRAME <= pts {
                let a = Sample {
                    track: Track::Audio,
                    pts: audio_next,
                    duration: AAC_FRAME,
                    keyframe: true,
                    data: vec![0x21; 8],
                };
                jobs.extend(rec.push(a).unwrap());
                audio_next += AAC_FRAME;
            }
        }
        jobs
    }

    fn video_pts(job: &ClipJob) -> Vec<i64> {
        job.segments
            .iter()
            .flat_map(|s| read_segment(&s.path).unwrap())
            .filter(|s| s.track == Track::Video && s.pts >= job.start_pts && s.pts < job.end_pts)
            .map(|s| s.pts)
            .collect()
    }

    #[test]
    fn waits_for_stream_and_keyframe() {
        let dir = temp_dir("wait");
        let mut rec = Recorder::new(&dir, 30, Mode::Hotkey).unwrap();
        // No stream started yet: ignored.
        feed(&mut rec, 0, 1);
        assert_eq!(rec.segment_count(), 0);
        rec.start_stream(1920, 1080);
        // Starts mid-GOP: frames before the first keyframe are dropped.
        feed(&mut rec, 60, 2);
        assert_eq!(rec.segment_count(), 1);
        assert_eq!(rec.segments[0].start_pts, 120 * FRAME);
        assert!(rec.clip_last().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hotkey_clip_covers_last_n_seconds_from_a_keyframe() {
        let dir = temp_dir("hotkey");
        let mut rec = Recorder::new(&dir, 30, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        assert!(feed(&mut rec, 0, 95).is_empty());

        let job = rec.clip_last().unwrap();
        let end = 95 * 60 * FRAME;
        assert_eq!(job.end_pts, end);
        assert!(job.start_pts <= end - 30 * TICKS_PER_SEC + SLACK);
        assert!(job.start_pts > end - 30 * TICKS_PER_SEC - SEGMENT_TARGET);
        let pts = video_pts(&job);
        assert_eq!(pts.first(), Some(&job.start_pts));
        assert_eq!(pts.len() as i64, (job.end_pts - job.start_pts) / FRAME);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn buffer_is_pruned_to_the_clip_window() {
        let dir = temp_dir("prune");
        let mut rec = Recorder::new(&dir, 30, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        feed(&mut rec, 0, 300);
        assert!(
            rec.buffered_secs() >= 29.9 && rec.buffered_secs() <= 34.0,
            "{}",
            rec.buffered_secs()
        );
        let files = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(files, rec.segment_count());

        // A longer window keeps more once new footage arrives.
        rec.set_clip_secs(60);
        feed(&mut rec, 300 * 60, 60);
        assert!(rec.buffered_secs() >= 59.9 && rec.buffered_secs() <= 64.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn short_buffer_gives_whatever_is_there() {
        let dir = temp_dir("short");
        let mut rec = Recorder::new(&dir, 600, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        feed(&mut rec, 0, 10);
        let job = rec.clip_last().unwrap();
        assert_eq!(job.start_pts, 0);
        assert!((job.duration_secs() - 10.0).abs() < 0.01);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn segments_survive_while_an_export_holds_them() {
        let dir = temp_dir("hold");
        let mut rec = Recorder::new(&dir, 30, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        feed(&mut rec, 0, 40);
        let job = rec.clip_last().unwrap();
        let first = job.segments[0].path.clone();
        feed(&mut rec, 40 * 60, 60);
        assert!(first.exists(), "held by the job");
        drop(job);
        assert!(!first.exists(), "deleted once released");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn continuous_mode_emits_gapless_clips() {
        let dir = temp_dir("cont");
        let mut rec = Recorder::new(&dir, 30, Mode::Continuous).unwrap();
        rec.start_stream(1920, 1080);
        let jobs = feed(&mut rec, 0, 100);
        assert_eq!(jobs.len(), 3);
        for (k, job) in jobs.iter().enumerate() {
            assert_eq!(job.start_pts, k as i64 * 1800 * FRAME);
            assert_eq!(job.end_pts, (k as i64 + 1) * 1800 * FRAME);
            let pts = video_pts(job);
            assert_eq!(pts.len(), 30 * 60);
        }
        // Each clip also carries the late audio that landed in the following segment.
        let audio_end = jobs[0]
            .segments
            .iter()
            .flat_map(|s| read_segment(&s.path).unwrap())
            .filter(|s| s.track == Track::Audio && s.pts < jobs[0].end_pts)
            .map(|s| s.pts + s.duration)
            .max()
            .unwrap();
        assert!(audio_end >= jobs[0].end_pts);

        // Stopping writes the remainder (10 s here).
        let last = rec.finish().unwrap();
        assert_eq!(last.start_pts, 5400 * FRAME);
        assert!((last.duration_secs() - 10.0).abs() < 0.01);
        drop(jobs);
        drop(last);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "all segments cleaned up"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn leaving_continuous_mode_saves_the_partial_clip() {
        let dir = temp_dir("switch");
        let mut rec = Recorder::new(&dir, 60, Mode::Continuous).unwrap();
        rec.start_stream(1920, 1080);
        assert!(feed(&mut rec, 0, 20).is_empty());
        let job = rec.set_mode(Mode::Hotkey).unwrap();
        assert_eq!(job.start_pts, 0);
        assert_eq!(rec.mode(), Mode::Hotkey);
        // And switching back starts counting from the current segment.
        assert!(rec.set_mode(Mode::Continuous).is_none());
        assert_eq!(rec.cursor, Some(rec.segments.back().unwrap().start_pts));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_stream_clears_the_buffer() {
        let dir = temp_dir("restart");
        let mut rec = Recorder::new(&dir, 30, Mode::Hotkey).unwrap();
        rec.start_stream(1920, 1080);
        feed(&mut rec, 0, 10);
        assert!(rec.start_stream(2560, 1440).is_none());
        assert_eq!(rec.segment_count(), 0);
        assert!(rec.clip_last().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_segments_are_removed_on_start() {
        let dir = temp_dir("stale");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("0000000001.seg"), b"x").unwrap();
        std::fs::write(dir.join("keep.txt"), b"x").unwrap();
        Recorder::new(&dir, 30, Mode::Hotkey).unwrap();
        assert!(!dir.join("0000000001.seg").exists());
        assert!(dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
