mod app;
mod audio;
mod config;
mod cover;
mod library;
mod mpris;
mod theme;
mod ui;

use std::path::PathBuf;
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyEventKind};

use crate::app::App;
use crate::audio::AudioEngine;
use crate::config::{AutoplayMode, CoverMode, config_path, load_or_create_config, save_runtime_settings};
use crate::library::load_library;
use crate::mpris::MprisService;
use crate::theme::{Theme, available_themes};

fn print_help() {
    println!(
        "koto — fast, minimal terminal music player\n\n\
         Usage:\n  \
           koto [OPTIONS] [PATH...]\n\n\
         Options:\n  \
           -t, --theme <NAME>   Theme ({themes})\n  \
           --autoplay <MODE>    Startup track (random | first | off)\n  \
           --no-cache           Skip metadata cache on startup\n  \
           --no-cover           Hide album cover art\n  \
           --no-viz             Disable spectrum visualizer\n  \
           --config             Print config file path\n  \
           -h, --help           Show help\n  \
           -V, --version        Show version\n\n\
         Config:    ~/.config/koto/config.toml\n\
         Themes:    ~/.config/koto/themes/*.toml\n\
         Playlists: ~/.config/koto/playlists/*.m3u8",
        themes = available_themes().join(" | ")
    );
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut cfg = load_or_create_config();
    let disk_visualizer = cfg.visualizer.clone();
    let disk_cover = cfg.cover_mode;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut use_cache = true;
    let mut check_decode_paths: Vec<PathBuf> = Vec::new();
    let mut cli_theme = false;
    let mut cli_visualizer = false;
    let mut cli_cover = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return Ok(());
            }
            "-V" | "--version" => {
                println!("koto {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--config" => {
                println!("{}", config_path().display());
                return Ok(());
            }
            "--no-cache" => use_cache = false,
            "--no-cover" => {
                cfg.cover_mode = CoverMode::Hidden;
                cli_cover = true;
            }
            "--no-viz" => {
                cfg.visualizer = "off".to_string();
                cli_visualizer = true;
            }
            "--autoplay" => {
                if let Some(mode_str) = args.next()
                    && let Some(mode) = AutoplayMode::parse(&mode_str)
                {
                    cfg.autoplay = mode;
                }
            }
            "-t" | "--theme" => {
                if let Some(name) = args.next() {
                    cfg.theme = Theme::by_name(&name);
                    cli_theme = true;
                }
            }
            "--check-decode" => {
                check_decode_paths.extend(args.map(PathBuf::from));
                break;
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    if !check_decode_paths.is_empty() {
        for path in check_decode_paths {
            match audio::open_decoder(&path) {
                Ok(mut dec) => {
                    use rodio::Source;
                    let ch = dec.channels();
                    let sr = dec.sample_rate();
                    let first_sample = dec.next();
                    println!(
                        "OK {}: {}ch {}Hz sample={:?}",
                        path.display(),
                        ch,
                        sr,
                        first_sample.is_some()
                    );
                }
                Err(err) => {
                    eprintln!("ERR: {err}");
                    std::process::exit(1);
                }
            }
        }
        return Ok(());
    }

    if paths.is_empty()
        && let Some(dir) = &cfg.music_dir
    {
        paths.push(dir.clone());
    }

    let library = load_library(&paths, use_cache);
    let (audio, audio_err) = match AudioEngine::new() {
        Ok(engine) => (Some(engine), None),
        Err(err) => (None, Some(err)),
    };

    let initial_theme_name = cfg.theme.name.clone();
    let mut app = App::new(library, audio, cfg, paths);
    if let Some(err) = audio_err {
        app.notify_error(err);
    } else {
        app.start_autoplay();
    }
    let start_visualizer = app.visualizer_style;
    let start_cover = app.cover_mode;

    let mut mpris = MprisService::start(&app);

    let mut terminal = ratatui::init();
    let res = run_loop(&mut terminal, &mut app, &mut mpris);
    ratatui::restore();
    drop(mpris);

    let save_theme = !cli_theme || app.theme.name != initial_theme_name;
    let mut settings = app.runtime_settings(save_theme);
    if cli_override_unchanged(cli_visualizer, &start_visualizer, &app.visualizer_style) {
        settings.visualizer = disk_visualizer.clone();
    }
    if cli_override_unchanged(cli_cover, &start_cover, &app.cover_mode) {
        settings.cover = disk_cover.label().to_ascii_lowercase();
    }
    save_runtime_settings(&config_path(), &settings);
    res
}

fn cli_override_unchanged<T: PartialEq>(flag_given: bool, start: &T, current: &T) -> bool {
    flag_given && current == start
}

fn run_loop(
    terminal: &mut ratatui::DefaultTerminal,
    app: &mut App,
    mpris: &mut MprisService,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut viz_bands = 20usize;

    while !app.should_quit {
        mpris.poll_commands(app);
        if app.tick(viz_bands) {
            terminal.draw(|frame| {
                viz_bands = ui::draw(frame, app);
            })?;
        }
        mpris.sync(app);

        let poll_ms = if app.needs_fast_tick() {
            33
        } else {
            100
        };

        if event::poll(Duration::from_millis(poll_ms))? {
            loop {
                match event::read()? {
                    Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                        app.handle_key(key);
                    }
                    Event::Resize(_, _) => {
                        app.cell_aspect = cover::resolve_cell_aspect(app.config.cover_aspect);
                        app.mark_dirty();
                    }
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? || app.should_quit {
                    break;
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::VisualizerStyle;

    #[test]
    fn flag_off_never_restores() {
        assert!(!cli_override_unchanged(
            false,
            &VisualizerStyle::Bars,
            &VisualizerStyle::Off
        ));
    }

    #[test]
    fn flag_on_and_unchanged_restores() {
        assert!(cli_override_unchanged(
            true,
            &VisualizerStyle::Off,
            &VisualizerStyle::Off
        ));
    }

    #[test]
    fn flag_on_and_changed_persists_runtime() {
        assert!(!cli_override_unchanged(
            true,
            &CoverMode::Hidden,
            &CoverMode::Mono
        ));
    }

    #[test]
    fn flag_on_and_changed_back_to_start_restores() {
        let start = VisualizerStyle::Off;
        let mut current = VisualizerStyle::Bars;
        assert!(!cli_override_unchanged(true, &start, &current));
        current = start;
        assert!(cli_override_unchanged(true, &start, &current));
    }
}
