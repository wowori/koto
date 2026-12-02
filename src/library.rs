use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use lofty::config::ParseOptions;
use lofty::picture::PictureType;
use lofty::prelude::*;
use lofty::probe::Probe;
use walkdir::WalkDir;

use crate::config::{app_cache_dir, app_config_dir, user_home_dir};

const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "ogg", "wav", "m4a", "aac", "mp4", "aiff", "aif", "caf", "mka",
];

const COVER_FILENAMES: &[&str] = &[
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "cover.webp",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
    "front.jpg",
    "front.jpeg",
    "front.png",
    "album.jpg",
    "album.jpeg",
    "album.png",
];

const CACHE_HEADER: &str = "#KOTO_CACHE_V2";

const MAX_COVER_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Track {
    pub id: usize,
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track_number: Option<u32>,
    pub duration: Option<Duration>,
    pub(crate) search_haystack: String,
    pub(crate) title_lower: String,
}

impl Track {
    pub fn display_artist(&self) -> &str {
        if self.artist.is_empty() {
            "Unknown Artist"
        } else {
            &self.artist
        }
    }

    pub fn display_album(&self) -> &str {
        if self.album.is_empty() {
            "Unknown Album"
        } else {
            &self.album
        }
    }
}

#[derive(Clone, Debug)]
pub struct Playlist {
    pub name: String,
    pub file_path: PathBuf,
    pub track_ids: Vec<usize>,
    pub editable: bool,
}

pub struct LibraryData {
    pub tracks: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub root_label: String,
}

#[derive(Clone)]
struct CachedMeta {
    size: u64,
    mtime_nanos: u64,
    duration_ms: u64,
    track_number: Option<u32>,
    title: String,
    artist: String,
    album: String,
}

pub fn is_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| AUDIO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn default_music_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_MUSIC_DIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(dir);
        if p.exists() {
            return p;
        }
    }

    if let Some(home) = user_home_dir() {
        let user_dirs = home.join(".config/user-dirs.dirs");
        if let Ok(content) = fs::read_to_string(&user_dirs) {
            for line in content.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("XDG_MUSIC_DIR=") {
                    let unquoted = rest.trim().trim_matches('"');
                    let expanded = if let Some(rel) = unquoted.strip_prefix("$HOME/") {
                        home.join(rel)
                    } else if unquoted == "$HOME" {
                        home.clone()
                    } else {
                        PathBuf::from(unquoted)
                    };
                    if expanded.exists() {
                        return expanded;
                    }
                }
            }
        }

        let music = home.join("Music");
        if music.exists() {
            return music;
        }
    }

    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn playlists_dir() -> PathBuf {
    app_config_dir().join("playlists")
}

fn cache_file_path() -> PathBuf {
    app_cache_dir().join("library.tsv")
}

fn file_signature(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    let size = meta.len();
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0);
    Some((size, mtime_nanos))
}

/// Encodes a path so it can be stored in a tab-separated cache without lossy
/// conversion. On Unix the raw `OsStr` bytes are hex-encoded, which keeps
/// non-UTF8 filenames distinct and round-trippable.
#[cfg(unix)]
fn encode_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;

    const HEX: &[u8; 16] = b"0123456789abcdef";
    let bytes = path.as_os_str().as_bytes();
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("u:");
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

#[cfg(unix)]
fn decode_path(encoded: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    fn hex_val(c: u8) -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    }

    let hex = encoded.strip_prefix("u:")?;
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    let raw = hex.as_bytes();
    for pair in raw.as_chunks::<2>().0 {
        let hi = hex_val(pair[0])?;
        let lo = hex_val(pair[1])?;
        bytes.push((hi << 4) | lo);
    }
    Some(PathBuf::from(std::ffi::OsString::from_vec(bytes)))
}

#[cfg(not(unix))]
fn encode_path(path: &Path) -> String {
    format!("s:{}", path.to_string_lossy())
}

#[cfg(not(unix))]
fn decode_path(encoded: &str) -> Option<PathBuf> {
    Some(PathBuf::from(encoded.strip_prefix("s:")?))
}

