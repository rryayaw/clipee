# <img src="assets/icon.svg" width="36" height="36" alt=""> Clipee

**The best moments never happen on cue. Clipee is always quietly recording your screen,
so when something worth keeping happens, one key press saves the last few minutes.**

No persistent overlay. No account. No "I wish I'd been recording." Just a tiny tray icon and a
hotkey.

> **Early preview:** Clipee is new and still being tested on real PCs. Bug reports are
> very welcome in [Issues](https://github.com/rryayaw/clipee/issues).

---

## Clip it after it happens

You don't decide to record a moment before it happens. You realise you wanted it a few
seconds later. Clipee is built for exactly that:

- the friend who said something unforgettable on a call
- the bug that finally reproduced, right before it vanished
- the demo that worked perfectly, once
- the live moment on a stream, a match or a lecture
- the thing you did on screen that you'll want to show someone

Clipee is always holding the last few minutes. Press **Alt+F10** and they're saved as a
video, ready to share. If nothing happens, nothing is kept.

## Why Clipee?

Most recording tools are full studios: scenes, overlays, settings panels and a big
window. Clipee does one thing and stays out of the way.

- **Built to be light.** Your screen is captured and encoded on your graphics card's
  built-in video encoder, so the heavy work stays off your CPU. Figures from real PCs are
  still to come; you can [measure it yourself](#measuring-the-cost-yourself).
- **Always ready.** Recording starts the moment you open Clipee. Keep the last 30
  seconds or the last 10 minutes; you choose.
- **Instant saves.** Clips are cut straight from the recording, with no re-encoding and
  no waiting. They're ordinary MP4 files that play and upload anywhere.
- **Hands-free mode.** Don't want to press anything? Continuous mode saves a clip every
  few minutes, back to back, so nothing slips through.
- **Hear it all.** Records everything your PC plays, plus your microphone with its own
  volume control, so the reactions make it into the clip too. The microphone is on by
  default; turn it off from the tray icon.
- **Any GPU.** Built for NVIDIA, AMD and Intel graphics.
- **Tiny and private.** One ~1 MB program. No installer, no background services, no
  account, no telemetry. Clips never leave your PC unless you share them.

## How it works

1. **Open Clipee.** An icon appears in the tray and it starts keeping the last few
   minutes, on your disk and not in your memory, quietly letting older footage go.
2. **Live your life.** Work, call, watch, play, build.
3. **Something happens? Press Alt+F10.** The moment lands in `Videos\Clipee`, ready to
   share.

## Install

**You need:**
- Windows 10 or 11 (64-bit)
- A graphics card with a hardware video encoder. Most NVIDIA, AMD and Intel graphics from
  the last ten years have one.
- On Windows N editions, Microsoft's free Media Feature Pack.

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

Press **Alt+F10** or click the orange rewind icon in the tray and choose **Save clip**.
Left-click or right-click the icon to open the panel. Click the time ruler to edit the
clip length, then press **Enter** to apply it or **Esc** to cancel.

| Setting | Options |
|---|---|
| Clip length | 30 seconds to 10 minutes. Type `90s`, `1:30` or `2 min` |
| Mode | Save when you press the hotkey, or save automatically every clip length |
| Screen | Which monitor to record |
| Microphone | Off, Windows default, or any specific mic |
| Mic volume | 0 % – 200 % (changes only the clip, not what friends hear) |
| Shortcut | Change the clip hotkey |
| Save to | Any folder |
| Open clips | Jump straight to your clips |

After a manual save, a small “Clip saved” indicator appears briefly at the bottom right
of the recorded screen. It doesn't take focus or block clicks. Automatic saves stay
silent. Use **Open clips** in the tray to find your recordings.

### Files

- **Clips:** `Videos\Clipee` by default, named like `Clipee 2026-12-05 21-30-15.mp4`
- **Settings:** `%APPDATA%\Clipee\config.toml`. Advanced options live here too: `fps` (30 or
  60), `video_kbps` (0 = automatic, about 20 Mbit/s at 1080p60) and any `clip_secs` from 30
  to 600. Restart Clipee after editing. If the file has a mistake, Clipee tells you and uses
  the defaults. Changing a setting in the panel then replaces the file, keeping yours as
  `config.toml.bak`.
- **Rolling buffer and log:** `%LOCALAPPDATA%\Clipee`. The buffer uses about 150 MB of
  disk per minute of clip length at 1080p60, and is deleted when Clipee quits.

## Known limitations

- The mouse cursor isn't drawn into clips.
- HDR screens are recorded in SDR.
- Screens wider or taller than 4096 pixels are scaled down to fit the video encoder.
- A few apps running in exclusive fullscreen mode may not be capturable; windowed and
  borderless always work.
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
