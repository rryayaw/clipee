//! Mixes system audio (loopback) and the microphone into one 48 kHz stereo stream, cut
//! into 1024-frame blocks for the AAC encoder.
//!
//! Output is clock-driven: the caller asks for "all frames due up to now", and the mixer
//! fills gaps with silence. Windows loopback delivers nothing while no sound plays, so
//! without this the audio track would drift out of sync with video.

use crate::core::TICKS_PER_SEC;
use std::collections::VecDeque;

pub const RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
pub const BLOCK_FRAMES: usize = 1024;
/// A source must buffer this much before it is played (absorbs packet jitter).
const PRIME_FRAMES: usize = 960; // 20 ms
/// If a source runs this far ahead (its clock is faster than ours), drop back to PRIME.
const MAX_FRAMES: usize = 4800; // 100 ms

#[derive(Default)]
struct Source {
    buf: VecDeque<f32>,
    primed: bool,
    dropped_frames: u64,
}

impl Source {
    fn frames(&self) -> usize {
        self.buf.len() / CHANNELS
    }

    fn push(&mut self, interleaved: &[f32]) {
        let whole = interleaved.len() / CHANNELS * CHANNELS;
        self.buf.extend(&interleaved[..whole]);
    }

    fn push_silence(&mut self, frames: usize) {
        self.buf.extend(std::iter::repeat_n(0.0, frames * CHANNELS));
    }

    fn clear(&mut self) {
        self.buf.clear();
        self.primed = false;
    }

    /// Prepare to read `frames`: handle priming and overflow.
    fn begin(&mut self) {
        if self.frames() > MAX_FRAMES {
            let drop = self.frames() - PRIME_FRAMES;
            self.buf.drain(..drop * CHANNELS);
            self.dropped_frames += drop as u64;
        }
        if !self.primed && self.frames() >= PRIME_FRAMES {
            self.primed = true;
        }
    }

