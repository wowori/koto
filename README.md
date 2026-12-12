# koto

A fast, borderless terminal music player written in Rust. Designed for large local libraries with instant search, album cover art, real-time spectrum visualization, playlists, queues, and full configuration.

![koto monochrome default](assets/screenshot-mono.png)

![koto live search and amber theme](assets/screenshot-search.png)

## Features

- **Fast startup & low overhead**:
  - Parallel tag probing across CPU cores (`read_cover_art(false)` skips embedded images during scan).
  - Incremental metadata cache (`~/.cache/koto/library.tsv`) keyed by file size and modification time — 500+ track libraries open almost instantaneously.
  - Viewport-only UI rendering (`O(visible_rows)` per frame), zero-copy cover line borrowing, `128×128` thumbnail cap for loaded art, and idle-aware redraws (`~0%` CPU when paused or stopped).
- **Borderless, themeable UI**:
  - Built-in themes: `mono` (default black & white monochrome), `ansi` (follows your terminal's ANSI palette), `amber`, `nord`, and `rose`.
  - Custom theme files in `~/.config/koto/themes/*.toml` or inline overrides in `config.toml` (supports ANSI color names and `#RRGGBB` hex).
  - Uses `Color::Reset` backgrounds so terminal opacity and background colors shine through.
- **Album cover art**: extracts embedded artwork (ID3, FLAC, MP4, OGG) or folder images (`cover.jpg`, `folder.png`, `front.png`, etc.), rendered with `▀` half-blocks (`Color` / `Mono` / `Hidden` via `m`).
- **Real-time visualizer**: lock-free-friendly `SampleRing` tap + Hann-windowed `rustfft` spectrum analyzer with `Bars`, `Wave`, and `Off` modes (`v`).
- **Queue & playlists**:
  - `a` appends any track (from Library, Search, or Playlists) to the queue; `i` inserts it up next.
  - Standard `.m3u` / `.m3u8` playlist support (`~/.config/koto/playlists/`), plus creating (`N`), deleting (`D`), playing whole playlists (`P`), and saving queues (`S`).
  - Delete track files from disk right in the player (`D` in Library / Queue / Playlist tracks, with a confirmation dialog); the track disappears from the library, queue, history, and playlists.
- **Instant search (`/`)**: multi-term substring + fuzzy matching across title, artist, album, and filename. Press `Enter` inside search to play immediately, or `Ctrl+a` to queue without interrupting playback.
- **Shuffle & repeat**: whole-list Fisher–Yates shuffle (`s`) with no repeats until the list finishes, and repeat modes (`r`: `Off` → `Playlist` → `One`).
- **Wide format support**: MP3, FLAC, M4A (AAC/ALAC), OGG Vorbis, WAV, AIFF, CAF, MKA via `rodio` + `symphonia`.

## Installation

### Prebuilt binaries

Download ready-to-run binaries for **Linux**, **Windows (`.exe`)**, and **macOS** from the [Releases](https://github.com/wowori/koto/releases/latest) page.

### Build from source

Requires Rust (`cargo`) and ALSA development headers on Linux (`alsa-lib` / `libasound2-dev`).

```bash
git clone https://github.com/wowori/koto.git
cd koto
cargo build --release
install -m 755 target/release/koto ~/.local/bin/koto
```

Or install directly with Cargo:

```bash
cargo install --path .
```

## Usage

```bash
koto [OPTIONS] [PATH...]
```

If no path is specified, `koto` uses `music_dir` from `config.toml`, falling back to `XDG_MUSIC_DIR` or `~/Music`.

### CLI Options

| Flag | Description |
|---|---|
| `-t, --theme <NAME>` | Select theme (`mono`, `ansi`, `amber`, `nord`, `rose`, or custom theme name) |
| `--autoplay <MODE>` | Track to play on startup (`random`, `first`, or `off`) |
| `--no-cache` | Bypass metadata cache on startup |
| `--no-cover` | Start with cover art hidden |
| `--no-viz` | Start with visualizer disabled |
| `--config` | Print the config file path |
| `-h, --help` | Show help |
| `-V, --version` | Show version |

## Configuration (`~/.config/koto/config.toml`)

On first run, `koto` creates `~/.config/koto/config.toml` with documented defaults. Runtime changes (volume, shuffle, repeat, visualizer, cover mode, and theme) are automatically persisted back to `config.toml` on exit without overwriting your comments or custom bindings:

```toml
[general]
# music_dir = "/home/user/Music"
autoplay = "random"  # random | first | off
volume = 80
shuffle = false
repeat = "off"       # off | playlist | one
visualizer = "bars"  # bars | wave | off
cover = "color"      # color | mono | hidden
# Cell width/height ratio for cover art; "auto" reads the terminal cell size.
# Set a number (e.g. 0.42 for Iosevka, 0.5 for Fira Code) if auto detects nothing.
cover_aspect = "auto"
seek_step = 5
volume_step = 5
theme = "mono"       # mono | ansi | amber | nord | rose | <custom>

[theme]
# Override any slot (reset, white, gray, dark_gray, red, green, yellow, blue, magenta, cyan, or #RRGGBB)
# accent = "#ffffff"
# playing = "#ffffff"
# secondary = "#a6a6a6"
# muted = "#5c5c5c"

[keys]
play_pause = "space"
next = "n, ], >, shift+right"
prev = "b, [, <, shift+left"
seek_forward = "right"
seek_backward = "left"
volume_up = "+, ="
volume_down = "-, _"
search = "/"
queue_add = "a"
queue_next = "i"
shuffle = "s"
repeat = "r"
visualizer = "v"
cover_mode = "m"
cycle_theme = "t"
rescan = "R"
tab_library = "1"
tab_queue = "2"
tab_playlists = "3"
add_to_playlist = "p"
play_playlist = "P"
new_playlist = "N"
delete_playlist = "D"
delete_track = "D"
save_queue = "S"
remove_item = "d, del"
clear_queue = "c"
move_down = "J"
move_up = "K"
help = "?"
quit = "q"
```

## Default Keybindings

| Key | Action |
|---|---|
| `Space` | Play / Pause |
| `Enter` | Play selected track (or open playlist) |
| `↑` / `↓` or `j` / `k` | Navigate list |
| `/` | Search (`Enter` play now, `Ctrl+a` queue, `Ctrl+i` play next, `Esc` close) |
| `a` / `i` | Add to queue / Play next |
| `n` / `]` / `>` / `Shift+→` | Next track (skip) |
| `b` / `[` / `<` / `Shift+←` | Previous track |
| `←` / `→` | Seek `-5s` / `+5s` |
| `+` / `-` | Volume `+5%` / `-5%` |
| `s` / `r` | Shuffle / Repeat (`Off` → `Playlist` → `One`) |
| `v` / `m` / `t` | Visualizer style / Cover mode / Cycle theme |
| `1` / `2` / `3` or `Tab` | Library / Queue / Playlists |
| `p` / `P` | Add track to playlist / Play whole playlist |
| `N` / `D` | New / Delete playlist |
| `D` (Library / Queue / Playlist tracks) | Delete track file from disk (asks for confirmation) |
| `S` / `c` / `d` | Save queue / Clear queue / Remove item |
| `J` / `K` | Move track down / up in queue |
| `R` | Rescan music library |
| `?` / `q` | Keybindings help / Quit |

## License

MIT
