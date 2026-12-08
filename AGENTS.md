# AGENTS.md

Guidance for coding agents working in the `koto` repository.

## Project Overview

`koto` is a fast, minimal, borderless terminal music player written in Rust (`edition = "2024"`). It targets large local music libraries with parallel tag scanning, incremental metadata caching, real-time FFT spectrum visualization, album cover art, instant search, queues, `.m3u8` playlists, themes (black-and-white `mono` by default), and full configuration via `~/.config/koto/config.toml`.

## Architecture

- `src/main.rs` — CLI parsing (`--theme`, `--autoplay`, `--no-cache`, `--no-cover`, `--no-viz`, `--config`, `--check-decode`), startup bootstrap, `ratatui::init()` / `ratatui::restore()`, adaptive idle-aware event loop, and saving runtime settings on exit.
- `src/app.rs` — `App` state machine: `MainTab` (`Library`, `Queue`, `Playlists`), Fisher–Yates `play_order` shuffle, `RepeatMode` (`Off`, `All`, `One`), `AutoplayMode`, `up_next` queue, playback `history`, live search, modals, and `KeyMap` action dispatch.
- `src/audio.rs` — `AudioEngine` wrapping `rodio` (`DeviceSinkBuilder`, `Player`, `Decoder::builder()` with `seekable` + `byte_len` + extension hint), allocation-free `TapSource` feeding `SampleRing`, and `SpectrumAnalyzer` (`rustfft` + Hann window + log-spaced frequency bands).
- `src/library.rs` — `load_library` (`WalkDir` + parallel `lofty` probing with `ParseOptions::new().read_cover_art(false)` + TSV metadata cache in `app_cache_dir()/library.tsv`), `.m3u`/`.m3u8` playlist I/O, on-demand cover extraction (`load_cover_bytes`), and multi-term + fuzzy search ranking.
- `src/mpris.rs` — Linux MPRIS2 D-Bus service (`org.mpris.MediaPlayer2.koto`, backed by `zbus` on a dedicated worker thread) exposing playback state, metadata, exported cover art URI (`mpris:artUrl`), seeking, volume, loop/shuffle controls, and a non-Linux no-op stub.
- `src/cover.rs` — `CoverCache`: downscales loaded art immediately to max `128×128`, renders `▀` half-blocks (`Color` / `Mono`) or vinyl fallback, and returns borrowed `Line<'_>` slices (`render_borrowed`) with zero per-frame `String` clones. Art geometry is aspect-corrected for the terminal cell ratio (`cell_aspect`, detected from `TIOCGWINSZ` pixel fields or overridden by `cover_aspect` in config) so narrow fonts like Iosevka do not squash covers.
- `src/theme.rs` — `Theme` definitions (`mono` default, `ansi`, `amber`, `nord`, `rose`), custom theme loading from `themes/*.toml`, and ANSI/hex color parsing.
- `src/config.rs` — `Config`, `KeyMap`, `Action`, `AutoplayMode`, `CoverMode`, cross-platform path helpers (`user_home_dir`, `app_config_dir`, `app_cache_dir`), and comment-preserving `save_runtime_settings`.
- `src/ui.rs` — Borderless Ratatui layout (wide side-by-side and compact tiled modes), `render_viewport_list` (`O(visible_rows)` list rendering), `truncate_width` using `unicode-width`, and centered modal popups.

## Build & Verification Commands

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo build --release
cargo check --target x86_64-pc-windows-gnu
```

Note on Linux: `alsa-lib` development headers (`libasound2-dev` on Debian/Ubuntu, `alsa-lib` on Arch) and `pkg-config` are required to compile `cpal`/`rodio`. Unit tests do not require an active audio device.

## Design Invariants & Conventions

- **Keep UI borderless and terminal-friendly**: Do not add outer `Borders::ALL` around main panels, and always keep backgrounds `Color::Reset` so terminal opacity and themes work cleanly.
- **Keep large-library performance**:
  - Preserve `ParseOptions::new().read_cover_art(false)` during library scans; only decode cover art on demand for the active track.
  - Keep list rendering viewport-sliced (`render_viewport_list`); never construct `ListItem`s for the entire library on every tick.
  - Keep `run_loop` idle-aware (`app.tick()` returns `bool`, skipping `terminal.draw()` when paused/stopped and inactive).
- **Audio thread safety**: Never allocate or take blocking locks inside `TapSource::next()`.
- **Unicode correctness**: Always measure and truncate displayed text by terminal column width (`unicode_width::UnicodeWidthStr` / `truncate_width`), never by `.len()` or `.chars().count()`.
- **Cover geometry**: Never assume a cell is exactly `1:2`; pass the terminal cell aspect (`app.cell_aspect`) into `CoverCache::render_borrowed` so art stays square under narrow or wide fonts.
- **Cross-platform paths**: Use `user_home_dir()`, `app_config_dir()`, and `app_cache_dir()` from `src/config.rs` rather than hardcoding `$HOME`-only lookups.
- **No unnecessary dependencies**: `config.rs`, `theme.rs`, and `library.rs` intentionally avoid `serde`/`toml` crates to keep compile times and binary size minimal.
- **Tests**: Add or update unit tests in the relevant module whenever changing playback, queue/shuffle/repeat, search, config parsing/saving, theme parsing, or UI layout logic.
