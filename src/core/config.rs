//! User settings, persisted as TOML.

use crate::core::hotkey::Hotkey;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MIN_CLIP_SECS: u32 = 30;
pub const MAX_CLIP_SECS: u32 = 600;
pub const MAX_MIC_VOLUME: u32 = 200;

/// "2 min" style clip length.
pub fn fmt_clip_len(secs: u32) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs.is_multiple_of(60) {
        format!("{} min", secs / 60)
    } else {
        format!("{}:{:02} min", secs / 60, secs % 60)
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Save the last N seconds when the hotkey is pressed.
    #[default]
    Hotkey,
    /// Save a clip automatically every N seconds, back to back.
    Continuous,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    /// Clip length N in seconds (30–600).
    pub clip_secs: u32,
    pub mode: Mode,
    /// e.g. "Alt+F10".
    pub hotkey: String,
    /// 0-based index into the list of connected monitors.
    pub monitor: u32,
    pub save_dir: PathBuf,
    pub mic_enabled: bool,
    /// Windows endpoint id of the microphone; `None` = system default mic.
    pub mic_device: Option<String>,
    /// Mic loudness in the clip, percent (0–200).
    pub mic_volume: u32,
    /// 30 or 60.
    pub fps: u32,
    /// Video bitrate in kbit/s; 0 = pick automatically from resolution and fps.
    pub video_kbps: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            clip_secs: 120,
            mode: Mode::Hotkey,
            hotkey: Hotkey::DEFAULT.to_string(),
            monitor: 0,
            save_dir: default_save_dir(),
            mic_enabled: true,
            mic_device: None,
            mic_volume: 100,
            fps: 60,
            video_kbps: 0,
        }
    }
}

/// `%USERPROFILE%\Videos\Clipee` (or `$HOME/Videos/Clipee` elsewhere).
pub fn default_save_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Videos").join("Clipee")
}

/// Bitrate to use: the configured `kbps`, or automatic when it is 0.
pub fn resolve_video_kbps(kbps: u32, width: u32, height: u32, fps: u32) -> u32 {
    if kbps == 0 {
        auto_video_kbps(width, height, fps)
    } else {
        kbps.clamp(1_000, 100_000)
    }
}

/// Automatic bitrate: 20 Mbit/s for 1080p60, scaled by pixel rate, clamped to 6–50 Mbit/s.
pub fn auto_video_kbps(width: u32, height: u32, fps: u32) -> u32 {
    let pixel_rate = width as f64 * height as f64 * fps as f64;
    let base = 1920.0 * 1080.0 * 60.0;
    let kbps = 20_000.0 * pixel_rate / base;
    (kbps.round() as u32).clamp(6_000, 50_000)
}

/// Widest or tallest frame that hardware H.264 encoders commonly accept.
const MAX_ENCODE_SIDE: u32 = 4096;
const MAX_SCALED_PIXELS: f64 = 3840.0 * 2160.0;

/// Size to record a screen at: its own size, or scaled to fit what encoders accept.
/// Always even, as H.264 4:2:0 requires.
pub fn encode_size(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= MAX_ENCODE_SIDE {
        return (width & !1, height & !1);
    }
    let by_side = MAX_ENCODE_SIDE as f64 / longest as f64;
    let by_area = (MAX_SCALED_PIXELS / (width as f64 * height as f64)).sqrt();
    let scale = by_side.min(by_area);
    let fit = |side: u32| ((side as f64 * scale).round() as u32) & !1;
    (fit(width), fit(height))
}

impl Config {
    pub fn hotkey(&self) -> Hotkey {
        Hotkey::parse(&self.hotkey).unwrap_or(Hotkey::DEFAULT)
    }

    /// Bring every field back into its valid range. Returns the list of fixes made.
    pub fn normalize(&mut self) -> Vec<String> {
        let mut fixes = Vec::new();
        let clamped = self.clip_secs.clamp(MIN_CLIP_SECS, MAX_CLIP_SECS);
        if clamped != self.clip_secs {
            fixes.push(format!("clip_secs {} -> {}", self.clip_secs, clamped));
            self.clip_secs = clamped;
        }
        if self.mic_volume > MAX_MIC_VOLUME {
            fixes.push(format!(
                "mic_volume {} -> {}",
                self.mic_volume, MAX_MIC_VOLUME
            ));
            self.mic_volume = MAX_MIC_VOLUME;
        }
        if self.fps != 30 && self.fps != 60 {
            fixes.push(format!("fps {} -> 60", self.fps));
            self.fps = 60;
        }
        match Hotkey::parse(&self.hotkey) {
            Ok(hk) => self.hotkey = hk.to_string(),
            Err(e) => {
                fixes.push(format!(
                    "hotkey \"{}\" ({e}) -> {}",
                    self.hotkey,
                    Hotkey::DEFAULT
                ));
                self.hotkey = Hotkey::DEFAULT.to_string();
            }
        }
        if self.save_dir.as_os_str().is_empty() {
            self.save_dir = default_save_dir();
            fixes.push("save_dir was empty -> default".into());
        }
        if self
            .mic_device
            .as_deref()
            .is_some_and(|d| d.trim().is_empty())
        {
            self.mic_device = None;
        }
        fixes
    }

    pub fn from_toml(text: &str) -> Result<Config, toml::de::Error> {
        let mut cfg: Config = toml::from_str(text)?;
        cfg.normalize();
        Ok(cfg)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("config always serializes")
    }

