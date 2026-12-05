//! Tiny file logger. Writes to the file set by [`init`], or stderr before that.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

static SINK: Mutex<Option<File>> = Mutex::new(None);

/// Keep the log from growing forever: start fresh when it passes this size.
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;

#[allow(dead_code)]
pub fn init(path: &Path) {
    let too_big = std::fs::metadata(path)
        .map(|m| m.len() > MAX_LOG_BYTES)
        .unwrap_or(false);
    let file = OpenOptions::new()
        .create(true)
        .append(!too_big)
        .write(true)
        .truncate(too_big)
        .open(path);
    if let Ok(f) = file
        && let Ok(mut sink) = SINK.lock()
    {
        *sink = Some(f);
    }
}

fn write(level: &str, msg: &str) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!("[{secs}] {level} {msg}\n");
    match SINK.lock() {
        Ok(mut guard) => match guard.as_mut() {
            Some(f) => {
                let _ = f.write_all(line.as_bytes());
            }
            None => eprint!("{line}"),
        },
        Err(_) => eprint!("{line}"),
    }
}

#[allow(dead_code)]
pub fn info(msg: &str) {
    write("INFO", msg);
}

#[allow(dead_code)]
pub fn warn(msg: &str) {
    write("WARN", msg);
}

#[allow(dead_code)]
pub fn error(msg: &str) {
    write("ERROR", msg);
}
