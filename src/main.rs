#![cfg_attr(not(windows), allow(dead_code))]
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod core;
mod log;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    if let Err(e) = win::app::run() {
        log::error(&format!("fatal: {e:#}"));
        win::util::error_box(&format!(
            "Clipee couldn't start.\n\n{e:#}\n\nMore details: {}",
            win::util::log_path().display()
        ));
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Clipee records the screen with Windows-only APIs and only runs on Windows.");
    std::process::exit(1);
}
