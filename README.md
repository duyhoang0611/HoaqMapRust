# HoaqMapRust — USB Screen Mirror & Keymap Studio

Low-latency native Rust application (`eframe` / `egui`) for 60fps iOS/Android USB mirroring, FFmpeg H264/HEVC decoding, ~10ms CPAL stereo audio, and Windows Raw Input keyboard/mouse mapping.

## Highlights
- **60fps USB screen mirroring** over WinUSB / QuickTime USB.
- **FFmpeg H264 / HEVC hardware-friendly decoding**.
- **Low-latency ~10ms audio output** powered by CPAL (48kHz stereo F32).
- **Visual keymap editor** with quick presets (iPhone, iPad, Android, FullHD 16:9).

## Build
```bash
cargo build --release
```

Author: Bùi Lê Duy Hoàng (DwHoaq) — Informatics Education K49, Quy Nhon University.
