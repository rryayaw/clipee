<img src="assets/icon.svg" width="64" height="64" alt="">

# Clipee

A lightweight, always-on game clip recorder for Windows. Clipee records in the background
from the moment it starts and saves the last 30 seconds to 10 minutes when you press a
hotkey. It aims to cost far less CPU, GPU and RAM than OBS or NVIDIA Overlay.

> **Status: prototype.** It builds, and its core logic is unit-tested, but it has not yet
> been run on real Windows hardware. Expect rough edges.

## Features

- **Instant replay:** press the hotkey (default **Alt+F10**) to save the last N seconds.
- **Continuous mode:** save a clip automatically every N seconds, back to back.
- **Clip length:** 30 s, 1, 2, 3, 5 or 10 min.
- **Screen choice:** records the whole screen of the monitor you pick.
- **Audio:** everything you hear (system sound), plus your microphone with its own
  device choice and volume, mixed into one track.
- **Any GPU:** encodes H.264 on the graphics card's hardware encoder (NVIDIA, AMD or Intel)
  through Windows Media Foundation.
- **Tray only:** no main window. Right-click the tray icon for every setting.

## How it stays light

- Frames go from screen capture to colour conversion to the encoder without leaving the
  GPU, so the CPU does almost nothing.
- The rolling buffer lives on disk in ~2 s pieces, not in RAM. A 10-minute 1080p60 buffer
  is about 1.5 GB on disk, while the app itself stays around 20–40 MB of RAM.
- Saving a clip joins the buffered pieces into an MP4 without re-encoding, so it is
  near-instant.

## Using it

Run `clipee.exe`. A tray icon appears and recording starts. Right-click the icon to:

| Menu item | What it does |
|---|---|
| Save last … now | Same as pressing the hotkey |
| Open clips folder | Opens where clips are saved |
| Clip length | 30 s – 10 min |
| Mode | Save on hotkey, or automatically every clip length |
| Screen | Which monitor to record |
| Microphone | Off, Windows default, or a specific device |
| Mic volume | 25 % – 200 % (only affects the clip, not your voice chat) |
| Change hotkey… | Press the new key combination |
| Save clips to… | Pick the clips folder |

Files:

- Clips: `%USERPROFILE%\Videos\Clipee` by default, named `Clipee 2026-12-05 21-30-15.mp4`
- Settings: `%APPDATA%\Clipee\config.toml`. You can also set `fps` (30/60),
  `video_kbps` (0 = automatic, 20 Mbit/s at 1080p60) or any `clip_secs` from 30 to 600 here.
  Changes apply on the next start.
- Buffer and log: `%LOCALAPPDATA%\Clipee`

## Building

Requires Rust (stable). On Windows:

```sh
cargo build --release
```

To cross-compile from macOS or Linux, install mingw-w64, then run:

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

Run the tests (any OS; they cover the platform-independent core):

```sh
cargo test
```

## Measuring cost

`scripts/measure.ps1` samples a process's CPU, RAM and GPU use:

```powershell
.\scripts\measure.ps1 -Name clipee -Seconds 120
```

`scripts/baseline.ps1` records with FFmpeg's desktop grabber and a hardware encoder and
measures it. That gives roughly the lowest cost possible on the PC, to compare Clipee with:

```powershell
.\scripts\baseline.ps1 -Encoder h264_nvenc   # or h264_amf, h264_qsv
```

## Known limitations

- The mouse cursor is not drawn into clips.
- HDR desktops are tone-mapped to SDR by Windows.
- Some exclusive-fullscreen games may not be capturable; borderless windowed always works.
- Changing the monitor, or a GPU driver reset, clears the buffer.

## License

MIT. See [LICENSE](LICENSE).
