<div align="center">

<img src="assets/handson-cloud.svg" alt="Handson Cloud Icon" width="112" />

# Handson-rs

**High-speed Rust desktop control, screen capture, UI Automation, and low-latency audio engine for Windows AI agents.**

[![Rust](https://img.shields.io/badge/rust-2021-orange?logo=rust)](Cargo.toml)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-0078D6?logo=windows&logoColor=white)](#)
[![MCP](https://img.shields.io/badge/MCP-stdio-purple)](#mcp-server)
[![License](https://img.shields.io/badge/license-MIT-green)](LICENSE)

</div>

---

## Why Handson-rs?

`handson-rs` is the native Rust core designed to power real-time voice-and-screen desktop agents (such as **Beacon / FMI**), replacing slow Python screenshot + PNG + sleep loops with direct Win32 and WASAPI primitives:

- **Zero-copy-style RGBA screen capture & frame diffing** (`BitBlt` + `GetDIBits`, changed-region bounding box) without forced PNG encoding on every tick.
- **Direct Win32 `SendInput`** for sub-millisecond mouse movement, clicks, scroll, hotkeys, and full Unicode typing (accents, Spanish punctuation, symbols).
- **Hardware safety override (`SafetyGuard`)** that immediately yields control on physical mouse movement or double-`Esc` tap.
- **Native `IUIAutomation` inspector** for sub-10 ms accessibility tree reading (buttons, inputs, focus, screen reading).
- **16 kHz mono WASAPI ring buffer** (`cpal`) ready for streaming VAD and speech models.
- **Stdio MCP JSON-RPC server** exposing `screen_size`, `screenshot`, `uia_tree`, `mouse_move`, `mouse_click`, `mouse_scroll`, `type_text`, `hotkey`, `windows_list`, `window_focus`, `control_status`, and `control_reset`.

## Build & Run

```powershell
cargo test
cargo build --release
.\target\release\handson-rs.exe bench 10
.\target\release\handson-rs.exe serve
```

## Measured Baseline (1536×864 Windows Desktop)

| Operation | Python `handson` | `handson-rs` (Release) | Speedup |
| --- | ---: | ---: | ---: |
| Screen capture (raw RGBA) | — | **33.24 ms** | **18.0×** vs PNG |
| Screen capture + PNG | 598.55 ms | **57.22 ms** (`33.24 + 23.98`) | **10.5×** |
| Frame pixel diff | — | **10.58 ms** | — |
| UI Automation tree (`uia`) | 3,896.07 ms | **348.60 ms** | **11.2×** |

## License

[MIT](LICENSE)