fn build_track(
    id: usize,
    path: PathBuf,
    title: String,
    artist: String,
    album: String,
    track_number: Option<u32>,
    duration: Option<Duration>,
) -> Track {
    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");

    let title_lower = title.to_lowercase();
    let search_haystack = format!(
        "{} {} {} {}",
        title_lower,
        artist.to_lowercase(),
        album.to_lowercase(),
        file_stem.to_lowercase()
    );

    Track {
        id,
        path,
        title,
        artist,
        album,
        track_number,
        duration,
        search_haystack,
        title_lower,
    }
}

/// Sorts tracks case-insensitively by artist, album, track number, then title.
fn sort_tracks(tracks: &mut [Track]) {
    tracks.sort_by_cached_key(|t| {
        (
            t.artist.to_lowercase(),
            t.album.to_lowercase(),
            t.track_number.unwrap_or(u32::MAX),
            t.title_lower.clone(),
        )
    });
}

pub fn probe_track(id: usize, path: PathBuf) -> Track {
    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();

    let mut title = file_stem;
    let mut artist = String::new();
    let mut album = String::new();
    let mut track_number = None;
    let mut duration = None;

    // Skip reading embedded pictures during library scan to keep startup fast & memory low.
    let parse_opts = ParseOptions::new().read_cover_art(false);
    if let Ok(probe) = Probe::open(&path)
        && let Ok(guessed) = probe.options(parse_opts).guess_file_type()
        && let Ok(tagged) = guessed.read()
    {
        let dur = tagged.properties().duration();
        if !dur.is_zero() {
            duration = Some(dur);
        }
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            if let Some(t) = tag.title().filter(|s| !s.trim().is_empty()) {
                title = t.trim().to_string();
            }
            if let Some(a) = tag.artist().filter(|s| !s.trim().is_empty()) {
                artist = a.trim().to_string();
            }
            if let Some(al) = tag.album().filter(|s| !s.trim().is_empty()) {
                album = al.trim().to_string();
            }
            track_number = tag.track();
        }
    }

    build_track(id, path, title, artist, album, track_number, duration)
}

