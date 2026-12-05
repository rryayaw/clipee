# Clipee

**Never miss the play. Clipee quietly records your game in the background, and one key
press saves the last few minutes, without costing you frames.**

No overlay. No launcher. No account. Just a tiny tray icon and a hotkey.

> **Early preview:** Clipee is new and still being tested on real gaming PCs. Bug reports
> are very welcome in [Issues](https://github.com/rryayaw/clipee/issues).

---

## Why Clipee?

Most clip tools are full streaming studios that happen to save replays. You pay for their
overlays, scene compositors and UI on every frame. Clipee is built to do one thing and get
out of the way.

- **Light enough to forget about.** Video is captured, converted and encoded entirely on
  your graphics card's built-in video encoder, so the frames never touch your CPU. Clipee
  is built to use a fraction of the CPU, GPU and memory of OBS or NVIDIA's overlay.
- **Always rolling.** Clipee starts recording the moment you open it. When something great
  happens, press **Alt+F10** and the last 30 seconds to 10 minutes are saved.
- **Instant saves.** Clips are cut straight from the recording, with no re-encoding and no
  waiting. They're ordinary MP4 files that play anywhere and upload anywhere.
- **Hands-free mode.** Turn on continuous mode and Clipee saves a clip every few minutes
  on its own, back to back, so a whole session is captured.
- **Your voice too.** Records everything you hear, plus your microphone with its own
  volume control.
- **Any GPU.** Works with NVIDIA, AMD and Intel graphics.
- **Tiny.** One ~1 MB program. No installer, no background services, no telemetry.

## How it works

1. **Run Clipee.** An icon appears in the tray and recording starts.
2. **Play.** Clipee keeps the last few minutes on your disk, never in your RAM, and
   quietly drops the older footage.
3. **Press Alt+F10.** The clip lands in `Videos\Clipee`, ready to share.

## Install

**You need:**
- Windows 10 or 11 (64-bit)
- A graphics card with a hardware video encoder. Most NVIDIA, AMD and Intel graphics from
  the last ten years have one.

**Steps:**
1. Download `clipee.exe` from the
   [latest release](https://github.com/rryayaw/clipee/releases/latest).
2. Put it somewhere permanent, for example `C:\Users\<you>\AppData\Local\Programs\Clipee\`.
3. Double-click it. The Clipee icon appears in the tray (click **^** next to the clock if
   it's hidden) and recording begins.

   Windows may show a blue "Windows protected your PC" screen, because Clipee isn't
   code-signed yet. Click **More info**, then **Run anyway**.
4. **Optional, start with Windows:** press **Win+R**, type `shell:startup`, press Enter,
   and drop a shortcut to `clipee.exe` into the folder that opens.

**Uninstall:** right-click the tray icon, choose **Quit Clipee**, then delete
`clipee.exe`. To remove its settings too, delete `%APPDATA%\Clipee` and
`%LOCALAPPDATA%\Clipee`.

## Using Clipee

Press **Alt+F10** at any time to save the last N seconds. Everything else is in the tray
icon's menu (right-click or left-click):

| Setting | Options |
|---|---|
| Clip length | 30 s, 1, 2, 3, 5 or 10 min |
| Mode | Save when you press the hotkey, or save automatically every clip length |
| Screen | Which monitor to record |
| Microphone | Off, Windows default, or any specific mic |
| Mic volume | 25 % – 200 % (changes only the clip, not what friends hear) |
| Change hotkey | Press any key combination you like |
| Save clips to | Any folder |
| Open clips folder | Jump straight to your clips |

Click a "Clip saved" notification to open your clips.

### Files

- **Clips:** `Videos\Clipee` by default, named like `Clipee 2026-12-05 21-30-15.mp4`
- **Settings:** `%APPDATA%\Clipee\config.toml`. Advanced options live here too: `fps` (30 or
  60), `video_kbps` (0 = automatic, about 20 Mbit/s at 1080p60) and any `clip_secs` from 30
  to 600. Restart Clipee after editing.
- **Rolling buffer and log:** `%LOCALAPPDATA%\Clipee`. The buffer uses about 150 MB of
  disk per minute of clip length at 1080p60, and is deleted when Clipee quits.

## Known limitations

- The mouse cursor isn't drawn into clips.
- HDR screens are recorded in SDR.
- A few games in exclusive fullscreen may not be capturable; borderless windowed always
  works.
- Switching monitors starts a fresh recording.

## Build from source

Requires [Rust](https://rustup.rs) (stable). On Windows:

```sh
cargo build --release
# → target\release\clipee.exe
```

Cross-compiling from macOS or Linux needs mingw-w64:

```sh
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
```

Tests run on any OS:

```sh
cargo test
```

### Measuring the cost yourself

```powershell
.\scripts\measure.ps1 -Name clipee -Seconds 120        # Clipee's CPU, RAM and GPU use
.\scripts\baseline.ps1 -Encoder h264_nvenc             # FFmpeg doing the same job, for comparison
```

`baseline.ps1` also accepts `h264_amf` (AMD) and `h264_qsv` (Intel).

## License

MIT. See [LICENSE](LICENSE).
