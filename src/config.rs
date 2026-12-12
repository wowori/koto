use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::theme::{Theme, strip_comment, unquote};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    PlayPause,
    Next,
    Prev,
    SeekForward,
    SeekBackward,
    VolumeUp,
    VolumeDown,
    Search,
    QueueAdd,
    QueueNext,
    Shuffle,
    Repeat,
    Visualizer,
    CoverMode,
    CycleTheme,
    Rescan,
    TabLibrary,
    TabQueue,
    TabPlaylists,
    AddToPlaylist,
    PlayPlaylist,
    NewPlaylist,
    DeletePlaylist,
    DeleteTrack,
    SaveQueue,
    RemoveItem,
    ClearQueue,
    MoveDown,
    MoveUp,
    Help,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverMode {
    Color,
    Mono,
    Hidden,
}

impl CoverMode {
    pub fn next(self) -> Self {
        match self {
            Self::Color => Self::Mono,
            Self::Mono => Self::Hidden,
            Self::Hidden => Self::Color,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::Mono => "Mono",
            Self::Hidden => "Hidden",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "color" | "rgb" => Some(Self::Color),
            "mono" | "monochrome" | "ansi" | "bw" => Some(Self::Mono),
            "hidden" | "off" | "none" => Some(Self::Hidden),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyBind {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
}

impl KeyBind {
    pub fn matches(&self, ev: KeyEvent) -> bool {
        if self.code != ev.code {
            return false;
        }
        // Terminals differ on whether uppercase Char('P') includes SHIFT in modifiers.
        match self.code {
            KeyCode::Char(c) if !c.is_ascii_alphabetic() || c.is_ascii_uppercase() => {
                let norm_self = self.modifiers - KeyModifiers::SHIFT;
                let norm_ev = ev.modifiers - KeyModifiers::SHIFT;
                norm_self == norm_ev
            }
            _ => self.modifiers == ev.modifiers,
        }
    }
}

#[derive(Clone, Debug)]
pub struct KeyMap {
    bindings: HashMap<Action, Vec<(String, KeyBind)>>,
}

impl Default for KeyMap {
    fn default() -> Self {
        let mut map = Self {
            bindings: HashMap::new(),
        };
        for (action, spec) in DEFAULT_KEYS {
            map.set_from_spec(*action, spec);
        }
        map
    }
}

impl KeyMap {
    pub fn set_from_spec(&mut self, action: Action, spec: &str) {
        let parsed: Vec<(String, KeyBind)> = spec
            .split(',')
            .filter_map(|part| {
                let raw = part.trim();
                parse_keybind(raw).map(|kb| (raw.to_string(), kb))
            })
            .collect();
        if !parsed.is_empty() {
            self.bindings.insert(action, parsed);
        }
    }

    pub fn matches(&self, action: Action, key: KeyEvent) -> bool {
        self.bindings
            .get(&action)
            .is_some_and(|list| list.iter().any(|(_, kb)| kb.matches(key)))
    }

    pub fn display(&self, action: Action) -> String {
        self.bindings
            .get(&action)
            .map(|list| {
                list.iter()
                    .map(|(s, _)| s.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .unwrap_or_default()
    }

    pub fn primary(&self, action: Action) -> &str {
        self.bindings
            .get(&action)
            .and_then(|list| list.first())
            .map(|(s, _)| s.as_str())
            .unwrap_or("")
    }
}

const DEFAULT_KEYS: &[(Action, &str)] = &[
    (Action::PlayPause, "space"),
    (Action::Next, "n, ], >, shift+right"),
    (Action::Prev, "b, [, <, shift+left"),
    (Action::SeekForward, "right"),
    (Action::SeekBackward, "left"),
    (Action::VolumeUp, "+, ="),
    (Action::VolumeDown, "-, _"),
    (Action::Search, "/"),
    (Action::QueueAdd, "a"),
    (Action::QueueNext, "i"),
    (Action::Shuffle, "s"),
    (Action::Repeat, "r"),
    (Action::Visualizer, "v"),
    (Action::CoverMode, "m"),
    (Action::CycleTheme, "t"),
    (Action::Rescan, "R"),
    (Action::TabLibrary, "1"),
    (Action::TabQueue, "2"),
    (Action::TabPlaylists, "3"),
    (Action::AddToPlaylist, "p"),
    (Action::PlayPlaylist, "P"),
    (Action::NewPlaylist, "N"),
    (Action::DeletePlaylist, "D"),
    (Action::DeleteTrack, "D"),
    (Action::SaveQueue, "S"),
    (Action::RemoveItem, "d, del"),
    (Action::ClearQueue, "c"),
    (Action::MoveDown, "J"),
    (Action::MoveUp, "K"),
    (Action::Help, "?"),
    (Action::Quit, "q"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoplayMode {
    Random,
    First,
    Off,
}

impl AutoplayMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "random" | "shuffle" => Some(Self::Random),
            "first" | "start" => Some(Self::First),
            "off" | "none" | "false" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub music_dir: Option<PathBuf>,
    pub autoplay: AutoplayMode,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: String,
    pub visualizer: String,
    pub cover_mode: CoverMode,
    /// Cell width/height ratio override for cover art; `None` = detect from terminal.
    pub cover_aspect: Option<f32>,
    pub seek_step: i64,
    pub volume_step: u8,
    pub theme: Theme,
    pub keys: KeyMap,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            music_dir: None,
            autoplay: AutoplayMode::Random,
            volume: 80,
            shuffle: false,
            repeat: "off".to_string(),
            visualizer: "bars".to_string(),
            cover_mode: CoverMode::Color,
            cover_aspect: None,
            seek_step: 5,
            volume_step: 5,
            theme: Theme::mono(),
            keys: KeyMap::default(),
        }
    }
}

pub(crate) fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn app_config_dir() -> PathBuf {
    if let Some(cfg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(cfg).join("koto");
    }
    if cfg!(windows)
        && let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty())
    {
        return PathBuf::from(appdata).join("koto");
    }
    if let Some(home) = user_home_dir() {
        return home.join(".config/koto");
    }
    PathBuf::from(".koto")
}

pub(crate) fn app_cache_dir() -> PathBuf {
    if let Some(cache) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(cache).join("koto");
    }
    if cfg!(windows)
        && let Some(local) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())
    {
        return PathBuf::from(local).join("koto");
    }
    if let Some(home) = user_home_dir() {
        return home.join(".cache/koto");
    }
    PathBuf::from(".koto_cache")
}

pub fn config_path() -> PathBuf {
    app_config_dir().join("config.toml")
}

pub fn default_config_template() -> &'static str {
    r#"# koto configuration

[general]
# Default music folder (empty = XDG_MUSIC_DIR or ~/Music)
# music_dir = "/home/user/Music"
# Track to play on startup: random | first | off
autoplay = "random"
volume = 80
shuffle = false
# off | playlist | one
repeat = "off"
# bars | wave | off
visualizer = "bars"
# color | mono | hidden
cover = "color"
# Character cell width/height ratio, so cover art stays square under narrow fonts.
# "auto" reads the real cell size from the terminal (kitty, foot, wezterm);
# set a number like 0.42 (Iosevka) when auto detects nothing.
# cover_aspect = "auto"
seek_step = 5
volume_step = 5
# Built-in: mono | ansi | amber | nord | rose (or file in ~/.config/koto/themes/)
theme = "mono"

[theme]
# Override any theme slot (reset, white, gray, dark_gray, red, green, yellow, blue, magenta, cyan, or #RRGGBB)
# accent = "white"
# playing = "white"
# secondary = "gray"
# muted = "dark_gray"
# error = "gray"
# viz_low = "dark_gray"
# viz_mid = "gray"
# viz_high = "white"

[keys]
# Comma-separated bindings per action (e.g. "n, ], >, shift+right")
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
"#
}

pub fn load_or_create_config() -> Config {
    let path = config_path();
    if !path.exists() {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&path, default_config_template());
        return Config::default();
    }
    load_config_from(&path)
}