pub fn load_library(inputs: &[PathBuf], use_cache: bool) -> LibraryData {
    let scan_roots = if inputs.is_empty() {
        vec![default_music_dir()]
    } else {
        inputs.to_vec()
    };

    let root_label = if scan_roots.len() == 1 {
        scan_roots[0].display().to_string()
    } else {
        format!("{} sources", scan_roots.len())
    };

    let mut audio_paths: Vec<PathBuf> = Vec::new();
    let mut m3u_paths: Vec<PathBuf> = Vec::new();

    for root in &scan_roots {
        if root.is_file() {
            if is_audio_file(root) {
                audio_paths.push(root.clone());
            } else if is_playlist_file(root) {
                m3u_paths.push(root.clone());
            }
            continue;
        }

        for entry in WalkDir::new(root)
            .follow_links(true)
            .into_iter()
            .filter_map(Result::ok)
        {
            let p = entry.path();
            if p.is_file() {
                if is_audio_file(p) {
                    audio_paths.push(p.to_path_buf());
                } else if is_playlist_file(p) {
                    m3u_paths.push(p.to_path_buf());
                }
            }
        }
    }

    audio_paths.sort();
    audio_paths.dedup();

    let mut cache = if use_cache {
        load_cache_map()
    } else {
        HashMap::new()
    };

    let mut tracks: Vec<Track> = Vec::with_capacity(audio_paths.len());
    let mut misses: Vec<(PathBuf, Option<(u64, u64)>)> = Vec::new();
    let mut scanned: HashSet<PathBuf> = HashSet::with_capacity(audio_paths.len());

    for path in audio_paths {
        let sig = if use_cache { file_signature(&path) } else { None };
        if let Some((size, mtime_nanos)) = sig
            && let Some(cached) = cache.get(&path)
            && cached.size == size
            && cached.mtime_nanos == mtime_nanos
        {
            let dur = (cached.duration_ms > 0).then(|| Duration::from_millis(cached.duration_ms));
            tracks.push(build_track(
                0,
                path.clone(),
                cached.title.clone(),
                cached.artist.clone(),
                cached.album.clone(),
                cached.track_number,
                dur,
            ));
            scanned.insert(path);
            continue;
        }
        scanned.insert(path.clone());
        misses.push((path, sig));
    }

    let probed_any = !misses.is_empty();
    if probed_any {
        let probed = probe_tracks_parallel(&misses);
        for (track, sig) in probed {
            if use_cache && let Some((size, mtime_nanos)) = sig {
                cache.insert(
                    track.path.clone(),
                    CachedMeta {
                        size,
                        mtime_nanos,
                        duration_ms: track.duration.map(|d| d.as_millis() as u64).unwrap_or(0),
                        track_number: track.track_number,
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                        album: track.album.clone(),
                    },
                );
            }
            tracks.push(track);
        }
    }

    if use_cache {
        let pruned = prune_cache(&mut cache, &scanned, &scan_roots);
        if probed_any || pruned {
            let _ = save_cache_map(&cache);
        }
    }

    sort_tracks(&mut tracks);

    for (idx, track) in tracks.iter_mut().enumerate() {
        track.id = idx;
    }

    let mut path_to_id: HashMap<PathBuf, usize> = tracks
        .iter()
        .map(|t| (canonical_or_self(&t.path), t.id))
        .collect();

    let mut playlists = Vec::new();
    let user_pl_dir = playlists_dir();
    if user_pl_dir.exists()
        && let Ok(entries) = fs::read_dir(&user_pl_dir)
    {
        for entry in entries.filter_map(Result::ok) {
            let p = entry.path();
            if p.is_file() && is_playlist_file(&p) {
                m3u_paths.push(p);
            }
        }
    }

    m3u_paths.sort();
    m3u_paths.dedup();

    for pl_path in m3u_paths {
        let editable = pl_path.starts_with(&user_pl_dir);
        if let Some(pl) = load_m3u_playlist(&pl_path, editable, &mut tracks, &mut path_to_id) {
            playlists.push(pl);
        }
    }

    LibraryData {
        tracks,
        playlists,
        root_label,
    }
}

fn probe_tracks_parallel(items: &[(PathBuf, Option<(u64, u64)>)]) -> Vec<(Track, Option<(u64, u64)>)> {
    if items.len() <= 8 {
        return items
            .iter()
            .map(|(p, sig)| (probe_track(0, p.clone()), *sig))
            .collect();
    }

    let workers = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4)
        .min(items.len());
    let chunk_size = items.len().div_ceil(workers);

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for chunk in items.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                chunk
                    .iter()
                    .map(|(p, sig)| (probe_track(0, p.clone()), *sig))
                    .collect::<Vec<_>>()
            }));
        }

        let mut out = Vec::with_capacity(items.len());
        for handle in handles {
            if let Ok(part) = handle.join() {
                out.extend(part);
            }
        }
        out
    })
}

fn load_cache_map() -> HashMap<PathBuf, CachedMeta> {
    load_cache_map_from(&cache_file_path())
}

fn load_cache_map_from(path: &Path) -> HashMap<PathBuf, CachedMeta> {
    let mut map = HashMap::new();
    let Ok(file) = fs::File::open(path) else {
        return map;
    };
    let mut reader = BufReader::new(file);
    let mut line = String::new();

    if reader.read_line(&mut line).ok().unwrap_or(0) == 0 || line.trim() != CACHE_HEADER {
        return map;
    }

    loop {
        line.clear();
        let Ok(n) = reader.read_line(&mut line) else {
            break;
        };
        if n == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let parts: Vec<&str> = trimmed.split('\t').collect();
        if parts.len() != 8 {
            continue;
        }
        let Ok(size) = parts[1].parse::<u64>() else {
            continue;
        };
        let Ok(mtime_nanos) = parts[2].parse::<u64>() else {
            continue;
        };
        let Ok(duration_ms) = parts[3].parse::<u64>() else {
            continue;
        };
        let track_number = if parts[4].is_empty() {
            None
        } else {
            parts[4].parse::<u32>().ok()
        };
        let Some(path) = decode_path(&unescape_tsv(parts[0])) else {
            continue;
        };

        map.insert(
            path,
            CachedMeta {
                size,
                mtime_nanos,
                duration_ms,
                track_number,
                title: unescape_tsv(parts[5]),
                artist: unescape_tsv(parts[6]),
                album: unescape_tsv(parts[7]),
            },
        );
    }

    map
}