    /// Load settings; a missing file gives defaults, a broken file gives defaults plus an
    /// error message (the broken file is left untouched for the user to inspect).
    pub fn load(path: &Path) -> (Config, Option<String>) {
        match std::fs::read_to_string(path) {
            Ok(text) => match Config::from_toml(&text) {
                Ok(cfg) => (cfg, None),
                Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Config::default(), None),
            Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
        }
    }

    /// Write atomically (temp file + rename) so a crash never leaves a half-written file.
    /// A file that can't be read as settings is first copied to `config.toml.bak`.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if Self::load(path).1.is_some() {
            std::fs::copy(path, path.with_extension("toml.bak"))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml())?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("clipee-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_are_valid() {
        let mut cfg = Config::default();
        assert!(cfg.normalize().is_empty());
        assert_eq!(cfg.hotkey(), Hotkey::DEFAULT);
        assert!(
            cfg.save_dir.ends_with("Videos/Clipee") || cfg.save_dir.ends_with("Videos\\Clipee")
        );
    }

    #[test]
    fn round_trips_through_toml() {
        let cfg = Config {
            clip_secs: 300,
            mode: Mode::Continuous,
            hotkey: "Ctrl+Shift+F9".into(),
            monitor: 1,
            save_dir: PathBuf::from("D:/Clips"),
            mic_enabled: false,
            mic_device: Some("{0.0.1.00000000}.{abc}".into()),
            mic_volume: 150,
            fps: 30,
            video_kbps: 12_000,
        };
        assert_eq!(Config::from_toml(&cfg.to_toml()).unwrap(), cfg);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let cfg = Config::from_toml("clip_secs = 60\nmode = \"continuous\"\n").unwrap();
        assert_eq!(cfg.clip_secs, 60);
        assert_eq!(cfg.mode, Mode::Continuous);
        assert_eq!(cfg.hotkey, "Alt+F10");
        assert_eq!(cfg.mic_volume, 100);
    }

    #[test]
    fn out_of_range_values_are_clamped() {
        let cfg = Config::from_toml(
            "clip_secs = 5\nmic_volume = 900\nfps = 144\nhotkey = \"Q\"\nmic_device = \" \"\n",
        )
        .unwrap();
        assert_eq!(cfg.clip_secs, MIN_CLIP_SECS);
        assert_eq!(cfg.mic_volume, MAX_MIC_VOLUME);
        assert_eq!(cfg.fps, 60);
        assert_eq!(cfg.hotkey, "Alt+F10");
        assert_eq!(cfg.mic_device, None);

        let cfg = Config::from_toml("clip_secs = 100000").unwrap();
        assert_eq!(cfg.clip_secs, MAX_CLIP_SECS);
    }

    #[test]
    fn invalid_toml_is_an_error() {
        assert!(Config::from_toml("clip_secs = \"long\"").is_err());
        assert!(Config::from_toml("mode = \"sometimes\"").is_err());
        assert!(Config::from_toml("this is not toml").is_err());
    }

    #[test]
    fn load_and_save() {
        let dir = temp_dir("config");
        let path = dir.join("sub").join("config.toml");

        let (cfg, err) = Config::load(&path);
        assert_eq!(cfg, Config::default());
        assert!(err.is_none(), "missing file is not an error");

        let changed = Config {
            clip_secs: 600,
            ..Config::default()
        };
        changed.save(&path).unwrap();
        assert_eq!(Config::load(&path), (changed, None));

        std::fs::write(&path, "clip_secs = [").unwrap();
        let (cfg, err) = Config::load(&path);
        assert_eq!(cfg, Config::default());
        assert!(err.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_over_a_broken_file_keeps_a_backup() {
        let dir = temp_dir("config-backup");
        let path = dir.join("config.toml");
        let backup = dir.join("config.toml.bak");
        let broken = "clip_secs = 300\nfps = 30fps\n";

        std::fs::write(&path, broken).unwrap();
        Config::default().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), broken);
        assert_eq!(Config::load(&path), (Config::default(), None));

        Config::default().save(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn defaults_are_in_range() {
        let cfg = Config::default();
        assert!((MIN_CLIP_SECS..=MAX_CLIP_SECS).contains(&cfg.clip_secs));
        assert!(cfg.mic_volume <= MAX_MIC_VOLUME);
    }

    #[test]
    fn oversized_screens_are_scaled_to_fit_the_encoder() {
        assert_eq!(encode_size(1920, 1080), (1920, 1080));
        assert_eq!(encode_size(1366, 767), (1366, 766));
        assert_eq!(encode_size(3840, 2400), (3840, 2400));
        assert_eq!(encode_size(2160, 3840), (2160, 3840));
        assert_eq!(encode_size(5120, 1440), (4096, 1152));
        assert_eq!(encode_size(5120, 2160), (4096, 1728));
        assert_eq!(encode_size(5120, 2880), (3840, 2160));
        assert_eq!(encode_size(2880, 5120), (2160, 3840));
        assert_eq!(encode_size(7680, 4320), (3840, 2160));
    }

    #[test]
    fn auto_bitrate_scales_with_resolution() {
        assert_eq!(auto_video_kbps(1920, 1080, 60), 20_000);
        assert_eq!(auto_video_kbps(1920, 1080, 30), 10_000);
        assert_eq!(auto_video_kbps(2560, 1440, 60), 35_556);
        assert_eq!(auto_video_kbps(3840, 2160, 60), 50_000); // clamped
        assert_eq!(auto_video_kbps(1280, 720, 30), 6_000); // clamped
        assert_eq!(resolve_video_kbps(0, 1920, 1080, 60), 20_000);
        assert_eq!(resolve_video_kbps(8_000, 3840, 2160, 60), 8_000);
        assert_eq!(resolve_video_kbps(500_000, 1920, 1080, 60), 100_000);
    }
}