    /// Next stereo frame, or silence. Running dry un-primes the source.
    fn next(&mut self) -> (f32, f32) {
        if !self.primed {
            return (0.0, 0.0);
        }
        match (self.buf.pop_front(), self.buf.pop_front()) {
            (Some(l), Some(r)) => (l, r),
            _ => {
                self.primed = false;
                (0.0, 0.0)
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Block {
    /// Presentation time of the first frame, 100 ns units since recording start.
    pub pts: i64,
    /// `BLOCK_FRAMES * CHANNELS` interleaved 16-bit samples.
    pub pcm: Vec<i16>,
}

pub struct Mixer {
    system: Source,
    mic: Source,
    mic_gain: f32,
    /// Frames mixed so far (including any in `partial`).
    mixed: u64,
    /// Frames already handed out as blocks.
    emitted: u64,
    partial: Vec<i16>,
    /// Recording-clock time of frame 0.
    start_pts: i64,
}

fn to_i16(x: f32) -> i16 {
    (x.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

impl Mixer {
    pub fn new(start_pts: i64) -> Mixer {
        Mixer {
            system: Source::default(),
            mic: Source::default(),
            mic_gain: 1.0,
            mixed: 0,
            emitted: 0,
            partial: Vec::with_capacity(BLOCK_FRAMES * CHANNELS),
            start_pts,
        }
    }

    pub fn set_mic_volume(&mut self, percent: u32) {
        self.mic_gain = percent as f32 / 100.0;
    }

    pub fn push_system(&mut self, interleaved: &[f32]) {
        self.system.push(interleaved);
    }

    pub fn push_system_silence(&mut self, frames: usize) {
        self.system.push_silence(frames);
    }

    pub fn push_mic(&mut self, interleaved: &[f32]) {
        self.mic.push(interleaved);
    }

    pub fn push_mic_silence(&mut self, frames: usize) {
        self.mic.push_silence(frames);
    }

    /// Forget buffered audio from a device that was closed or switched.
    pub fn reset_system(&mut self) {
        self.system.clear();
    }

    pub fn reset_mic(&mut self) {
        self.mic.clear();
    }

    pub fn dropped_frames(&self) -> u64 {
        self.system.dropped_frames + self.mic.dropped_frames
    }

    /// Frames that should exist at recording-clock time `now_pts`.
    pub fn frames_due(&self, now_pts: i64) -> u64 {
        let elapsed = (now_pts - self.start_pts).max(0) as i128;
        (elapsed * RATE as i128 / TICKS_PER_SEC as i128) as u64
    }

    /// Mix everything due up to `now_pts` and return the complete blocks.
    pub fn pull(&mut self, now_pts: i64) -> Vec<Block> {
        let due = self.frames_due(now_pts);
        let mut blocks = Vec::new();
        if due <= self.mixed {
            return blocks;
        }
        self.system.begin();
        self.mic.begin();
        for _ in self.mixed..due {
            let (sl, sr) = self.system.next();
            let (ml, mr) = self.mic.next();
            self.partial.push(to_i16(sl + ml * self.mic_gain));
            self.partial.push(to_i16(sr + mr * self.mic_gain));
            if self.partial.len() == BLOCK_FRAMES * CHANNELS {
                let pts = self.start_pts
                    + (self.emitted as i128 * TICKS_PER_SEC as i128 / RATE as i128) as i64;
                let pcm = std::mem::replace(
                    &mut self.partial,
                    Vec::with_capacity(BLOCK_FRAMES * CHANNELS),
                );
                blocks.push(Block { pts, pcm });
                self.emitted += BLOCK_FRAMES as u64;
            }
        }
        self.mixed = due;
        blocks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = TICKS_PER_SEC / 1000;

    fn tone(frames: usize, l: f32, r: f32) -> Vec<f32> {
        (0..frames).flat_map(|_| [l, r]).collect()
    }

    #[test]
    fn silence_when_nothing_is_playing() {
        let mut m = Mixer::new(5 * MS);
        assert!(m.pull(5 * MS).is_empty());
        let blocks = m.pull(5 * MS + TICKS_PER_SEC);
        // 48000 frames due = 46 full blocks, the rest waits for the next pull.
        assert_eq!(blocks.len(), 46);
        assert_eq!(blocks[0].pts, 5 * MS);
        assert_eq!(blocks[1].pts, 5 * MS + 213_333);
        assert!(
            blocks
                .iter()
                .all(|b| b.pcm.len() == 2048 && b.pcm.iter().all(|&s| s == 0))
        );
        // Leftover frames come out in the next block with continuous timestamps.
        let more = m.pull(5 * MS + 2 * TICKS_PER_SEC);
        assert_eq!(more[0].pts, 5 * MS + 46 * 1024 * TICKS_PER_SEC / 48_000);
        assert_eq!(more.len(), 47);
    }

    #[test]
    fn mixes_system_and_mic_with_gain() {
        let mut m = Mixer::new(0);
        m.set_mic_volume(50);
        m.push_system(&tone(2048, 0.25, -0.25));
        m.push_mic(&tone(2048, 0.5, 0.5));
        let blocks = m.pull(1024 * TICKS_PER_SEC / 48_000 + 1);
        assert_eq!(blocks.len(), 1);
        let (l, r) = (blocks[0].pcm[0], blocks[0].pcm[1]);
        assert_eq!(l, to_i16(0.5));
        assert_eq!(r, 0);
    }

    #[test]
    fn clips_instead_of_wrapping() {
        let mut m = Mixer::new(0);
        m.set_mic_volume(200);
        m.push_system(&tone(1024, 0.9, -0.9));
        m.push_mic(&tone(1024, 0.9, -0.9));
        let b = &m.pull(1024 * TICKS_PER_SEC / 48_000 + 1)[0];
        assert_eq!((b.pcm[0], b.pcm[1]), (32767, -32767));
    }

    #[test]
    fn waits_for_prime_then_plays() {
        let mut m = Mixer::new(0);
        // Less than the prime amount: still silence.
        m.push_system(&tone(500, 0.5, 0.5));
        let b = m.pull(1024 * TICKS_PER_SEC / 48_000 + 1);
        assert!(b[0].pcm.iter().all(|&s| s == 0));
        m.push_system(&tone(1500, 0.5, 0.5));
        let b = m.pull(2048 * TICKS_PER_SEC / 48_000 + 1);
        assert!(b[0].pcm.iter().all(|&s| s == to_i16(0.5)));
    }

    #[test]
    fn underrun_inserts_silence_and_reprimes() {
        let mut m = Mixer::new(0);
        m.push_system(&tone(1000, 0.5, 0.5));
        let b = m.pull(1024 * TICKS_PER_SEC / 48_000 + 1);
        let pcm = &b[0].pcm;
        assert_eq!(pcm[2 * 999], to_i16(0.5));
        assert_eq!(pcm[2 * 1000], 0);
        assert!(!m.system.primed);
    }

    #[test]
    fn runaway_source_is_trimmed() {
        let mut m = Mixer::new(0);
        m.push_system(&tone(10_000, 0.1, 0.1));
        m.pull(TICKS_PER_SEC / 100);
        assert_eq!(m.dropped_frames(), (10_000 - PRIME_FRAMES) as u64);
    }

    #[test]
    fn odd_sample_counts_are_ignored() {
        let mut m = Mixer::new(0);
        m.push_system(&[0.1, 0.2, 0.3]);
        assert_eq!(m.system.frames(), 1);
        m.push_mic_silence(10);
        m.push_system_silence(10);
        m.reset_mic();
        assert_eq!(m.mic.frames(), 0);
        m.reset_system();
        assert_eq!(m.system.frames(), 0);
    }
}