fn save_cache_map(map: &HashMap<PathBuf, CachedMeta>) -> Result<(), std::io::Error> {
    save_cache_map_to(&cache_file_path(), map)
}

fn write_cache_file(
    tmp_path: &Path,
    final_path: &Path,
    map: &HashMap<PathBuf, CachedMeta>,
) -> Result<(), std::io::Error> {
    let file = fs::File::create(tmp_path)?;
    let mut writer = BufWriter::new(file);
    writeln!(writer, "{CACHE_HEADER}")?;
    for (track_path, meta) in map {
        let tn = meta.track_number.map(|n| n.to_string()).unwrap_or_default();
        writeln!(
            writer,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            escape_tsv(&encode_path(track_path)),
            meta.size,
            meta.mtime_nanos,
            meta.duration_ms,
            tn,
            escape_tsv(&meta.title),
            escape_tsv(&meta.artist),
            escape_tsv(&meta.album),
        )?;
    }
    writer.flush()?;
    fs::rename(tmp_path, final_path)
}

fn save_cache_map_to(
    path: &Path,
    map: &HashMap<PathBuf, CachedMeta>,
) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // Unique per process so concurrent writers never clobber each other's temp file.
    let tmp_path = path.with_extension(format!("tsv.{}.tmp", std::process::id()));
    let result = write_cache_file(&tmp_path, path, map);
    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    result
}

/// Drops cached entries that were neither found in this scan nor still exist on
/// disk. Entries outside every scan root are left untouched (and never stat-ed)
/// so opening a small library does not walk a huge global cache.
fn prune_cache(
    cache: &mut HashMap<PathBuf, CachedMeta>,
    scanned: &HashSet<PathBuf>,
    roots: &[PathBuf],
) -> bool {
    let before = cache.len();
    cache.retain(|path, _| {
        scanned.contains(path)
            || !roots.iter().any(|root| path.starts_with(root))
            || path.exists()
    });
    cache.len() != before
}

fn escape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_tsv(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_playlist_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "m3u" | "m3u8"))
        .unwrap_or(false)
}

fn canonical_or_self(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn load_m3u_playlist(
    pl_path: &Path,
    editable: bool,
    tracks: &mut Vec<Track>,
    path_to_id: &mut HashMap<PathBuf, usize>,
) -> Option<Playlist> {
    let raw = fs::read(pl_path).ok()?;
    let decoded = String::from_utf8_lossy(&raw);
    let content = decoded.strip_prefix('\u{feff}').unwrap_or(&decoded);
    let base_dir = pl_path.parent().unwrap_or_else(|| Path::new("."));
    let mut track_ids = Vec::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let raw_path = PathBuf::from(trimmed);
        let resolved = if raw_path.is_absolute() {
            raw_path
        } else {
            base_dir.join(raw_path)
        };
        if !resolved.is_file() || !is_audio_file(&resolved) {
            continue;
        }
        let canon = canonical_or_self(&resolved);
        let id = if let Some(&existing_id) = path_to_id.get(&canon) {
            existing_id
        } else {
            let new_id = tracks.len();
            tracks.push(probe_track(new_id, resolved));
            path_to_id.insert(canon, new_id);
            new_id
        };
        track_ids.push(id);
    }

    let name = pl_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Playlist")
        .to_string();

    Some(Playlist {
        name,
        file_path: pl_path.to_path_buf(),
        track_ids,
        editable,
    })
}

