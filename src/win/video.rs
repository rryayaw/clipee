//! Video thread: capture → NV12 → hardware H.264 at a steady frame rate.

use crate::core::TICKS_PER_SEC;
use crate::core::config::Config;
use crate::core::segment::{Sample, Track};
use crate::log;
use crate::win::app::{RecMsg, Status};
use crate::win::capture::Capture;
use crate::win::devices;
use crate::win::encoder::{EncodedFrame, H264Encoder};
use crate::win::util::now_ticks;
use anyhow::{Result, bail};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

pub struct VideoSettings {
    pub monitor: u32,
    pub fps: u32,
    pub video_kbps: u32,
}

impl VideoSettings {
    pub fn from_config(cfg: &Config) -> Self {
        VideoSettings {
            monitor: cfg.monitor,
            fps: cfg.fps,
            video_kbps: cfg.video_kbps,
        }
    }
}

/// Runs until `stop` is set. Restarts the pipeline after errors (GPU reset, resolution
/// change…), so recording resumes by itself.
pub fn run(
    settings: VideoSettings,
    stop: Arc<AtomicBool>,
    tx: Sender<RecMsg>,
    status: Arc<Status>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut failures = 0u32;
    while !stop.load(Ordering::Relaxed) {
        match run_pipeline(&settings, &stop, &tx, &status) {
            Ok(()) => failures = 0,
            Err(e) => {
                failures += 1;
                let msg = format!("{e:#}");
                log::error(&format!("video: {msg}"));
                status.set_video_error(Some(msg));
                // Back off: 1 s, 2 s, … up to 10 s between attempts.
                let wait = Duration::from_secs(failures.min(10) as u64);
                let deadline = std::time::Instant::now() + wait;
                while std::time::Instant::now() < deadline && !stop.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    }
    unsafe { CoUninitialize() };
}

fn run_pipeline(
    settings: &VideoSettings,
    stop: &AtomicBool,
    tx: &Sender<RecMsg>,
    status: &Status,
) -> Result<()> {
    let monitors = devices::monitors()?;
    if monitors.is_empty() {
        bail!("no monitor found");
    }
    let index = (settings.monitor as usize).min(monitors.len() - 1);
    let mut capture = Capture::open(&monitors[index], settings.fps)?;
    let origin = monitors[index].origin;
    drop(monitors);
    let kbps = crate::core::config::resolve_video_kbps(
        settings.video_kbps,
        capture.width,
        capture.height,
        settings.fps,
    );
    let mut encoder = H264Encoder::new(
        &capture.device,
        capture.vendor_id,
        capture.width,
        capture.height,
        settings.fps,
        kbps,
    )?;
    let _ = tx.send(RecMsg::StreamStart {
        width: capture.width,
        height: capture.height,
    });
    status.set_video_error(None);
    status.set_video_info(&encoder.name, origin);

    let interval = TICKS_PER_SEC / settings.fps as i64;
    let mut next_tick = now_ticks();
    let mut frame_index: i64 = 0;
    let mut start_tick = next_tick;
    let mut out: Vec<EncodedFrame> = Vec::new();
    let mut pending: Option<(i64, windows::Win32::Graphics::Direct3D11::ID3D11Texture2D)> = None;
    let mut skipped = 0u64;
    // Keyframe watchdog: segments are cut at keyframes, so they must keep coming.
    let mut last_key = next_tick;
    let mut last_key_request = next_tick - TICKS_PER_SEC;

    while !stop.load(Ordering::Relaxed) {
        let now = now_ticks();
        let wait_ms = ((next_tick - now).max(0) / 10_000) as u32;
        capture.poll(wait_ms.min(50))?;
        let now = now_ticks();
        if now >= next_tick {
            if let Some(tex) = capture.convert()? {
                if pending.is_some() {
                    skipped += 1; // Encoder is behind: replace the waiting frame.
                }
                let pts = start_tick + frame_index * interval;
                pending = Some((pts, tex));
            }
            frame_index += 1;
            next_tick = start_tick + frame_index * interval;
            // Fell far behind (system hitch): skip ahead instead of bursting frames.
            if now - next_tick > 5 * interval {
                start_tick = now;
                frame_index = 0;
                next_tick = now;
            }
        }
        encoder.pump(&mut out)?;
        if encoder.wants_input()
            && let Some((pts, tex)) = pending.take()
        {
            encoder.encode(&tex, pts, interval)?;
        }
        let now = now_ticks();
        if now - last_key > 2 * TICKS_PER_SEC + 4 * interval
            && now - last_key_request > TICKS_PER_SEC / 2
        {
            encoder.request_keyframe();
            last_key_request = now;
        }
        for f in out.drain(..) {
            if f.keyframe {
                last_key = now;
            }
            let duration = if f.duration > 0 { f.duration } else { interval };
            let sample = Sample {
                track: Track::Video,
                pts: f.pts,
                duration,
                keyframe: f.keyframe,
                data: f.data,
            };
            if tx.send(RecMsg::Sample(sample)).is_err() {
                return Ok(());
            }
        }
    }
    if skipped > 0 {
        log::info(&format!(
            "video: {skipped} frames replaced while the encoder was busy"
        ));
    }
    Ok(())
}
