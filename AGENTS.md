# AGENTS.md

Guidelines for contributors and coding agents working on **InlayLyric**.

## Architecture

- **Tech stack**: Rust + Tauri 2 (`src-tauri/`) with a static zero-bundler frontend (`ui/`).
- **Backend modules (`src-tauri/src/`)**:
  - `capture/` — Windows WASAPI loopback audio capture, device enumeration, ring buffer, resampling.
  - `recognize/` — Multi-source audio fingerprinting (NetEase, Shazam, QQ Music, ACRCloud, AudD), song-switch detector, and per-provider token-bucket rate limiter / circuit breaker.
  - `lyrics/` — LRC parser, multi-source lyrics fetcher (NetEase, QQ Music, LRCLIB), SQLite WAL cache.
  - `media/` — Windows SMTC session reader and local NetEase Cloud Music log reader.
  - `desktop/` — Tauri windows, system tray, taskbar UIA placement & z-order management, global hotkeys, autostart, cover accent extraction.
- **Frontend (`ui/`)**:
  - `shared/tokens.css` — Shared Warm Porcelain (light) & Smoked Glass (dark) monochrome design tokens.
  - `taskbar.{html,css,js}` — Fixed-size taskbar capsule with WebGL rim light and optical text centering.
  - `taskbar-menu.{html,css,js}` — Theme-synced custom context menu with flyout submenus.
  - `index.html`, `style.css`, `app.js` — Warm Porcelain settings window with 1:1 live preview and instant auto-save.
  - `desk.{html,css,js}` — Floating desktop lyrics capsule.

## Engineering Rules

- **Code style**: Prioritize readability, clear module boundaries, stateful logic encapsulated on structs, and concise functional comments only.
- **Windows COM safety**: Never initialize MTA COM (`CoInitializeEx(COINIT_MULTITHREADED)`) on the Tauri main thread (conflicts with `OleInitialize` / STA). Keep WASAPI setup on dedicated worker threads and always free COM allocations (`CoTaskMemFree`).
- **UI restraint**: Preserve the restrained monochrome Warm Porcelain / Smoked Glass visual language. Avoid flashy gradients, default Windows blue accents, or native browser `title` hover tooltips.
- **Licensing & attribution**: Project license is `AGPL-3.0-only`. When porting or referencing external code/protocols, add provenance comments at the top of the file and update `NOTICE.md`. Never hardcode user accounts, cookies, or API keys.

## Build & Verification

```powershell
# JS syntax check
node --check ui/app.js
node --check ui/taskbar.js
node --check ui/taskbar-menu.js

# Rust unit tests & build
cd src-tauri
cargo test
cargo build
```