pub fn load_config_from(path: &Path) -> Config {
    let mut cfg = Config::default();
    let Ok(content) = fs::read_to_string(path) else {
        return cfg;
    };

    let mut section = String::new();
    let mut theme_overrides: Vec<(String, String)> = Vec::new();

    for line in content.lines() {
        let cleaned = strip_comment(line).trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.starts_with('[') && cleaned.ends_with(']') {
            section = cleaned[1..cleaned.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        let Some((k, v)) = cleaned.split_once('=') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = unquote(v.trim());

        match section.as_str() {
            "general" | "" => match key.as_str() {
                "music_dir" if !val.is_empty() => cfg.music_dir = Some(expand_tilde(val)),
                "autoplay" => {
                    if let Some(mode) = AutoplayMode::parse(val) {
                        cfg.autoplay = mode;
                    }
                }
                "volume" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.volume = n.min(150);
                    }
                }
                "shuffle" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.shuffle = b;
                    }
                }
                "repeat" => cfg.repeat = val.to_ascii_lowercase(),
                "visualizer" => cfg.visualizer = val.to_ascii_lowercase(),
                "cover" | "cover_mode" => {
                    if let Some(mode) = CoverMode::parse(val) {
                        cfg.cover_mode = mode;
                    }
                }
                "cover_aspect" | "cell_aspect" => cfg.cover_aspect = parse_cell_aspect(val),
                "seek_step" => {
                    if let Ok(n) = val.parse::<i64>() {
                        cfg.seek_step = n.clamp(1, 60);
                    }
                }
                "volume_step" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.volume_step = n.clamp(1, 50);
                    }
                }
                "theme" if !val.is_empty() => cfg.theme = Theme::by_name(val),
                _ => {}
            },
            "theme" => {
                theme_overrides.push((key, val.to_string()));
            }
            "keys" => {
                if let Some(action) = parse_action(&key) {
                    cfg.keys.set_from_spec(action, val);
                }
            }
            _ => {}
        }
    }

    for (k, v) in theme_overrides {
        cfg.theme.apply_override(&k, &v);
    }

    cfg
}

