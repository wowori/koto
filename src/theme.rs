use std::fs;
use std::path::PathBuf;

use ratatui::style::Color;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub name: String,
    pub accent: Color,
    pub playing: Color,
    pub secondary: Color,
    pub muted: Color,
    pub error: Color,
    pub viz_low: Color,
    pub viz_mid: Color,
    pub viz_high: Color,
}

impl Theme {
    /// Pure black & white monochrome theme (default).
    pub fn mono() -> Self {
        Self {
            name: "mono".to_string(),
            accent: Color::White,
            playing: Color::White,
            secondary: Color::Gray,
            muted: Color::DarkGray,
            error: Color::Gray,
            viz_low: Color::DarkGray,
            viz_mid: Color::Gray,
            viz_high: Color::White,
        }
    }

    pub fn ansi() -> Self {
        Self {
            name: "ansi".to_string(),
            accent: Color::Yellow,
            playing: Color::Green,
            secondary: Color::Cyan,
            muted: Color::DarkGray,
            error: Color::Red,
            viz_low: Color::Green,
            viz_mid: Color::Yellow,
            viz_high: Color::LightYellow,
        }
    }

    pub fn amber() -> Self {
        Self {
            name: "amber".to_string(),
            accent: Color::Yellow,
            playing: Color::LightYellow,
            secondary: Color::Gray,
            muted: Color::DarkGray,
            error: Color::Red,
            viz_low: Color::DarkGray,
            viz_mid: Color::Yellow,
            viz_high: Color::LightYellow,
        }
    }

    pub fn nord() -> Self {
        Self {
            name: "nord".to_string(),
            accent: Color::Cyan,
            playing: Color::LightCyan,
            secondary: Color::Blue,
            muted: Color::DarkGray,
            error: Color::Red,
            viz_low: Color::Blue,
            viz_mid: Color::Cyan,
            viz_high: Color::LightCyan,
        }
    }

    pub fn rose() -> Self {
        Self {
            name: "rose".to_string(),
            accent: Color::LightMagenta,
            playing: Color::LightRed,
            secondary: Color::Yellow,
            muted: Color::DarkGray,
            error: Color::Red,
            viz_low: Color::Magenta,
            viz_mid: Color::LightMagenta,
            viz_high: Color::LightRed,
        }
    }

    pub fn builtin_names() -> &'static [&'static str] {
        &["mono", "ansi", "amber", "nord", "rose"]
    }

    pub fn by_name(name: &str) -> Self {
        let lower = name.trim().to_ascii_lowercase();
        match lower.as_str() {
            "mono" | "monochrome" | "bw" => Self::mono(),
            "ansi" | "terminal" => Self::ansi(),
            "amber" | "gold" => Self::amber(),
            "nord" | "ice" => Self::nord(),
            "rose" | "dusk" => Self::rose(),
            _ => load_custom_theme(&lower).unwrap_or_else(Self::mono),
        }
    }

    pub fn apply_override(&mut self, key: &str, val: &str) {
        let Some(color) = parse_color(val) else {
            return;
        };
        match key {
            "accent" | "primary" => self.accent = color,
            "playing" | "active" => self.playing = color,
            "secondary" => self.secondary = color,
            "muted" | "dim" => self.muted = color,
            "error" => self.error = color,
            "viz_low" => self.viz_low = color,
            "viz_mid" => self.viz_mid = color,
            "viz_high" => self.viz_high = color,
            _ => {}
        }
    }
}

pub fn themes_dir() -> PathBuf {
    if let Some(cfg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(cfg).join("koto/themes");
    }
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        return home.join(".config/koto/themes");
    }
    PathBuf::from(".koto_themes")
}

pub fn available_themes() -> Vec<String> {
    let mut names: Vec<String> = Theme::builtin_names().iter().map(|s| (*s).to_string()).collect();
    let dir = themes_dir();
    if let Ok(entries) = fs::read_dir(&dir) {
        let mut custom = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| matches!(e, "toml" | "conf"))
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                let lower = stem.to_ascii_lowercase();
                if !names.contains(&lower) {
                    custom.push(lower);
                }
            }
        }
        custom.sort();
        names.extend(custom);
    }
    names
}

fn load_custom_theme(name: &str) -> Option<Theme> {
    let dir = themes_dir();
    let candidate = [dir.join(format!("{name}.toml")), dir.join(format!("{name}.conf"))]
        .into_iter()
        .find(|p| p.is_file())?;
    let content = fs::read_to_string(candidate).ok()?;

    let mut theme = Theme::mono();
    theme.name = name.to_string();
    for line in content.lines() {
        let cleaned = strip_comment(line).trim();
        if cleaned.is_empty() || cleaned.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = cleaned.split_once('=') {
            let key = k.trim().to_ascii_lowercase();
            let val = unquote(v.trim());
            theme.apply_override(&key, val);
        }
    }
    Some(theme)
}

pub fn parse_color(raw: &str) -> Option<Color> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(hex) = s.strip_prefix('#')
        && hex.len() == 6
    {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        return Some(Color::Rgb(r, g, b));
    }

    match s.as_str() {
        "reset" | "default" => Some(Color::Reset),
        "black" => Some(Color::Black),
        "red" => Some(Color::Red),
        "green" => Some(Color::Green),
        "yellow" => Some(Color::Yellow),
        "blue" => Some(Color::Blue),
        "magenta" => Some(Color::Magenta),
        "cyan" => Some(Color::Cyan),
        "gray" | "grey" => Some(Color::Gray),
        "dark_gray" | "darkgray" | "dark_grey" => Some(Color::DarkGray),
        "light_red" => Some(Color::LightRed),
        "light_green" => Some(Color::LightGreen),
        "light_yellow" => Some(Color::LightYellow),
        "light_blue" => Some(Color::LightBlue),
        "light_magenta" => Some(Color::LightMagenta),
        "light_cyan" => Some(Color::LightCyan),
        "white" => Some(Color::White),
        _ => None,
    }
}

pub(crate) fn strip_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double => return &line[..idx],
            _ => {}
        }
    }
    line
}

pub(crate) fn unquote(s: &str) -> &str {
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_named_and_hex_colors() {
        assert_eq!(parse_color("white"), Some(Color::White));
        assert_eq!(parse_color("dark_gray"), Some(Color::DarkGray));
        assert_eq!(parse_color("#d29c3e"), Some(Color::Rgb(0xd2, 0x9c, 0x3e)));
        assert_eq!(parse_color("invalid"), None);
    }

    #[test]
    fn default_theme_is_monochrome() {
        let t = Theme::mono();
        assert_eq!(t.name, "mono");
        assert_eq!(t.accent, Color::White);
        assert_eq!(t.muted, Color::DarkGray);
    }
}
