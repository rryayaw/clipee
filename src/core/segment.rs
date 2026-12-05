//! Segment files: the on-disk rolling buffer. Each segment holds ~one GOP of encoded
//! video plus the audio frames that arrived alongside it.
//!
//! Format: `b"CLPS"`, u8 version, then records of
//! `u8 track | u8 flags | i64 pts | i64 duration | u32 len | len bytes` (little endian).
//! A truncated final record (segment still being written) is ignored by the reader.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

const MAGIC: &[u8; 4] = b"CLPS";
const VERSION: u8 = 1;
const FLAG_KEYFRAME: u8 = 1;
/// Guard against corrupt length fields making us allocate gigabytes.
const MAX_SAMPLE_BYTES: u32 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Video = 0,
    Audio = 1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    pub track: Track,
    /// Presentation time, 100 ns units since recording start.
    pub pts: i64,
    /// Duration, 100 ns units.
    pub duration: i64,
    pub keyframe: bool,
    /// Video: AVCC (length-prefixed NALs). Audio: one raw AAC frame.
    pub data: Vec<u8>,
}

pub struct SegmentWriter {
    out: BufWriter<File>,
}

impl SegmentWriter {
    pub fn create(path: &Path) -> io::Result<SegmentWriter> {
        let mut out = BufWriter::with_capacity(256 * 1024, File::create(path)?);
        out.write_all(MAGIC)?;
        out.write_all(&[VERSION])?;
        Ok(SegmentWriter { out })
    }

    pub fn write(&mut self, s: &Sample) -> io::Result<()> {
        let flags = if s.keyframe { FLAG_KEYFRAME } else { 0 };
        self.out.write_all(&[s.track as u8, flags])?;
        self.out.write_all(&s.pts.to_le_bytes())?;
        self.out.write_all(&s.duration.to_le_bytes())?;
        self.out.write_all(&(s.data.len() as u32).to_le_bytes())?;
        self.out.write_all(&s.data)
    }

    /// Push buffered bytes to the OS so a reader (clip export) can see them.
    pub fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => return Ok(false),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// Read every complete sample in a segment file.
pub fn read_segment(path: &Path) -> io::Result<Vec<Sample>> {
    let mut r = BufReader::with_capacity(256 * 1024, File::open(path)?);
    let mut header = [0u8; 5];
    if !read_exact_or_eof(&mut r, &mut header)? {
        return Ok(Vec::new());
    }
    if &header[..4] != MAGIC || header[4] != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a Clipee segment",
        ));
    }
    let mut samples = Vec::new();
    let mut head = [0u8; 22];
    loop {
        if !read_exact_or_eof(&mut r, &mut head)? {
            break;
        }
        let track = match head[0] {
            0 => Track::Video,
            1 => Track::Audio,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "bad track id")),
        };
        let pts = i64::from_le_bytes(head[2..10].try_into().unwrap());
        let duration = i64::from_le_bytes(head[10..18].try_into().unwrap());
        let len = u32::from_le_bytes(head[18..22].try_into().unwrap());
        if len > MAX_SAMPLE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "sample too large",
            ));
        }
        let mut data = vec![0u8; len as usize];
        if !read_exact_or_eof(&mut r, &mut data)? {
            break;
        }
        samples.push(Sample {
            track,
            pts,
            duration,
            keyframe: head[1] & FLAG_KEYFRAME != 0,
            data,
        });
    }
    Ok(samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("clipee-seg-{name}-{}.seg", std::process::id()))
    }

    fn samples() -> Vec<Sample> {
        vec![
            Sample {
                track: Track::Video,
                pts: 0,
                duration: 166_667,
                keyframe: true,
                data: vec![1, 2, 3],
            },
            Sample {
                track: Track::Audio,
                pts: 10,
                duration: 213_333,
                keyframe: true,
                data: vec![9; 300],
            },
            Sample {
                track: Track::Video,
                pts: 166_667,
                duration: 166_667,
                keyframe: false,
                data: vec![],
            },
        ]
    }

    #[test]
    fn round_trip() {
        let path = temp_file("rt");
        let mut w = SegmentWriter::create(&path).unwrap();
        for s in samples() {
            w.write(&s).unwrap();
        }
        w.flush().unwrap();
        assert_eq!(read_segment(&path).unwrap(), samples());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn unflushed_and_truncated_data_is_skipped() {
        let path = temp_file("trunc");
        let mut w = SegmentWriter::create(&path).unwrap();
        w.write(&samples()[0]).unwrap();
        w.flush().unwrap();
        drop(w);
        // Simulate a half-written second record.
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(&[1, 0, 5, 5, 5]);
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(read_segment(&path).unwrap(), vec![samples()[0].clone()]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_foreign_files() {
        let path = temp_file("foreign");
        std::fs::write(&path, b"RIFF....").unwrap();
        assert!(read_segment(&path).is_err());
        std::fs::write(&path, b"").unwrap();
        assert_eq!(read_segment(&path).unwrap(), vec![]);
        let _ = std::fs::remove_file(&path);
    }
}