pub struct RuntimeSettings {
    pub volume: u16,
    pub shuffle: bool,
    pub repeat: String,
    pub visualizer: String,
    pub cover: String,
    pub theme: Option<String>,
}

/// Updates runtime settings inside `[general]` of `config.toml`, preserving
/// all comments, `[theme]`, `[keys]`, and custom fields.
pub fn save_runtime_settings(path: &Path, settings: &RuntimeSettings) {
    let existing = fs::read_to_string(path).unwrap_or_else(|_| default_config_template().to_string());
    let mut updates: Vec<(&str, String)> = vec![
        ("volume", settings.volume.to_string()),
        ("shuffle", settings.shuffle.to_string()),
        ("repeat", format!("\"{}\"", settings.repeat)),
        ("visualizer", format!("\"{}\"", settings.visualizer)),
        ("cover", format!("\"{}\"", settings.cover)),
    ];
    if let Some(theme_name) = &settings.theme {
        updates.push(("theme", format!("\"{theme_name}\"")));
    }

    let mut out_lines: Vec<String> = Vec::new();
    let mut section = String::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut general_end_idx: Option<usize> = None;

    for raw_line in existing.lines() {
        let cleaned = strip_comment(raw_line).trim();
        if cleaned.starts_with('[') && cleaned.ends_with(']') {
            if section == "general" && general_end_idx.is_none() {
                general_end_idx = Some(out_lines.len());
            }
            section = cleaned[1..cleaned.len() - 1].trim().to_ascii_lowercase();
            out_lines.push(raw_line.to_string());
            continue;
        }

        if section == "general"
            && let Some((k, _)) = cleaned.split_once('=')
        {
            let key = k.trim().to_ascii_lowercase();
            if let Some((_, new_val)) = updates.iter().find(|(uk, _)| *uk == key.as_str()) {
                seen.push(match key.as_str() {
                    "volume" => "volume",
                    "shuffle" => "shuffle",
                    "repeat" => "repeat",
                    "visualizer" => "visualizer",
                    "cover" => "cover",
                    "theme" => "theme",
                    _ => "",
                });
                out_lines.push(format!("{key} = {new_val}"));
                continue;
            }
        }

        out_lines.push(raw_line.to_string());
    }

    let missing: Vec<String> = updates
        .iter()
        .filter(|(k, _)| !seen.contains(k))
        .map(|(k, v)| format!("{k} = {v}"))
        .collect();

    if !missing.is_empty() {
        if let Some(idx) = general_end_idx {
            // Insert before trailing blank lines preceding the next section
            let mut insert_at = idx;
            while insert_at > 0 && out_lines[insert_at - 1].trim().is_empty() {
                insert_at -= 1;
            }
            for (offset, line) in missing.into_iter().enumerate() {
                out_lines.insert(insert_at + offset, line);
            }
        } else if section == "general" {
            out_lines.extend(missing);
        } else {
            out_lines.push(String::new());
            out_lines.push("[general]".to_string());
            out_lines.extend(missing);
        }
    }

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut joined = out_lines.join("\n");
    joined.push('\n');
    let _ = fs::write(path, joined);
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = user_home_dir()
    {
        return home.join(rest);
    }
    PathBuf::from(raw)
}