pub fn save_playlist(playlist: &Playlist, tracks: &[Track]) -> Result<(), String> {
    // Build and validate the whole file before touching the filesystem so a bad
    // track path cannot leave a partially written playlist behind.
    let mut out = String::from("#EXTM3U\n");
    for &id in &playlist.track_ids {
        if let Some(track) = tracks.get(id) {
            let Some(track_path) = track.path.to_str() else {
                return Err(format!(
                    "Cannot save playlist: unsupported path for \"{}\"",
                    track.title
                ));
            };
            if track_path.contains(['\n', '\r']) {
                return Err(format!(
                    "Cannot save playlist: unsupported path for \"{}\"",
                    track.title
                ));
            }
            let secs = track.duration.map(|d| d.as_secs() as i64).unwrap_or(-1);
            let label = if track.artist.is_empty() {
                track.title.clone()
            } else {
                format!("{} - {}", track.artist, track.title)
            };
            let label = label.replace(['\r', '\n'], " ");
            out.push_str(&format!("#EXTINF:{secs},{label}\n"));
            out.push_str(track_path);
            out.push('\n');
        }
    }

    if let Some(parent) = playlist.file_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create playlists folder: {e}"))?;
    }

    // Write to a unique sibling and rename over the destination so a concurrent
    // rescan never observes a partially written playlist.
    let ext = playlist
        .file_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m3u");
    let tmp_path = playlist
        .file_path
        .with_extension(format!("{ext}.{}.tmp", std::process::id()));
    let write_result = fs::write(&tmp_path, out)
        .and_then(|()| fs::rename(&tmp_path, &playlist.file_path));
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_result.map_err(|e| format!("Failed to save playlist: {e}"))
}

pub fn sanitize_playlist_filename(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    if cleaned.is_empty() {
        "playlist".to_string()
    } else {
        cleaned
    }
}

/// Extracts cover image bytes from embedded audio tags or common folder cover files.
pub fn load_cover_bytes(track_path: &Path) -> Option<Vec<u8>> {
    load_cover_bytes_with_limit(track_path, MAX_COVER_BYTES)
}

fn load_cover_bytes_with_limit(track_path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    if let Ok(probe) = Probe::open(track_path)
        && let Ok(guessed) = probe.guess_file_type()
        && let Ok(tagged) = guessed.read()
    {
        for tag in [tagged.primary_tag(), tagged.first_tag()].into_iter().flatten() {
            let candidates = tag
                .get_picture_type(PictureType::CoverFront)
                .into_iter()
                .chain(tag.pictures().first());
            for pic in candidates {
                if pic.data().len() as u64 > max_bytes {
                    continue;
                }
                return Some(pic.data().to_vec());
            }
        }
    }

    let parent = track_path.parent()?;
    let entries = fs::read_dir(parent).ok()?;
    let mut best: Option<(usize, PathBuf)> = None;

    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if let Some(priority) = COVER_FILENAMES.iter().position(|&c| c == lower)
            && best.as_ref().is_none_or(|(best_prio, _)| priority < *best_prio)
        {
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if meta.len() > max_bytes {
                continue;
            }
            best = Some((priority, path));
        }
    }

    if let Some((_, cover_path)) = best {
        let bytes = fs::read(cover_path).ok()?;
        if bytes.len() as u64 > max_bytes {
            return None;
        }
        return Some(bytes);
    }

    None
}

