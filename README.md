<img src="assets/icon.svg" width="64" height="64" alt="">

# Clipee

A lightweight game clip recorder. Goal: record up to ~5 minutes of gameplay at decent
quality while using far less CPU, GPU and RAM than OBS or NVIDIA Overlay.

## Design notes (from the feasibility check)

- **Where the savings come from:** dropping the UI, overlay and scene compositor, not the
  encoder. Encoding must stay on the GPU's hardware encoder (NVENC / AMF / QuickSync).
- **Target footprint:** about 15–40 MB RAM for the app, under 1% CPU, about 1–2% GPU.
- **Pipeline (Windows, zero-copy):** DXGI Desktop Duplication or Windows.Graphics.Capture
  → D3D11 video processor (BGRA → NV12) → hardware encoder (Media Foundation or
  NVENC/AMF/QSV directly) → MP4/MKV. Audio comes from WASAPI loopback plus an optional mic,
  encoded as AAC.
- **Modes:** manual start/stop written straight to disk, or an instant-replay ring buffer
  of the last 5 minutes (about 560–750 MB at 1080p60 and 15–20 Mbps).
- **Interface:** tray icon and a global hotkey only.
- **Known hard parts:** A/V sync drift, the capture pass being starved when the game uses
  the GPU fully, HDR capture, and games in exclusive fullscreen.
- **Quick test before building:** FFmpeg `ddagrab` with `h264_nvenc` / `hevc_nvenc`, run
  from a hotkey script, shows the lowest cost possible on this hardware.

## Still to decide

- Target OS and GPU (probably Windows + NVIDIA)
- Mode: start/stop or instant replay
- Approach: an FFmpeg + hotkey prototype first, or a native Rust/C++ app
