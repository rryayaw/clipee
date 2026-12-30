//! Small Windows helpers: clock, paths, strings, file names.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
use windows::core::{PCWSTR, w};

static ORIGIN: OnceLock<(i64, i64)> = OnceLock::new();

fn qpc() -> i64 {
    let mut v = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut v);
    }
    v
}

/// Start the recording clock. Every timestamp (video and audio) is relative to this.
pub fn init_clock() {
    ORIGIN.get_or_init(|| {
        let mut freq = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut freq);
        }
        (qpc(), freq.max(1))
    });
}

/// Recording clock in 100 ns units.
pub fn now_ticks() -> i64 {
    let (origin, freq) = *ORIGIN.get().expect("clock initialised");
    let delta = (qpc() - origin) as i128;
    (delta * 10_000_000 / freq as i128) as i64
}

/// Null-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn wide_path(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn error_box(text: &str) {
    let text = wide(text);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("Clipee"),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

/// Copy a string into a fixed-size UTF-16 buffer (truncating, always terminated).
pub fn fill_wide(dst: &mut [u16], s: &str) {
    let mut n = 0;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16()) {
        *d = c;
        n += 1;
    }
    let end = n.min(dst.len().saturating_sub(1));
    dst[end] = 0;
}

fn env_dir(var: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `%APPDATA%\Clipee\config.toml`
pub fn config_path() -> PathBuf {
    env_dir("APPDATA").join("Clipee").join("config.toml")
}

/// `%LOCALAPPDATA%\Clipee`
pub fn local_dir() -> PathBuf {
    env_dir("LOCALAPPDATA").join("Clipee")
}

pub fn buffer_dir() -> PathBuf {
    local_dir().join("buffer")
}

pub fn log_path() -> PathBuf {
    local_dir().join("clipee.log")
}

/// `Clipee 2026-12-05 21-30-15.mp4` in `dir`, with ` (2)` etc. if the name is taken.
pub fn clip_path(dir: &Path) -> PathBuf {
    let t = unsafe { GetLocalTime() };
    let stem = format!(
        "Clipee {:04}-{:02}-{:02} {:02}-{:02}-{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    let mut path = dir.join(format!("{stem}.mp4"));
    let mut n = 2;
    while path.exists() || path.with_extension("mp4.part").exists() {
        path = dir.join(format!("{stem} ({n}).mp4"));
        n += 1;
    }
    path
}

/// "2:05" style duration.
pub fn fmt_duration(secs: f64) -> String {
    let s = secs.round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}