/// Scores and filters tracks against a query (multi-term substring + fuzzy subsequence fallback).
pub fn search_tracks(tracks: &[Track], query: &str) -> Vec<usize> {
    let trimmed = query.trim().to_lowercase();
    if trimmed.is_empty() {
        return (0..tracks.len()).collect();
    }

    let terms: Vec<&str> = trimmed.split_whitespace().collect();
    let mut scored: Vec<(i32, usize)> = Vec::new();

    for (idx, track) in tracks.iter().enumerate() {
        if let Some(score) = score_track(track, &trimmed, &terms) {
            scored.push((score, idx));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().map(|(_, idx)| idx).collect()
}

fn score_track(track: &Track, full_query: &str, terms: &[&str]) -> Option<i32> {
    let title_lower = &track.title_lower;

    if title_lower.starts_with(full_query) {
        return Some(1000);
    }
    if title_lower.contains(full_query) {
        return Some(850);
    }

    if terms.iter().all(|term| track.search_haystack.contains(term)) {
        let title_hits = terms.iter().filter(|t| title_lower.contains(**t)).count() as i32;
        return Some(600 + title_hits * 50);
    }

    if let Some(gap_penalty) = fuzzy_subsequence(title_lower, full_query) {
        return Some(400 - gap_penalty.min(300));
    }
    if let Some(gap_penalty) = fuzzy_subsequence(&track.search_haystack, full_query) {
        return Some(250 - gap_penalty.min(200));
    }

    None
}

fn fuzzy_subsequence(haystack: &str, needle: &str) -> Option<i32> {
    let mut h_chars = haystack.chars().enumerate();
    let mut last_idx = 0usize;
    let mut gap_penalty = 0i32;

    for nc in needle.chars().filter(|c| !c.is_whitespace()) {
        let mut found = None;
        for (idx, hc) in h_chars.by_ref() {
            if hc == nc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        gap_penalty += idx.saturating_sub(last_idx + 1) as i32;
        last_idx = idx;
    }

    Some(gap_penalty)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_track(id: usize, title: &str, artist: &str, album: &str) -> Track {
        let haystack = format!(
            "{} {} {}",
            title.to_lowercase(),
            artist.to_lowercase(),
            album.to_lowercase()
        );
        Track {
            id,
            path: PathBuf::from(format!("/music/{title}.flac")),
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            track_number: Some(id as u32 + 1),
            duration: Some(Duration::from_secs(180)),
            search_haystack: haystack,
            title_lower: title.to_lowercase(),
        }
    }

    #[test]
    fn search_ranks_exact_and_supports_fuzzy() {
        let tracks = vec![
            mock_track(0, "Midnight City", "M83", "Hurry Up"),
            mock_track(1, "City Lights", "Nujabes", "Modal Soul"),
            mock_track(2, "Feather", "Nujabes", "Modal Soul"),
        ];

        let exact = search_tracks(&tracks, "city");
        assert_eq!(exact, vec![1, 0]);

        let multi = search_tracks(&tracks, "nujabes soul");
        assert_eq!(multi, vec![1, 2]);

        let fuzzy = search_tracks(&tracks, "fthr");
        assert_eq!(fuzzy, vec![2]);
    }

    #[test]
    fn sort_is_case_insensitive_and_unicode_aware() {
        let mut tracks = vec![
            mock_track(0, "beta", "Ámbar", "Éter"),
            mock_track(1, "Alpha", "alpha", "zzz"),
            mock_track(2, "gamma", "alpha", "zzz"),
            mock_track(3, "Álpha", "Alpha", "zzz"),
            mock_track(4, "A", "zeta", "aa"),
        ];
        sort_tracks(&mut tracks);
        let titles: Vec<&str> = tracks.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["Alpha", "gamma", "Álpha", "A", "beta"]);
    }

    #[test]
    fn search_matches_non_ascii_title_case_insensitively() {
        let tracks = vec![mock_track(0, "Björk – Jóga", "Björk", "Homogenic")];
        assert_eq!(search_tracks(&tracks, "jóga"), vec![0]);
        assert_eq!(search_tracks(&tracks, "JÓGA"), vec![0]);
    }

    #[test]
    fn tsv_escaping_roundtrips_tabs_and_newlines() {
        let raw = "Track\tName\\With\nSpecial\rChars";
        assert_eq!(unescape_tsv(&escape_tsv(raw)), raw);
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};

            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "koto-library-test-{}-{}-{tag}",
                std::process::id(),
                n
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            TempDir(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn cover_bytes_respects_size_limit() {
        let dir = TempDir::new("cover-limit");
        let track = dir.path().join("track.mp3");
        let cover = dir.path().join("cover.jpg");
        fs::write(&cover, vec![0u8; 100]).expect("write fake cover");

        assert!(load_cover_bytes_with_limit(&track, 50).is_none());
        let loaded = load_cover_bytes_with_limit(&track, 100).expect("cover within limit");
        assert_eq!(loaded.len(), 100);
    }

    fn sample_meta() -> CachedMeta {
        CachedMeta {
            size: 1,
            mtime_nanos: 2,
            duration_ms: 0,
            track_number: None,
            title: String::new(),
            artist: String::new(),
            album: String::new(),
        }
    }

    #[cfg(unix)]
    fn non_utf8_path(bytes: &[u8]) -> PathBuf {
        use std::os::unix::ffi::OsStringExt;

        PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec()))
    }

    #[test]
    fn path_encoding_roundtrips_and_distinguishes_non_utf8() {
        let plain = PathBuf::from("/music/a b/c.flac");
        assert_eq!(decode_path(&encode_path(&plain)), Some(plain));

        #[cfg(unix)]
        {
            let first = non_utf8_path(b"/music/one-\xff\xfe.flac");
            let second = non_utf8_path(b"/music/two-\xff\xfd.flac");
            let first_encoded = encode_path(&first);
            let second_encoded = encode_path(&second);

            assert_ne!(first_encoded, second_encoded);
            assert_eq!(decode_path(&first_encoded), Some(first));
            assert_eq!(decode_path(&second_encoded), Some(second));
        }
    }

    #[test]
    fn cache_save_load_roundtrips_metadata_and_paths() {
        let dir = TempDir::new("cache-roundtrip");
        let cache_path = dir.path().join("library.tsv");
        let track_path = PathBuf::from("/music/Track\tName\\With\nSpecial.flac");
        let mut map = HashMap::new();
        map.insert(
            track_path.clone(),
            CachedMeta {
                size: 4242,
                mtime_nanos: 1_234_567_890_123_456_789,
                duration_ms: 98_765,
                track_number: Some(7),
                title: "Tab\there\\and\nnewline".to_string(),
                artist: "Art\\ist".to_string(),
                album: "Al\tbum".to_string(),
            },
        );
        #[cfg(unix)]
        {
            let weird = non_utf8_path(b"/music/weird-\xff\xfe.flac");
            let mut meta = sample_meta();
            meta.title = "Weird".to_string();
            map.insert(weird, meta);
        }

        save_cache_map_to(&cache_path, &map).expect("save cache");
        let loaded = load_cache_map_from(&cache_path);

        assert_eq!(loaded.len(), map.len());
        let meta = loaded.get(&track_path).expect("track entry");
        assert_eq!(meta.size, 4242);
        assert_eq!(meta.mtime_nanos, 1_234_567_890_123_456_789);
        assert_eq!(meta.duration_ms, 98_765);
        assert_eq!(meta.track_number, Some(7));
        assert_eq!(meta.title, "Tab\there\\and\nnewline");
        assert_eq!(meta.artist, "Art\\ist");
        assert_eq!(meta.album, "Al\tbum");

        #[cfg(unix)]
        assert!(loaded.contains_key(&non_utf8_path(b"/music/weird-\xff\xfe.flac")));
    }

    #[test]
    fn cache_ignores_wrong_header() {
        let dir = TempDir::new("cache-header");
        let cache_path = dir.path().join("library.tsv");
        fs::write(
            &cache_path,
            "#KOTO_CACHE_V1\n/fake/path\t1\t2\t3\t\tTitle\tArtist\tAlbum\n",
        )
        .expect("write cache");

        assert!(load_cache_map_from(&cache_path).is_empty());
    }

    #[test]
    fn prune_keeps_scanned_existing_and_foreign_entries() {
        let dir = TempDir::new("prune");
        let root = dir.path().to_path_buf();
        let existing = root.join("existing.flac");
        fs::write(&existing, b"x").expect("write existing file");
        let scanned_only = root.join("scanned-only.flac");
        let deleted = root.join("deleted.flac");
        let foreign_missing = std::env::temp_dir()
            .join("koto-foreign-root")
            .join("missing.flac");

        let mut cache = HashMap::new();
        for path in [&existing, &scanned_only, &deleted, &foreign_missing] {
            cache.insert(path.clone(), sample_meta());
        }
        let scanned: HashSet<PathBuf> = [scanned_only.clone()].into_iter().collect();
        let roots = [root.clone()];

        assert!(prune_cache(&mut cache, &scanned, &roots));
        assert!(cache.contains_key(&existing));
        assert!(cache.contains_key(&scanned_only));
        assert!(!cache.contains_key(&deleted));
        assert!(cache.contains_key(&foreign_missing));
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn playlist_with_bom_and_crlf_loads_tracks() {
        let dir = TempDir::new("m3u-bom");
        let track = dir.path().join("song.mp3");
        fs::write(&track, b"not really audio").expect("write fake track");
        let pl_path = dir.path().join("list.m3u");
        let content = format!(
            "\u{feff}#EXTM3U\r\n#EXTINF:12,Artist - Title\r\n{}\r\n",
            track.to_str().expect("utf8 track path")
        );
        fs::write(&pl_path, content).expect("write playlist");

        let mut tracks = Vec::new();
        let mut path_to_id = HashMap::new();
        let playlist = load_m3u_playlist(&pl_path, false, &mut tracks, &mut path_to_id)
            .expect("playlist loads");

        assert_eq!(playlist.track_ids.len(), 1);
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].path, track);
    }

    #[test]
    fn playlist_with_invalid_utf8_still_loads_ascii_entries() {
        let dir = TempDir::new("m3u-lossy");
        let track = dir.path().join("song.mp3");
        fs::write(&track, b"not really audio").expect("write fake track");
        let pl_path = dir.path().join("list.m3u");

        let mut bytes = b"#EXTM3U\n#bad ".to_vec();
        bytes.extend_from_slice(&[0xff, 0xfe]);
        bytes.push(b'\n');
        bytes.extend_from_slice(track.to_str().expect("utf8 track path").as_bytes());
        bytes.push(b'\n');
        fs::write(&pl_path, bytes).expect("write playlist");

        let mut tracks = Vec::new();
        let mut path_to_id = HashMap::new();
        let playlist = load_m3u_playlist(&pl_path, false, &mut tracks, &mut path_to_id)
            .expect("playlist loads");

        assert_eq!(playlist.track_ids.len(), 1);
        assert_eq!(tracks.len(), 1);
    }

    #[test]
    fn save_sanitizes_newlines_in_metadata_and_reloads() {
        let dir = TempDir::new("m3u-save");
        let track_path = dir.path().join("song.mp3");
        fs::write(&track_path, b"not really audio").expect("write fake track");
        let mut track = probe_track(0, track_path);
        track.title = "My\nTitle".to_string();
        track.artist = "Art\nist".to_string();

        let pl_path = dir.path().join("saved.m3u");
        let playlist = Playlist {
            name: "saved".to_string(),
            file_path: pl_path.clone(),
            track_ids: vec![0],
            editable: true,
        };
        save_playlist(&playlist, std::slice::from_ref(&track)).expect("save playlist");

        let written = fs::read_to_string(&pl_path).expect("read playlist");
        assert!(written.contains("#EXTINF:"));
        assert!(written.contains("Art ist - My Title"));
        assert!(!written.contains("My\nTitle"));
        assert_eq!(written.lines().count(), 3);

        let mut tracks = Vec::new();
        let mut path_to_id = HashMap::new();
        let reloaded = load_m3u_playlist(&pl_path, true, &mut tracks, &mut path_to_id)
            .expect("playlist reloads");
        assert_eq!(reloaded.track_ids.len(), 1);
        assert_eq!(reloaded.track_ids[0], 0);
    }

    #[cfg(unix)]
    #[test]
    fn save_rejects_non_utf8_track_path_without_writing() {
        let dir = TempDir::new("m3u-nonutf8");
        let mut track = mock_track(0, "Bad Path", "", "");
        track.path = non_utf8_path(b"/music/bad-\xff\xfe.flac");
        let pl_path = dir.path().join("bad.m3u");
        let original = b"#EXTM3U\n/original/path.mp3\n";
        fs::write(&pl_path, original).expect("write original playlist");
        let playlist = Playlist {
            name: "bad".to_string(),
            file_path: pl_path.clone(),
            track_ids: vec![0],
            editable: true,
        };

        let err = save_playlist(&playlist, std::slice::from_ref(&track)).unwrap_err();
        assert!(err.contains("unsupported path"));
        assert!(err.contains("Bad Path"));
        assert_eq!(fs::read(&pl_path).expect("read playlist"), original.to_vec());
    }
}