fn parse_cell_aspect(raw: &str) -> Option<f32> {
    let raw = raw.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("auto") {
        return None;
    }
    raw.parse::<f32>()
        .ok()
        .filter(|aspect| aspect.is_finite())
        .map(|aspect| aspect.clamp(0.2, 1.0))
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn parse_action(key: &str) -> Option<Action> {
    Some(match key {
        "play_pause" => Action::PlayPause,
        "next" => Action::Next,
        "prev" | "previous" => Action::Prev,
        "seek_forward" => Action::SeekForward,
        "seek_backward" => Action::SeekBackward,
        "volume_up" => Action::VolumeUp,
        "volume_down" => Action::VolumeDown,
        "search" => Action::Search,
        "queue_add" => Action::QueueAdd,
        "queue_next" => Action::QueueNext,
        "shuffle" => Action::Shuffle,
        "repeat" => Action::Repeat,
        "visualizer" => Action::Visualizer,
        "cover_mode" => Action::CoverMode,
        "cycle_theme" | "theme" => Action::CycleTheme,
        "rescan" => Action::Rescan,
        "tab_library" => Action::TabLibrary,
        "tab_queue" => Action::TabQueue,
        "tab_playlists" => Action::TabPlaylists,
        "add_to_playlist" => Action::AddToPlaylist,
        "play_playlist" => Action::PlayPlaylist,
        "new_playlist" => Action::NewPlaylist,
        "delete_playlist" => Action::DeletePlaylist,
        "delete_track" => Action::DeleteTrack,
        "save_queue" => Action::SaveQueue,
        "remove_item" => Action::RemoveItem,
        "clear_queue" => Action::ClearQueue,
        "move_down" => Action::MoveDown,
        "move_up" => Action::MoveUp,
        "help" => Action::Help,
        "quit" => Action::Quit,
        _ => return None,
    })
}

pub fn parse_keybind(raw: &str) -> Option<KeyBind> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Handle literal '+' or 'ctrl++' cleanly
    if trimmed == "+" {
        return Some(KeyBind {
            code: KeyCode::Char('+'),
            modifiers: KeyModifiers::NONE,
        });
    }

    let parts: Vec<&str> = trimmed.split('+').collect();
    let mut modifiers = KeyModifiers::NONE;
    for &m in &parts[..parts.len() - 1] {
        match m.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers |= KeyModifiers::CONTROL,
            "alt" => modifiers |= KeyModifiers::ALT,
            "shift" => modifiers |= KeyModifiers::SHIFT,
            _ => return None,
        }
    }

    let key_part = parts.last()?.trim();
    let code = match key_part.to_ascii_lowercase().as_str() {
        "space" => KeyCode::Char(' '),
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "del" | "delete" => KeyCode::Delete,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        _ => {
            let mut chars = key_part.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if modifiers.contains(KeyModifiers::SHIFT) && ch.is_ascii_alphabetic() {
                KeyCode::Char(ch.to_ascii_uppercase())
            } else {
                KeyCode::Char(ch)
            }
        }
    };

    Some(KeyBind { code, modifiers })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keybinds_and_matches_events() {
        let kb = parse_keybind("shift+right").unwrap();
        assert!(kb.matches(KeyEvent::new(KeyCode::Right, KeyModifiers::SHIFT)));

        let upper = parse_keybind("P").unwrap();
        assert!(upper.matches(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT)));
        assert!(upper.matches(KeyEvent::new(KeyCode::Char('P'), KeyModifiers::NONE)));

        let plus = parse_keybind("+").unwrap();
        assert!(plus.matches(KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE)));
    }

    #[test]
    fn loads_custom_config_sections() {
        let tmp = std::env::temp_dir().join("koto_test_config.toml");
        fs::write(
            &tmp,
            r##"
[general]
volume = 65
shuffle = true
repeat = "playlist"
cover = "mono"
theme = "amber"

[theme]
accent = "#ffaa00"

[keys]
next = "l, right"
"##,
        )
        .unwrap();

        let cfg = load_config_from(&tmp);
        let _ = fs::remove_file(&tmp);

        assert_eq!(cfg.volume, 65);
        assert!(cfg.shuffle);
        assert_eq!(cfg.repeat, "playlist");
        assert_eq!(cfg.cover_mode, CoverMode::Mono);
        assert_eq!(cfg.theme.name, "amber");
        assert_eq!(
            cfg.theme.accent,
            ratatui::style::Color::Rgb(0xff, 0xaa, 0x00)
        );
        assert!(
            cfg.keys
                .matches(Action::Next, KeyEvent::from(KeyCode::Char('l')))
        );
    }

    #[test]
    fn parses_cover_aspect_override() {
        let tmp = std::env::temp_dir().join("koto_test_cover_aspect.toml");

        fs::write(&tmp, "[general]\ncover_aspect = 0.42\n").unwrap();
        assert_eq!(load_config_from(&tmp).cover_aspect, Some(0.42));

        fs::write(&tmp, "[general]\ncover_aspect = 0.01\n").unwrap();
        assert_eq!(load_config_from(&tmp).cover_aspect, Some(0.2));

        fs::write(&tmp, "[general]\ncover_aspect = \"auto\"\n").unwrap();
        assert_eq!(load_config_from(&tmp).cover_aspect, None);

        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn saves_runtime_settings_preserving_comments_and_keys() {
        let tmp = std::env::temp_dir().join("koto_test_save_config.toml");
        fs::write(
            &tmp,
            "# keep comment\n[general]\nautoplay = \"random\"\nvolume = 80\nshuffle = false\n\n[keys]\nnext = \"l\"\n",
        )
        .unwrap();

        save_runtime_settings(
            &tmp,
            &RuntimeSettings {
                volume: 55,
                shuffle: true,
                repeat: "playlist".into(),
                visualizer: "wave".into(),
                cover: "mono".into(),
                theme: Some("amber".into()),
            },
        );

        let content = fs::read_to_string(&tmp).unwrap();
        assert!(content.contains("# keep comment"));
        assert!(content.contains("next = \"l\""));

        let loaded = load_config_from(&tmp);
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.autoplay, AutoplayMode::Random);
        assert_eq!(loaded.volume, 55);
        assert!(loaded.shuffle);
        assert_eq!(loaded.repeat, "playlist");
        assert_eq!(loaded.visualizer, "wave");
        assert_eq!(loaded.cover_mode, CoverMode::Mono);
        assert_eq!(loaded.theme.name, "amber");
    }
}
