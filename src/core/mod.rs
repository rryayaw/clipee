//! Platform-independent logic. Everything here is unit-tested on any OS.

pub mod annexb;
pub mod config;
pub mod export;
pub mod hotkey;
pub mod indicator;
pub mod mixer;
pub mod panel;
pub mod recorder;
pub mod segment;

/// All media timestamps are in 100 ns units (the Media Foundation / QPC-derived clock).
pub const TICKS_PER_SEC: i64 = 10_000_000;
