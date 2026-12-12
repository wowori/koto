use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::ListState;

use crate::audio::{AudioEngine, SpectrumAnalyzer};
use crate::config::{Action, AutoplayMode, Config, CoverMode, RuntimeSettings};
use crate::cover::{CoverCache, resolve_cell_aspect};
use crate::library::{
    LibraryData, Playlist, Track, load_library, playlists_dir, sanitize_playlist_filename,
    save_playlist, search_tracks,
};
use crate::theme::{Theme, available_themes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainTab {
    Library,
    Queue,
    Playlists,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl RepeatMode {
    pub fn next(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "all" | "playlist" => Self::All,
            "one" | "track" => Self::One,
            _ => Self::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::All => "Playlist",
            Self::One => "One",
        }
    }

    pub fn config_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::All => "playlist",
            Self::One => "one",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VisualizerStyle {
    Bars,
    Mirror,
    Off,
}

impl VisualizerStyle {
    pub fn next(self) -> Self {
        match self {
            Self::Bars => Self::Mirror,
            Self::Mirror => Self::Off,
            Self::Off => Self::Bars,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "wave" | "mirror" => Self::Mirror,
            "off" | "none" => Self::Off,
            _ => Self::Bars,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Bars => "Bars",
            Self::Mirror => "Wave",
            Self::Off => "Off",
        }
    }

    pub fn config_str(self) -> &'static str {
        match self {
            Self::Bars => "bars",
            Self::Mirror => "wave",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistFocus {
    List,
    Tracks,
}

#[derive(Clone, Debug)]
pub enum Modal {
    Help,
    AddToPlaylist {
        track_id: usize,
        selected: usize,
    },
    InputPrompt {
        purpose: PromptPurpose,
        buffer: String,
    },
    ConfirmDeleteTrack {
        track_id: usize,
    },
}

#[derive(Clone, Debug)]
pub enum PromptPurpose {
    NewPlaylist { initial_track_id: Option<usize> },
    SaveQueueAsPlaylist,
}

struct Toast {
    message: String,
    is_error: bool,
    expires_at: Instant,
}

pub struct App {
    pub config: Config,
    pub theme: Theme,
    pub scan_paths: Vec<PathBuf>,

    pub tracks: Vec<Track>,
    pub playlists: Vec<Playlist>,
    pub root_label: String,

    pub active_tab: MainTab,
    pub playlist_focus: PlaylistFocus,

    pub library_state: ListState,
    pub queue_state: ListState,
    pub playlist_list_state: ListState,
    pub playlist_tracks_state: ListState,

    pub search_active: bool,
    pub search_query: String,
    pub filtered_indices: Vec<usize>,
    pub search_state: ListState,

    pub current_track: Option<usize>,
    pub up_next: VecDeque<usize>,
    pub context_tracks: Vec<usize>,
    pub context_pos: usize,
    pub play_order: Vec<usize>,
    pub play_order_pos: usize,
    pub history: Vec<usize>,

    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub visualizer_style: VisualizerStyle,
    pub cover_mode: CoverMode,
    /// Terminal cell width/height ratio; keeps cover art square on any font.
    pub cell_aspect: f32,

    pub modal: Option<Modal>,
    toast: Option<Toast>,
    pub should_quit: bool,

    pub cover_cache: CoverCache,
    pub spectrum: SpectrumAnalyzer,
    pub bars: Vec<f32>,

    dirty: bool,
    last_drawn_sec: u64,
    rng_state: u64,
    audio: Option<AudioEngine>,

    scan_rx: Option<std::sync::mpsc::Receiver<LibraryData>>,
    search_deadline: Option<Instant>,
}

impl App {
    pub fn new(
        library: LibraryData,
        mut audio: Option<AudioEngine>,
        config: Config,
        scan_paths: Vec<PathBuf>,
    ) -> Self {
        let filtered_indices: Vec<usize> = (0..library.tracks.len()).collect();
        let mut library_state = ListState::default();
        if !library.tracks.is_empty() {
            library_state.select(Some(0));
        }

        let mut playlist_list_state = ListState::default();
        if !library.playlists.is_empty() {
            playlist_list_state.select(Some(0));
        }

        let mut playlist_tracks_state = ListState::default();
        if library
            .playlists
            .first()
            .is_some_and(|p| !p.track_ids.is_empty())
        {
            playlist_tracks_state.select(Some(0));
        }

        if let Some(engine) = &mut audio {
            engine.set_volume(config.volume as f32 / 100.0);
        }

        let raw_seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15)
            ^ (std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let seed = mix64(raw_seed) | 1;

        let shuffle = config.shuffle;
        let repeat = RepeatMode::parse(&config.repeat);
        let visualizer_style = VisualizerStyle::parse(&config.visualizer);
        let cover_mode = config.cover_mode;
        let cell_aspect = resolve_cell_aspect(config.cover_aspect);
        let theme = config.theme.clone();

        Self {
            config,
            theme,
            scan_paths,
            tracks: library.tracks,
            playlists: library.playlists,
            root_label: library.root_label,
            active_tab: MainTab::Library,
            playlist_focus: PlaylistFocus::List,
            library_state,
            queue_state: ListState::default(),
            playlist_list_state,
            playlist_tracks_state,
            search_active: false,
            search_query: String::new(),
            filtered_indices,
            search_state: ListState::default(),
            current_track: None,
            up_next: VecDeque::new(),
            context_tracks: Vec::new(),
            context_pos: 0,
            play_order: Vec::new(),
            play_order_pos: 0,
            history: Vec::new(),
            shuffle,
            repeat,
            visualizer_style,
            cover_mode,
            cell_aspect,
            modal: None,
            toast: None,
            should_quit: false,
            cover_cache: CoverCache::default(),
            spectrum: SpectrumAnalyzer::new(32),
            bars: vec![0.0; 32],
            dirty: true,
            last_drawn_sec: u64::MAX,
            rng_state: seed,
            audio,
            scan_rx: None,
            search_deadline: None,
        }
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn is_scanning(&self) -> bool {
        self.scan_rx.is_some()
    }

    pub fn start_autoplay(&mut self) {
        if self.tracks.is_empty() || self.current_track.is_some() {
            return;
        }
        let start_pos = match self.config.autoplay {
            AutoplayMode::Random => self.next_rand() % self.tracks.len(),
            AutoplayMode::First => 0,
            AutoplayMode::Off => return,
        };
        let track_id = self.tracks[start_pos].id;
        let ctx: Vec<usize> = (0..self.tracks.len()).collect();
        self.library_state.select(Some(start_pos));
        self.play_with_context(track_id, ctx, start_pos);
    }

    pub fn runtime_settings(&self, include_theme: bool) -> RuntimeSettings {
        RuntimeSettings {
            volume: self.volume_percent(),
            shuffle: self.shuffle,
            repeat: self.repeat.config_str().to_string(),
            visualizer: self.visualizer_style.config_str().to_string(),
            cover: self.cover_mode.label().to_ascii_lowercase(),
            theme: include_theme.then(|| self.theme.name.clone()),
        }
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast {
            message: msg.into(),
            is_error: false,
            expires_at: Instant::now() + Duration::from_secs(3),
        });
        self.dirty = true;
    }

    pub fn notify_error(&mut self, msg: impl Into<String>) {
        self.toast = Some(Toast {
            message: msg.into(),
            is_error: true,
            expires_at: Instant::now() + Duration::from_secs(4),
        });
        self.dirty = true;
    }

    pub fn active_toast(&self) -> Option<(&str, bool)> {
        self.toast
            .as_ref()
            .filter(|t| Instant::now() < t.expires_at)
            .map(|t| (t.message.as_str(), t.is_error))
    }

    pub fn current_track_ref(&self) -> Option<&Track> {
        self.current_track.and_then(|id| self.tracks.get(id))
    }

    pub fn is_playing(&self) -> bool {
        self.audio.as_ref().is_some_and(AudioEngine::is_playing)
    }

    pub fn is_paused(&self) -> bool {
        self.current_track.is_some() && self.audio.as_ref().is_some_and(AudioEngine::is_paused)
    }

    pub fn position(&self) -> Duration {
        self.audio
            .as_ref()
            .map(AudioEngine::position)
            .unwrap_or_default()
    }

    pub fn duration(&self) -> Option<Duration> {
        self.audio
            .as_ref()
            .and_then(AudioEngine::duration)
            .or_else(|| self.current_track_ref().and_then(|t| t.duration))
    }

    pub fn volume_percent(&self) -> u16 {
        let vol = self
            .audio
            .as_ref()
            .map(AudioEngine::volume)
            .unwrap_or(self.config.volume as f32 / 100.0);
        (vol * 100.0).round() as u16
    }

    pub fn needs_fast_tick(&self) -> bool {
        (self.is_playing() && self.visualizer_style != VisualizerStyle::Off)
            || self.bars.iter().any(|&v| v > 0.001)
            || self.search_deadline.is_some()
    }

    /// Updates playback progression and visualizer spectrum. Returns `true` if a redraw is needed.
    pub fn tick(&mut self, viz_bands: usize) -> bool {
        let mut redraw = self.dirty;
        self.dirty = false;

        if self.scan_rx.is_some() {
            let result = self
                .scan_rx
                .as_ref()
                .expect("scan receiver present")
                .try_recv();
            match result {
                Ok(data) => {
                    self.scan_rx = None;
                    self.apply_scan_result(data);
                    redraw = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.scan_rx = None;
                    self.notify_error("Library scan failed");
                    redraw = true;
                }
            }
        }

        if let Some(deadline) = self.search_deadline
            && Instant::now() >= deadline
        {
            self.flush_search();
            redraw = true;
        }

        if let Some(t) = &self.toast
            && Instant::now() >= t.expires_at
        {
            self.toast = None;
            redraw = true;
        }

        if self.current_track.is_some() && self.audio.as_ref().is_some_and(AudioEngine::is_finished)
        {
            self.advance_on_finish();
            redraw = true;
        }

        let is_playing = self.is_playing();
        let active_viz = self.visualizer_style != VisualizerStyle::Off;
        let had_bars = self.bars.iter().any(|&v| v > 0.0);

        if active_viz && (is_playing || had_bars) {
            if let Some(audio) = &self.audio {
                let ring = audio.sample_ring();
                let bands = self.spectrum.update(&ring, viz_bands.max(1), is_playing);
                self.bars.resize(bands.len(), 0.0);
                self.bars.copy_from_slice(bands);
                redraw = true;
            }
        } else if !active_viz && had_bars {
            self.bars.fill(0.0);
            redraw = true;
        }

        if is_playing {
            let sec = self.position().as_secs();
            if sec != self.last_drawn_sec {
                self.last_drawn_sec = sec;
                redraw = true;
            }
        }

        redraw
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        self.dirty = true;

        if self.modal.is_some() {
            self.handle_modal_key(key);
            return;
        }

        if self.search_active {
            self.handle_search_key(key);
            return;
        }

        // Ctrl+C always quits safely
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.should_quit = true;
            return;
        }

        if self.config.keys.matches(Action::Quit, key) {
            self.should_quit = true;
            return;
        }
        if self.config.keys.matches(Action::Help, key) {
            self.modal = Some(Modal::Help);
            return;
        }
        if self.config.keys.matches(Action::Search, key) {
            self.open_search();
            return;
        }
        if self.config.keys.matches(Action::PlayPause, key) {
            self.toggle_play_pause();
            return;
        }
        if self.config.keys.matches(Action::TabLibrary, key) {
            self.active_tab = MainTab::Library;
            return;
        }
        if self.config.keys.matches(Action::TabQueue, key) {
            self.active_tab = MainTab::Queue;
            return;
        }
        if self.config.keys.matches(Action::TabPlaylists, key) {
            self.active_tab = MainTab::Playlists;
            return;
        }
        if key.code == KeyCode::Tab {
            self.active_tab = match self.active_tab {
                MainTab::Library => MainTab::Queue,
                MainTab::Queue => MainTab::Playlists,
                MainTab::Playlists => MainTab::Library,
            };
            return;
        }
        if key.code == KeyCode::BackTab {
            self.active_tab = match self.active_tab {
                MainTab::Library => MainTab::Playlists,
                MainTab::Queue => MainTab::Library,
                MainTab::Playlists => MainTab::Queue,
            };
            return;
        }
        if self.config.keys.matches(Action::Next, key) {
            self.play_next_manual();
            return;
        }
        if self.config.keys.matches(Action::Prev, key) {
            self.play_previous();
            return;
        }
        if self.config.keys.matches(Action::SeekForward, key) {
            if let Some(audio) = &self.audio
                && let Err(e) = audio.seek_relative(self.config.seek_step)
            {
                self.notify_error(e);
            }
            return;
        }
        if self.config.keys.matches(Action::SeekBackward, key) {
            if let Some(audio) = &self.audio
                && let Err(e) = audio.seek_relative(-self.config.seek_step)
            {
                self.notify_error(e);
            }
            return;
        }
        if self.config.keys.matches(Action::VolumeUp, key) {
            let step = self.config.volume_step as f32 / 100.0;
            if let Some(audio) = &mut self.audio {
                audio.adjust_volume(step);
                self.notify(format!("Volume: {}%", self.volume_percent()));
            }
            return;
        }
        if self.config.keys.matches(Action::VolumeDown, key) {
            let step = self.config.volume_step as f32 / 100.0;
            if let Some(audio) = &mut self.audio {
                audio.adjust_volume(-step);
                self.notify(format!("Volume: {}%", self.volume_percent()));
            }
            return;
        }
        if self.config.keys.matches(Action::Shuffle, key) {
            self.set_shuffle(!self.shuffle);
            self.notify(if self.shuffle {
                "Shuffle: On"
            } else {
                "Shuffle: Off"
            });
            return;
        }
        if self.config.keys.matches(Action::Repeat, key) {
            self.set_repeat(self.repeat.next());
            self.notify(format!("Repeat: {}", self.repeat.label()));
            return;
        }
        if self.config.keys.matches(Action::Visualizer, key) {
            self.visualizer_style = self.visualizer_style.next();
            self.notify(format!("Visualizer: {}", self.visualizer_style.label()));
            return;
        }
        if self.config.keys.matches(Action::CoverMode, key) {
            self.cover_mode = self.cover_mode.next();
            self.notify(format!("Cover: {}", self.cover_mode.label()));
            return;
        }
        if self.config.keys.matches(Action::CycleTheme, key) {
            self.cycle_theme();
            return;
        }
        if self.config.keys.matches(Action::Rescan, key) {
            self.start_rescan();
            return;
        }

        match self.active_tab {
            MainTab::Library => self.handle_library_key(key),
            MainTab::Queue => self.handle_queue_key(key),
            MainTab::Playlists => self.handle_playlists_key(key),
        }
    }

    fn cycle_theme(&mut self) {
        let names = available_themes();
        if names.is_empty() {
            return;
        }
        let current_idx = names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(&self.theme.name))
            .unwrap_or(0);
        let next_name = &names[(current_idx + 1) % names.len()];
        self.theme = Theme::by_name(next_name);
        self.notify(format!("Theme: {}", self.theme.name));
    }

    fn start_rescan(&mut self) {
        if self.scan_rx.is_some() {
            self.notify("Rescan already running");
            return;
        }

        let paths = self.scan_paths.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("koto-scan".into())
            .spawn(move || {
                let data = load_library(&paths, true);
                let _ = tx.send(data);
            });

        match spawned {
            Ok(_) => {
                self.scan_rx = Some(rx);
                self.notify("Scanning library…");
                self.dirty = true;
            }
            Err(e) => self.notify_error(format!("Failed to start scan: {e}")),
        }
    }

    fn apply_scan_result(&mut self, data: LibraryData) {
        let LibraryData {
            tracks,
            playlists,
            root_label,
        } = data;

        let new_path_to_id: HashMap<PathBuf, usize> =
            tracks.iter().map(|t| (t.path.clone(), t.id)).collect();

        let old_current_path = self
            .current_track
            .and_then(|id| self.tracks.get(id))
            .map(|t| t.path.clone());
        let old_up_next: Vec<PathBuf> = self
            .up_next
            .iter()
            .filter_map(|&id| self.tracks.get(id))
            .map(|t| t.path.clone())
            .collect();
        let old_history: Vec<PathBuf> = self
            .history
            .iter()
            .filter_map(|&id| self.tracks.get(id))
            .map(|t| t.path.clone())
            .collect();
        let old_context_paths: Vec<Option<PathBuf>> = self
            .context_tracks
            .iter()
            .map(|&id| self.tracks.get(id).map(|t| t.path.clone()))
            .collect();

        self.tracks = tracks;
        self.playlists = playlists;
        self.root_label = root_label;

        let new_current = old_current_path
            .as_ref()
            .and_then(|p| new_path_to_id.get(p).copied());
        let mut playback_stopped = false;
        match (&old_current_path, new_current) {
            (Some(_), Some(id)) => {
                self.current_track = Some(id);
                if let Some(path) = self.tracks.get(id).map(|t| t.path.clone()) {
                    self.cover_cache.set_track(id, &path);
                }
            }
            (Some(_), None) => {
                self.stop_playback();
                playback_stopped = true;
            }
            (None, _) => self.current_track = None,
        }

        self.up_next = old_up_next
            .iter()
            .filter_map(|p| new_path_to_id.get(p).copied())
            .collect();
        self.history = old_history
            .iter()
            .filter_map(|p| new_path_to_id.get(p).copied())
            .collect();
        if self.history.len() > 200 {
            let excess = self.history.len() - 200;
            self.history.drain(0..excess);
        }
        self.sync_queue_selection();

        // Map old context indices to new ones, dropping files that disappeared.
        let mut context_map: Vec<Option<usize>> = Vec::with_capacity(old_context_paths.len());
        let mut new_context: Vec<usize> = Vec::with_capacity(old_context_paths.len());
        for path in &old_context_paths {
            match path.as_ref().and_then(|p| new_path_to_id.get(p).copied()) {
                Some(id) => {
                    context_map.push(Some(new_context.len()));
                    new_context.push(id);
                }
                None => context_map.push(None),
            }
        }

        match new_current {
            Some(current_id) if !new_context.is_empty() => {
                if let Some(context_pos) = new_context.iter().position(|&id| id == current_id) {
                    let mut seen = vec![false; new_context.len()];
                    let mut new_order: Vec<usize> = Vec::with_capacity(self.play_order.len());
                    for &old_idx in &self.play_order {
                        let Some(Some(new_idx)) = context_map.get(old_idx) else {
                            continue;
                        };
                        if !seen[*new_idx] {
                            seen[*new_idx] = true;
                            new_order.push(*new_idx);
                        }
                    }
                    self.context_tracks = new_context;
                    self.context_pos = context_pos;
                    if new_order.len() != self.context_tracks.len() {
                        self.rebuild_play_order(context_pos);
                    } else {
                        self.play_order_pos = new_order
                            .iter()
                            .position(|&idx| self.context_tracks[idx] == current_id)
                            .unwrap_or(0);
                        self.play_order = new_order;
                    }
                } else {
                    self.reset_context_to_library(current_id);
                }
            }
            Some(current_id) => self.reset_context_to_library(current_id),
            None => {
                self.context_tracks.clear();
                self.context_pos = 0;
                self.play_order.clear();
                self.play_order_pos = 0;
            }
        }

        self.filtered_indices = search_tracks(&self.tracks, &self.search_query);
        clamp_list_selection(&mut self.library_state, self.filtered_indices.len());
        clamp_list_selection(&mut self.search_state, self.filtered_indices.len());
        clamp_list_selection(&mut self.queue_state, self.up_next.len());
        clamp_list_selection(&mut self.playlist_list_state, self.playlists.len());
        self.playlist_tracks_state.select(None);
        self.reset_playlist_track_selection();

        self.search_deadline = None;
        self.dirty = true;
        let count = self.tracks.len();
        let message = if playback_stopped {
            format!("Rescanned: {count} tracks (playback stopped)")
        } else {
            format!("Rescanned: {count} tracks")
        };
        self.notify(message);
    }

    fn reset_context_to_library(&mut self, current_id: usize) {
        self.context_tracks = (0..self.tracks.len()).collect();
        let context_pos = self
            .context_tracks
            .iter()
            .position(|&id| id == current_id)
            .unwrap_or(0);
        self.context_pos = context_pos;
        self.rebuild_play_order(context_pos);
    }

    fn handle_library_key(&mut self, key: KeyEvent) {
        let len = self.filtered_indices.len();
        if self.config.keys.matches(Action::QueueAdd, key) {
            if let Some(track_id) = self.selected_library_track() {
                self.enqueue_back(track_id);
            }
            return;
        }
        if self.config.keys.matches(Action::QueueNext, key) {
            if let Some(track_id) = self.selected_library_track() {
                self.enqueue_next(track_id);
            }
            return;
        }
        if self.config.keys.matches(Action::AddToPlaylist, key) {
            if let Some(track_id) = self.selected_library_track() {
                self.open_add_to_playlist_modal(track_id);
            }
            return;
        }
        if self.config.keys.matches(Action::DeleteTrack, key) {
            if let Some(track_id) = self.selected_library_track() {
                self.request_delete_track(track_id);
            }
            return;
        }

        match key.code {
            KeyCode::Down | KeyCode::Char('j') => move_list_selection(&mut self.library_state, len, 1),
            KeyCode::Up | KeyCode::Char('k') => move_list_selection(&mut self.library_state, len, -1),
            KeyCode::PageDown => move_list_selection(&mut self.library_state, len, 10),
            KeyCode::PageUp => move_list_selection(&mut self.library_state, len, -10),
            KeyCode::Home | KeyCode::Char('g') => {
                if len > 0 {
                    self.library_state.select(Some(0));
                }
            }
            KeyCode::End | KeyCode::Char('G') => {
                if len > 0 {
                    self.library_state.select(Some(len - 1));
                }
            }
            KeyCode::Enter => {
                if let Some(pos) = self.library_state.selected()
                    && let Some(&track_id) = self.filtered_indices.get(pos)
                {
                    let context = if self.filtered_indices.is_empty() {
                        (0..self.tracks.len()).collect()
                    } else {
                        self.filtered_indices.clone()
                    };
                    self.play_with_context(track_id, context, pos);
                }
            }
            KeyCode::Esc if !self.search_query.is_empty() => {
                self.clear_search_filter();
            }
            _ => {}
        }
    }

    fn handle_queue_key(&mut self, key: KeyEvent) {
        let len = self.up_next.len();
        if self.config.keys.matches(Action::RemoveItem, key) {
            if let Some(idx) = self.queue_state.selected()
                && let Some(removed) = self.up_next.remove(idx)
            {
                self.sync_queue_selection();
                let title = self
                    .tracks
                    .get(removed)
                    .map(|t| t.title.as_str())
                    .unwrap_or("Track");
                self.notify(format!("Removed from queue: {title}"));
            }
            return;
        }
        if self.config.keys.matches(Action::DeleteTrack, key) {
            if let Some(idx) = self.queue_state.selected()
                && let Some(&track_id) = self.up_next.get(idx)
            {
                self.request_delete_track(track_id);
            }
            return;
        }
        if self.config.keys.matches(Action::MoveDown, key) {
            if let Some(idx) = self.queue_state.selected()
                && idx + 1 < self.up_next.len()
            {
                self.up_next.swap(idx, idx + 1);
                self.queue_state.select(Some(idx + 1));
            }
            return;
        }
        if self.config.keys.matches(Action::MoveUp, key) {
            if let Some(idx) = self.queue_state.selected()
                && idx > 0
            {
                self.up_next.swap(idx, idx - 1);
                self.queue_state.select(Some(idx - 1));
            }
            return;
        }
        if self.config.keys.matches(Action::ClearQueue, key) {
            if !self.up_next.is_empty() {
                self.up_next.clear();
                self.queue_state.select(None);
                self.notify("Queue cleared");
            }
            return;
        }
        if self.config.keys.matches(Action::AddToPlaylist, key) {
            if let Some(idx) = self.queue_state.selected()
                && let Some(&track_id) = self.up_next.get(idx)
            {
                self.open_add_to_playlist_modal(track_id);
            }
            return;
        }
        if self.config.keys.matches(Action::SaveQueue, key) {
            if self.current_track.is_some() || !self.up_next.is_empty() {
                self.modal = Some(Modal::InputPrompt {
                    purpose: PromptPurpose::SaveQueueAsPlaylist,
                    buffer: String::new(),
                });
            } else {
                self.notify("Queue is empty");
            }
            return;
        }

        match key.code {
            KeyCode::Down | KeyCode::Char('j') => move_list_selection(&mut self.queue_state, len, 1),
            KeyCode::Up | KeyCode::Char('k') => move_list_selection(&mut self.queue_state, len, -1),
            KeyCode::Enter => {
                if let Some(idx) = self.queue_state.selected()
                    && let Some(track_id) = self.up_next.remove(idx)
                {
                    self.sync_queue_selection();
                    self.start_track(track_id, true);
                }
            }
            _ => {}
        }
    }

    fn handle_playlists_key(&mut self, key: KeyEvent) {
        match self.playlist_focus {
            PlaylistFocus::List => {
                let len = self.playlists.len();
                if self.config.keys.matches(Action::PlayPlaylist, key) {
                    if let Some(pl) = self.selected_playlist().cloned() {
                        if pl.track_ids.is_empty() {
                            self.notify("Playlist is empty");
                        } else {
                            let start_pos = if self.shuffle && pl.track_ids.len() > 1 {
                                self.next_rand() % pl.track_ids.len()
                            } else {
                                0
                            };
                            let first_id = pl.track_ids[start_pos];
                            self.play_with_context(first_id, pl.track_ids, start_pos);
                        }
                    }
                    return;
                }
                if self.config.keys.matches(Action::NewPlaylist, key) {
                    self.modal = Some(Modal::InputPrompt {
                        purpose: PromptPurpose::NewPlaylist {
                            initial_track_id: None,
                        },
                        buffer: String::new(),
                    });
                    return;
                }
                if self.config.keys.matches(Action::QueueAdd, key) {
                    if let Some(pl) = self.selected_playlist().cloned() {
                        let count = pl.track_ids.len();
                        for id in pl.track_ids {
                            self.up_next.push_back(id);
                        }
                        self.sync_queue_selection();
                        self.notify(format!("Queued {count} tracks"));
                    }
                    return;
                }
                if self.config.keys.matches(Action::DeletePlaylist, key) {
                    self.delete_selected_playlist();
                    return;
                }

                match key.code {
                    KeyCode::Down | KeyCode::Char('j') => {
                        move_list_selection(&mut self.playlist_list_state, len, 1);
                        self.reset_playlist_track_selection();
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        move_list_selection(&mut self.playlist_list_state, len, -1);
                        self.reset_playlist_track_selection();
                    }
                    KeyCode::Enter | KeyCode::Char('l') if self.selected_playlist().is_some() => {
                        self.playlist_focus = PlaylistFocus::Tracks;
                        self.reset_playlist_track_selection();
                    }
                    _ => {}
                }
            }
            PlaylistFocus::Tracks => {
                let track_len = self
                    .selected_playlist()
                    .map(|p| p.track_ids.len())
                    .unwrap_or(0);
                if self.config.keys.matches(Action::QueueAdd, key) {
                    if let Some(track_id) = self.selected_playlist_track() {
                        self.enqueue_back(track_id);
                    }
                    return;
                }
                if self.config.keys.matches(Action::QueueNext, key) {
                    if let Some(track_id) = self.selected_playlist_track() {
                        self.enqueue_next(track_id);
                    }
                    return;
                }
                if self.config.keys.matches(Action::AddToPlaylist, key) {
                    if let Some(track_id) = self.selected_playlist_track() {
                        self.open_add_to_playlist_modal(track_id);
                    }
                    return;
                }
                if self.config.keys.matches(Action::RemoveItem, key) {
                    self.remove_selected_track_from_playlist();
                    return;
                }
                if self.config.keys.matches(Action::DeleteTrack, key) {
                    if let Some(track_id) = self.selected_playlist_track() {
                        self.request_delete_track(track_id);
                    }
                    return;
                }

                match key.code {
                    KeyCode::Esc | KeyCode::Char('h') => {
                        self.playlist_focus = PlaylistFocus::List;
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        move_list_selection(&mut self.playlist_tracks_state, track_len, 1);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        move_list_selection(&mut self.playlist_tracks_state, track_len, -1);
                    }
                    KeyCode::Enter => {
                        if let Some(pl) = self.selected_playlist().cloned()
                            && let Some(pos) = self.playlist_tracks_state.selected()
                            && let Some(&track_id) = pl.track_ids.get(pos)
                        {
                            self.play_with_context(track_id, pl.track_ids, pos);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.search_deadline = None;
                self.search_active = false;
                self.clear_search_filter();
            }
            KeyCode::Down => {
                move_list_selection(&mut self.search_state, self.filtered_indices.len(), 1);
            }
            KeyCode::Up => {
                move_list_selection(&mut self.search_state, self.filtered_indices.len(), -1);
            }
            KeyCode::Char('j') | KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                move_list_selection(&mut self.search_state, self.filtered_indices.len(), 1);
            }
            KeyCode::Char('k') | KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                move_list_selection(&mut self.search_state, self.filtered_indices.len(), -1);
            }
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.flush_search();
                if let Some(track_id) = self.selected_search_track() {
                    self.enqueue_back(track_id);
                }
            }
            KeyCode::Char('i') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.flush_search();
                if let Some(track_id) = self.selected_search_track() {
                    self.enqueue_next(track_id);
                }
            }
            KeyCode::Enter => {
                self.flush_search();
                if let Some(track_id) = self.selected_search_track() {
                    self.search_active = false;
                    let all: Vec<usize> = (0..self.tracks.len()).collect();
                    let pos = track_id.min(all.len().saturating_sub(1));
                    self.play_with_context(track_id, all, pos);
                    if let Some(lib_pos) = self.filtered_indices.iter().position(|&id| id == track_id) {
                        self.library_state.select(Some(lib_pos));
                    }
                } else {
                    self.search_active = false;
                }
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.schedule_search();
            }
            KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                self.search_query.push(c);
                self.schedule_search();
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, key: KeyEvent) {
        let Some(modal) = self.modal.take() else {
            return;
        };

        match modal {
            Modal::Help => {
                let close = matches!(key.code, KeyCode::Esc | KeyCode::Enter)
                    || self.config.keys.matches(Action::Help, key)
                    || self.config.keys.matches(Action::Quit, key);
                if !close {
                    self.modal = Some(Modal::Help);
                }
            }
            Modal::AddToPlaylist { track_id, mut selected } => {
                let editable_indices: Vec<usize> = self
                    .playlists
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.editable)
                    .map(|(i, _)| i)
                    .collect();
                let total_options = editable_indices.len() + 1;

                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {}
                    KeyCode::Down | KeyCode::Char('j') => {
                        selected = (selected + 1) % total_options;
                        self.modal = Some(Modal::AddToPlaylist { track_id, selected });
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        selected = if selected == 0 {
                            total_options - 1
                        } else {
                            selected - 1
                        };
                        self.modal = Some(Modal::AddToPlaylist { track_id, selected });
                    }
                    KeyCode::Enter => {
                        if selected < editable_indices.len() {
                            let pl_idx = editable_indices[selected];
                            self.add_track_to_playlist(pl_idx, track_id);
                        } else {
                            self.modal = Some(Modal::InputPrompt {
                                purpose: PromptPurpose::NewPlaylist {
                                    initial_track_id: Some(track_id),
                                },
                                buffer: String::new(),
                            });
                        }
                    }
                    _ => {
                        self.modal = Some(Modal::AddToPlaylist { track_id, selected });
                    }
                }
            }
            Modal::ConfirmDeleteTrack { track_id } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {}
                KeyCode::Enter => self.delete_track_file(track_id),
                _ => {
                    self.modal = Some(Modal::ConfirmDeleteTrack { track_id });
                }
            },
            Modal::InputPrompt { purpose, mut buffer } => match key.code {
                KeyCode::Esc => {}
                KeyCode::Backspace => {
                    buffer.pop();
                    self.modal = Some(Modal::InputPrompt { purpose, buffer });
                }
                KeyCode::Enter => {
                    let name = buffer.trim().to_string();
                    if name.is_empty() {
                        self.notify_error("Name cannot be empty");
                        return;
                    }
                    match purpose {
                        PromptPurpose::NewPlaylist { initial_track_id } => {
                            let track_ids = initial_track_id.into_iter().collect();
                            self.create_playlist(name, track_ids);
                        }
                        PromptPurpose::SaveQueueAsPlaylist => {
                            let mut ids = Vec::new();
                            if let Some(curr) = self.current_track {
                                ids.push(curr);
                            }
                            ids.extend(self.up_next.iter().copied());
                            self.create_playlist(name, ids);
                        }
                    }
                }
                KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                    buffer.push(c);
                    self.modal = Some(Modal::InputPrompt { purpose, buffer });
                }
                _ => {
                    self.modal = Some(Modal::InputPrompt { purpose, buffer });
                }
            },
        }
    }

    pub fn open_search(&mut self) {
        self.search_active = true;
        self.active_tab = MainTab::Library;
        self.refresh_search();
    }

    fn schedule_search(&mut self) {
        self.search_deadline = Some(Instant::now() + Duration::from_millis(40));
        self.dirty = true;
    }

    fn flush_search(&mut self) {
        self.search_deadline = None;
        self.refresh_search();
    }

    fn refresh_search(&mut self) {
        self.filtered_indices = search_tracks(&self.tracks, &self.search_query);
        if self.filtered_indices.is_empty() {
            self.search_state.select(None);
            self.library_state.select(None);
        } else {
            self.search_state.select(Some(0));
            self.library_state.select(Some(0));
        }
    }

    fn clear_search_filter(&mut self) {
        self.search_query.clear();
        self.filtered_indices = (0..self.tracks.len()).collect();
        if self.filtered_indices.is_empty() {
            self.library_state.select(None);
        } else {
            self.library_state.select(Some(0));
        }
    }

    fn selected_library_track(&self) -> Option<usize> {
        self.library_state
            .selected()
            .and_then(|pos| self.filtered_indices.get(pos).copied())
    }

    fn selected_search_track(&self) -> Option<usize> {
        self.search_state
            .selected()
            .and_then(|pos| self.filtered_indices.get(pos).copied())
    }

    pub fn selected_playlist(&self) -> Option<&Playlist> {
        self.playlist_list_state
            .selected()
            .and_then(|idx| self.playlists.get(idx))
    }

    fn selected_playlist_track(&self) -> Option<usize> {
        let pl = self.selected_playlist()?;
        self.playlist_tracks_state
            .selected()
            .and_then(|idx| pl.track_ids.get(idx).copied())
    }

    fn reset_playlist_track_selection(&mut self) {
        let has_tracks = self
            .selected_playlist()
            .is_some_and(|p| !p.track_ids.is_empty());
        self.playlist_tracks_state
            .select(if has_tracks { Some(0) } else { None });
    }

    fn sync_queue_selection(&mut self) {
        if self.up_next.is_empty() {
            self.queue_state.select(None);
        } else {
            let sel = self
                .queue_state
                .selected()
                .unwrap_or(0)
                .min(self.up_next.len() - 1);
            self.queue_state.select(Some(sel));
        }
    }

    pub fn enqueue_back(&mut self, track_id: usize) {
        if let Some(title) = self.tracks.get(track_id).map(|t| t.title.clone()) {
            self.up_next.push_back(track_id);
            self.sync_queue_selection();
            self.notify(format!("+ Queued: {title}"));
        }
    }

    pub fn enqueue_next(&mut self, track_id: usize) {
        if let Some(title) = self.tracks.get(track_id).map(|t| t.title.clone()) {
            self.up_next.push_front(track_id);
            self.sync_queue_selection();
            self.notify(format!("⏭ Up next: {title}"));
        }
    }

    pub fn toggle_play_pause(&mut self) {
        if self.current_track.is_some() {
            if let Some(audio) = &self.audio {
                audio.toggle_pause();
            }
            self.dirty = true;
            return;
        }

        if let Some(next_id) = self.up_next.pop_front() {
            self.sync_queue_selection();
            self.start_track(next_id, false);
        } else if let Some(track_id) = self.selected_library_track() {
            let context = self.filtered_indices.clone();
            let pos = self.library_state.selected().unwrap_or(0);
            self.play_with_context(track_id, context, pos);
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn play_or_resume(&mut self) {
        if self.current_track.is_some() {
            if self.is_paused()
                && let Some(audio) = &self.audio
            {
                audio.toggle_pause();
                self.dirty = true;
            }
            return;
        }
        self.toggle_play_pause();
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn pause_playback(&mut self) {
        if self.is_playing()
            && let Some(audio) = &self.audio
        {
            audio.toggle_pause();
            self.dirty = true;
        }
    }

    pub fn set_shuffle(&mut self, enabled: bool) {
        if self.shuffle == enabled {
            return;
        }
        self.shuffle = enabled;
        self.rebuild_play_order(self.context_pos);
        self.dirty = true;
    }

    pub fn set_repeat(&mut self, mode: RepeatMode) {
        if self.repeat == mode {
            return;
        }
        self.repeat = mode;
        self.dirty = true;
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn set_volume_ratio(&mut self, ratio: f64) {
        let clamped = ratio.clamp(0.0, 1.5) as f32;
        if let Some(audio) = &mut self.audio {
            audio.set_volume(clamped);
        }
        self.config.volume = ((clamped * 100.0).round() as u16).min(150) as u8;
        self.dirty = true;
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn seek_relative_us(&mut self, offset_us: i64) {
        let current_us = self.position().as_micros() as i128;
        let target_us = (current_us + offset_us as i128).max(0) as u64;
        self.seek_to_duration(Duration::from_micros(target_us));
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn seek_absolute_us(&mut self, pos_us: i64) {
        self.seek_to_duration(Duration::from_micros(pos_us.max(0) as u64));
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn seek_to_duration(&mut self, target: Duration) {
        if self.current_track.is_none() {
            return;
        }
        if let Some(audio) = &self.audio
            && let Err(e) = audio.seek_to(target)
        {
            self.notify_error(e);
        } else {
            self.last_drawn_sec = u64::MAX;
            self.dirty = true;
        }
    }

    pub fn play_with_context(&mut self, track_id: usize, context: Vec<usize>, pos: usize) {
        self.context_tracks = context;
        self.context_pos = pos;
        self.rebuild_play_order(pos);
        self.start_track(track_id, true);
    }

    fn rebuild_play_order(&mut self, current_context_pos: usize) {
        let len = self.context_tracks.len();
        if len == 0 {
            self.play_order.clear();
            self.play_order_pos = 0;
            return;
        }
        let clamped_pos = current_context_pos.min(len - 1);
        if !self.shuffle {
            self.play_order = (0..len).collect();
            self.play_order_pos = clamped_pos;
            return;
        }

        let mut rest: Vec<usize> = (0..len).filter(|&i| i != clamped_pos).collect();
        self.shuffle_slice(&mut rest);
        self.play_order.clear();
        self.play_order.push(clamped_pos);
        self.play_order.extend(rest);
        self.play_order_pos = 0;
    }

    fn shuffle_slice(&mut self, slice: &mut [usize]) {
        for i in (1..slice.len()).rev() {
            let j = self.next_rand() % (i + 1);
            slice.swap(i, j);
        }
    }

    fn start_track(&mut self, track_id: usize, record_history: bool) {
        let Some(track) = self.tracks.get(track_id).cloned() else {
            return;
        };

        if record_history && let Some(prev) = self.current_track {
            self.history.push(prev);
            if self.history.len() > 200 {
                self.history.remove(0);
            }
        }

        self.cover_cache.set_track(track.id, &track.path);

        if let Some(audio) = &mut self.audio
            && let Err(e) = audio.play_file(&track.path, track.duration)
        {
            self.notify_error(e);
            return;
        }
        self.current_track = Some(track_id);
        self.last_drawn_sec = u64::MAX;
        self.dirty = true;
    }

    fn advance_on_finish(&mut self) {
        if self.repeat == RepeatMode::One
            && let Some(curr) = self.current_track
        {
            self.start_track(curr, false);
            return;
        }
        self.play_next_internal();
    }

    pub fn play_next_manual(&mut self) {
        self.play_next_internal();
    }

    fn play_next_internal(&mut self) {
        if let Some(queued_id) = self.up_next.pop_front() {
            self.sync_queue_selection();
            self.start_track(queued_id, true);
            return;
        }

        if self.context_tracks.is_empty() {
            if self.tracks.is_empty() {
                self.stop_playback();
                return;
            }
            self.context_tracks = (0..self.tracks.len()).collect();
            self.context_pos = 0;
            self.rebuild_play_order(0);
        } else if self.play_order.len() != self.context_tracks.len() {
            self.rebuild_play_order(self.context_pos);
        }

        let len = self.play_order.len();
        if len == 0 {
            self.stop_playback();
            return;
        }

        let next_order_pos = self.play_order_pos + 1;
        if next_order_pos < len {
            self.play_order_pos = next_order_pos;
            let ctx_idx = self.play_order[next_order_pos];
            self.context_pos = ctx_idx;
            let id = self.context_tracks[ctx_idx];
            self.start_track(id, true);
        } else if self.repeat == RepeatMode::All {
            if self.shuffle && len > 1 {
                let last_ctx = self.context_pos;
                let mut order: Vec<usize> = (0..len).collect();
                self.shuffle_slice(&mut order);
                if order[0] == last_ctx {
                    let swap_idx = 1 + (self.next_rand() % (len - 1));
                    order.swap(0, swap_idx);
                }
                self.play_order = order;
            }
            self.play_order_pos = 0;
            let ctx_idx = self.play_order[0];
            self.context_pos = ctx_idx;
            let id = self.context_tracks[ctx_idx];
            self.start_track(id, true);
        } else {
            self.stop_playback();
        }
    }

    pub fn play_previous(&mut self) {
        if let Some(prev_id) = self.history.pop() {
            if let Some(curr) = self.current_track {
                self.up_next.push_front(curr);
                self.sync_queue_selection();
            }
            self.start_track(prev_id, false);
            return;
        }

        if self.play_order_pos > 0 && !self.context_tracks.is_empty() {
            self.play_order_pos -= 1;
            let ctx_idx = self.play_order[self.play_order_pos];
            self.context_pos = ctx_idx;
            let id = self.context_tracks[ctx_idx];
            self.start_track(id, false);
            return;
        }

        if self.current_track.is_some()
            && let Some(audio) = &self.audio
        {
            let _ = audio.seek_relative(-(self.position().as_secs() as i64 + 1));
        }
    }

    pub fn stop_playback(&mut self) {
        if let Some(audio) = &mut self.audio {
            audio.stop();
        }
        self.current_track = None;
        self.cover_cache.clear();
        self.dirty = true;
    }

    fn open_add_to_playlist_modal(&mut self, track_id: usize) {
        self.modal = Some(Modal::AddToPlaylist {
            track_id,
            selected: 0,
        });
    }

    fn create_playlist(&mut self, name: String, track_ids: Vec<usize>) {
        let slug = sanitize_playlist_filename(&name);
        let dir = playlists_dir();
        let mut path = dir.join(format!("{slug}.m3u8"));
        let mut counter = 2usize;
        while path.exists() {
            path = dir.join(format!("{slug}_{counter}.m3u8"));
            counter += 1;
        }

        let playlist = Playlist {
            name: name.clone(),
            file_path: path,
            track_ids,
            editable: true,
        };

        if let Err(e) = save_playlist(&playlist, &self.tracks) {
            self.notify_error(e);
            return;
        }

        self.playlists.push(playlist);
        let new_idx = self.playlists.len() - 1;
        self.playlist_list_state.select(Some(new_idx));
        self.reset_playlist_track_selection();
        self.notify(format!("Playlist \"{name}\" created"));
    }

    fn add_track_to_playlist(&mut self, pl_idx: usize, track_id: usize) {
        let Some(pl) = self.playlists.get_mut(pl_idx) else {
            return;
        };
        if !pl.editable {
            self.notify_error("This playlist is read-only");
            return;
        }
        pl.track_ids.push(track_id);
        let pl_name = pl.name.clone();
        if let Err(e) = save_playlist(pl, &self.tracks) {
            self.notify_error(e);
            return;
        }
        let title = self
            .tracks
            .get(track_id)
            .map(|t| t.title.as_str())
            .unwrap_or("Track");
        self.notify(format!("\"{title}\" → {pl_name}"));
    }

    fn remove_selected_track_from_playlist(&mut self) {
        let Some(pl_idx) = self.playlist_list_state.selected() else {
            return;
        };
        let Some(track_pos) = self.playlist_tracks_state.selected() else {
            return;
        };
        let Some(pl) = self.playlists.get_mut(pl_idx) else {
            return;
        };
        if !pl.editable {
            self.notify_error("Cannot edit external M3U file");
            return;
        }
        if track_pos >= pl.track_ids.len() {
            return;
        }
        pl.track_ids.remove(track_pos);
        if let Err(e) = save_playlist(pl, &self.tracks) {
            self.notify_error(e);
            return;
        }
        if pl.track_ids.is_empty() {
            self.playlist_tracks_state.select(None);
        } else {
            self.playlist_tracks_state
                .select(Some(track_pos.min(pl.track_ids.len() - 1)));
        }
        self.notify("Removed from playlist");
    }

    fn request_delete_track(&mut self, track_id: usize) {
        if self.tracks.get(track_id).is_some() {
            self.modal = Some(Modal::ConfirmDeleteTrack { track_id });
        }
    }

    /// Permanently deletes the track's audio file from disk and removes every
    /// reference to it. Track ids are `tracks` indices, so all ids after the
    /// removed track shift down by one and every id space is remapped.
    fn delete_track_file(&mut self, track_id: usize) {
        let Some(track) = self.tracks.get(track_id).cloned() else {
            return;
        };
        let title = track.title.clone();
        if self.current_track == Some(track_id) {
            self.stop_playback();
        }
        match fs::remove_file(&track.path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                self.notify_error(format!("Failed to delete \"{title}\": {e}"));
                return;
            }
        }

        let remap = |id: usize| -> Option<usize> {
            if id == track_id {
                None
            } else if id > track_id {
                Some(id - 1)
            } else {
                Some(id)
            }
        };

        let lib_selected_before = self.selected_library_track();
        let search_selected_before = self.selected_search_track();
        let pl_track_selected_before = self.selected_playlist_track();
        let lib_pos_before = self.library_state.selected();
        let search_pos_before = self.search_state.selected();
        let pl_track_pos_before = self.playlist_tracks_state.selected();

        self.tracks.remove(track_id);
        // `id` must stay equal to the Vec index; load_library assigns it that way.
        for track in &mut self.tracks[track_id..] {
            track.id -= 1;
        }
        self.current_track = self.current_track.and_then(remap);
        self.up_next = self.up_next.iter().filter_map(|&id| remap(id)).collect();
        self.history = self.history.iter().filter_map(|&id| remap(id)).collect();
        self.context_tracks = self
            .context_tracks
            .iter()
            .filter_map(|&id| remap(id))
            .collect();
        self.context_pos = match self
            .current_track
            .and_then(|cur| self.context_tracks.iter().position(|&id| id == cur))
        {
            Some(pos) => pos,
            None => self
                .context_pos
                .min(self.context_tracks.len().saturating_sub(1)),
        };
        self.rebuild_play_order(self.context_pos);

        self.filtered_indices = self
            .filtered_indices
            .iter()
            .filter_map(|&id| remap(id))
            .collect();
        self.library_state.select(selection_after_removal(
            lib_pos_before,
            lib_selected_before.and_then(remap),
            &self.filtered_indices,
        ));
        self.search_state.select(selection_after_removal(
            search_pos_before,
            search_selected_before.and_then(remap),
            &self.filtered_indices,
        ));
        self.sync_queue_selection();

        for pl in &mut self.playlists {
            pl.track_ids = pl.track_ids.iter().filter_map(|&id| remap(id)).collect();
        }
        let mut save_error: Option<String> = None;
        for idx in 0..self.playlists.len() {
            if self.playlists[idx].editable
                && let Err(e) = save_playlist(&self.playlists[idx], &self.tracks)
            {
                save_error = Some(e);
                break;
            }
        }
        let pl_ids: Vec<usize> = self
            .selected_playlist()
            .map(|p| p.track_ids.clone())
            .unwrap_or_default();
        self.playlist_tracks_state.select(selection_after_removal(
            pl_track_pos_before,
            pl_track_selected_before.and_then(remap),
            &pl_ids,
        ));

        if let Some(cur) = self.current_track
            && let Some(path) = self.tracks.get(cur).map(|t| t.path.clone())
        {
            self.cover_cache.set_track(cur, &path);
        }

        match save_error {
            Some(e) => {
                self.notify_error(format!("Deleted \"{title}\" (playlist save failed: {e})"))
            }
            None => self.notify(format!("Deleted: {title}")),
        }
    }

    fn delete_selected_playlist(&mut self) {
        let Some(pl_idx) = self.playlist_list_state.selected() else {
            return;
        };
        let Some(pl) = self.playlists.get(pl_idx) else {
            return;
        };
        if !pl.editable {
            self.notify_error("Cannot delete external playlist");
            return;
        }
        let path = pl.file_path.clone();
        let name = pl.name.clone();
        if path.exists()
            && let Err(e) = fs::remove_file(&path)
        {
            self.notify_error(format!("Failed to delete file: {e}"));
            return;
        }
        self.playlists.remove(pl_idx);
        if self.playlists.is_empty() {
            self.playlist_list_state.select(None);
        } else {
            self.playlist_list_state
                .select(Some(pl_idx.min(self.playlists.len() - 1)));
        }
        self.reset_playlist_track_selection();
        self.notify(format!("Playlist \"{name}\" deleted"));
    }

    fn next_rand(&mut self) -> usize {
        self.rng_state ^= self.rng_state << 13;
        self.rng_state ^= self.rng_state >> 7;
        self.rng_state ^= self.rng_state << 17;
        self.rng_state as usize
    }
}

fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Selection for a list after one track was removed: keep pointing at the
/// same (remapped) track, or clamp the old position onto its neighbour.
fn selection_after_removal(
    old_pos: Option<usize>,
    selected_id_after: Option<usize>,
    list: &[usize],
) -> Option<usize> {
    if list.is_empty() {
        return None;
    }
    selected_id_after
        .and_then(|id| list.iter().position(|&x| x == id))
        .or_else(|| old_pos.map(|p| p.min(list.len() - 1)))
}

fn clamp_list_selection(state: &mut ListState, len: usize) {
    if len == 0 {
        state.select(None);
    } else if let Some(selected) = state.selected() {
        state.select(Some(selected.min(len - 1)));
    }
}

fn move_list_selection(state: &mut ListState, len: usize, delta: isize) {
    if len == 0 {
        state.select(None);
        return;
    }
    let current = state.selected().unwrap_or(0) as isize;
    let max_idx = (len - 1) as isize;
    let next = (current + delta).clamp(0, max_idx) as usize;
    state.select(Some(next));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::path::PathBuf;

    fn make_track(id: usize, file_idx: usize) -> Track {
        Track {
            id,
            path: PathBuf::from(format!("/tmp/track_{file_idx}.mp3")),
            title: format!("Song {file_idx}"),
            artist: format!("Artist {file_idx}"),
            album: "Album".into(),
            track_number: Some(file_idx as u32 + 1),
            duration: Some(Duration::from_secs(120)),
            search_haystack: format!("song {file_idx} artist {file_idx} album"),
            title_lower: format!("song {file_idx}"),
        }
    }

    fn make_library(tracks: Vec<Track>, root_label: &str) -> LibraryData {
        LibraryData {
            tracks,
            playlists: Vec::new(),
            root_label: root_label.into(),
        }
    }

    fn make_app(count: usize) -> App {
        let tracks = (0..count).map(|i| make_track(i, i)).collect();

        App::new(
            LibraryData {
                tracks,
                playlists: Vec::new(),
                root_label: "/tmp".into(),
            },
            None,
            Config::default(),
            Vec::new(),
        )
    }

    #[test]
    fn queue_prioritizes_up_next_before_context() {
        let mut app = make_app(5);
        app.play_with_context(0, vec![0, 1, 2, 3, 4], 0);
        assert_eq!(app.current_track, Some(0));

        app.enqueue_back(4);
        app.enqueue_next(3);

        app.play_next_manual();
        assert_eq!(app.current_track, Some(3));

        app.play_next_manual();
        assert_eq!(app.current_track, Some(4));

        app.play_next_manual();
        assert_eq!(app.current_track, Some(1));
    }

    #[test]
    fn search_and_enter_plays_track_immediately() {
        let mut app = make_app(4);
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        assert!(app.search_active);

        app.handle_key(KeyEvent::from(KeyCode::Char('2')));
        assert_eq!(app.filtered_indices, vec![0, 1, 2, 3]);
        assert!(app.search_deadline.is_some());

        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(!app.search_active);
        assert_eq!(app.current_track, Some(2));
    }

    #[test]
    fn shuffle_plays_each_track_once_and_repeat_modes_work() {
        let mut app = make_app(5);
        app.shuffle = true;
        app.repeat = RepeatMode::Off;
        app.play_with_context(0, vec![0, 1, 2, 3, 4], 0);

        let mut seen = HashSet::new();
        seen.insert(app.current_track.unwrap());
        for _ in 0..4 {
            app.advance_on_finish();
            seen.insert(app.current_track.unwrap());
        }
        assert_eq!(seen.len(), 5);

        app.advance_on_finish();
        assert_eq!(app.current_track, None);

        app.repeat = RepeatMode::One;
        app.play_with_context(2, vec![0, 1, 2, 3, 4], 2);
        app.advance_on_finish();
        assert_eq!(app.current_track, Some(2));

        app.shuffle = false;
        app.repeat = RepeatMode::All;
        app.play_with_context(4, vec![0, 1, 2, 3, 4], 4);
        app.advance_on_finish();
        assert_eq!(app.current_track, Some(0));
    }

    #[test]
    fn skip_next_and_previous_navigate_history_cleanly() {
        let mut app = make_app(4);
        app.play_with_context(0, vec![0, 1, 2, 3], 0);
        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        assert_eq!(app.current_track, Some(1));

        app.handle_key(KeyEvent::from(KeyCode::Char(']')));
        assert_eq!(app.current_track, Some(2));

        app.handle_key(KeyEvent::from(KeyCode::Char('b')));
        assert_eq!(app.current_track, Some(1));

        app.handle_key(KeyEvent::from(KeyCode::Char('[')));
        assert_eq!(app.current_track, Some(0));

        app.handle_key(KeyEvent::from(KeyCode::Char('n')));
        assert_eq!(app.current_track, Some(1));
    }

    #[test]
    fn autoplay_starts_random_or_first_or_off() {
        let mut off_app = make_app(5);
        off_app.config.autoplay = AutoplayMode::Off;
        off_app.start_autoplay();
        assert_eq!(off_app.current_track, None);

        let mut first_app = make_app(5);
        first_app.config.autoplay = AutoplayMode::First;
        first_app.start_autoplay();
        assert_eq!(first_app.current_track, Some(0));

        let mut rand_app = make_app(5);
        rand_app.config.autoplay = AutoplayMode::Random;
        rand_app.start_autoplay();
        assert!(rand_app.current_track.is_some());
    }
    #[test]
    fn search_debounce_flushes_before_enter_and_queue() {
        let mut app = make_app(4);
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        app.handle_key(KeyEvent::from(KeyCode::Char('2')));
        assert_eq!(app.filtered_indices, vec![0, 1, 2, 3]);
        assert!(app.search_deadline.is_some());

        app.flush_search();
        assert!(app.search_deadline.is_none());
        assert_eq!(app.filtered_indices, vec![2]);

        app.handle_key(KeyEvent::from(KeyCode::Enter));
        assert_eq!(app.current_track, Some(2));

        let mut app = make_app(4);
        app.handle_key(KeyEvent::from(KeyCode::Char('/')));
        app.handle_key(KeyEvent::from(KeyCode::Char('3')));
        assert!(app.search_deadline.is_some());
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert_eq!(app.up_next.back(), Some(&3));
    }

    #[test]
    fn rescan_preserves_current_track_by_path_after_renumbering() {
        let mut app = make_app(4);
        app.play_with_context(1, vec![0, 1, 2, 3], 1);
        assert_eq!(app.current_track, Some(1));

        let tracks = vec![
            make_track(0, 3),
            make_track(1, 1),
            make_track(2, 0),
            make_track(3, 2),
        ];
        app.apply_scan_result(make_library(tracks, "/new-root"));

        assert_eq!(app.current_track, Some(1));
        assert_eq!(
            app.current_track_ref().map(|t| t.path.clone()),
            Some(PathBuf::from("/tmp/track_1.mp3"))
        );
        assert_eq!(app.root_label, "/new-root");
        assert_eq!(app.context_tracks, vec![2, 1, 3, 0]);
        assert_eq!(app.context_pos, 1);
        assert_eq!(app.play_order, vec![0, 1, 2, 3]);
        assert_eq!(app.play_order_pos, 1);
    }

    #[test]
    fn rescan_remaps_queue_history_context_and_play_order() {
        let mut app = make_app(5);
        app.current_track = Some(1);
        app.context_tracks = vec![0, 1, 2, 3, 4];
        app.context_pos = 1;
        app.play_order = vec![3, 1, 4, 0, 2];
        app.play_order_pos = 1;
        app.history = vec![4, 0];
        app.up_next = std::collections::VecDeque::from(vec![3, 2]);
        app.queue_state.select(Some(1));

        let tracks = vec![
            make_track(0, 4),
            make_track(1, 1),
            make_track(2, 3),
            make_track(3, 2),
        ];
        app.apply_scan_result(make_library(tracks, "/tmp"));

        assert_eq!(app.current_track, Some(1));
        assert_eq!(app.up_next, std::collections::VecDeque::from(vec![2, 3]));
        assert_eq!(app.history, vec![0]);
        assert_eq!(app.context_tracks, vec![1, 3, 2, 0]);
        assert_eq!(app.context_pos, 0);
        assert_eq!(app.play_order, vec![2, 0, 3, 1]);
        assert_eq!(app.play_order_pos, 1);
        assert_eq!(app.context_tracks[app.play_order[app.play_order_pos]], 1);

        assert!(app.up_next.iter().all(|&id| id < app.tracks.len()));
        assert!(app.history.iter().all(|&id| id < app.tracks.len()));
        assert!(app.context_tracks.iter().all(|&id| id < app.tracks.len()));
        assert!(app.play_order.iter().all(|&idx| idx < app.context_tracks.len()));
        assert_eq!(app.queue_state.selected(), Some(app.up_next.len() - 1));
    }

    #[test]
    fn rescan_stops_playback_when_current_file_disappeared() {
        let mut app = make_app(3);
        app.play_with_context(1, vec![0, 1, 2], 1);
        app.up_next.push_back(2);
        app.history.push(0);

        let tracks = vec![make_track(0, 0), make_track(1, 2)];
        app.apply_scan_result(make_library(tracks, "/tmp"));

        assert_eq!(app.current_track, None);
        assert!(app.context_tracks.is_empty());
        assert!(app.play_order.is_empty());
        assert_eq!(app.context_pos, 0);
        assert_eq!(app.play_order_pos, 0);
        assert_eq!(app.up_next, std::collections::VecDeque::from(vec![1]));
    }

    #[test]
    fn rescan_replaces_playlists_and_root_label() {
        let mut app = make_app(2);
        let tracks = vec![make_track(0, 0)];
        let library = LibraryData {
            tracks,
            playlists: vec![Playlist {
                name: "Mix".into(),
                file_path: PathBuf::from("/tmp/mix.m3u8"),
                track_ids: vec![0],
                editable: true,
            }],
            root_label: "/music".into(),
        };
        app.apply_scan_result(library);

        assert_eq!(app.root_label, "/music");
        assert_eq!(app.playlists.len(), 1);
        assert_eq!(app.playlists[0].name, "Mix");
        assert_eq!(app.filtered_indices, vec![0]);
    }

    fn make_app_with_files(label: &str, count: usize) -> (App, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "koto_delete_test_{}_{}",
            std::process::id(),
            label
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let tracks = (0..count)
            .map(|i| {
                let mut track = make_track(i, i);
                track.path = dir.join(format!("track_{i}.mp3"));
                std::fs::write(&track.path, b"x").unwrap();
                track
            })
            .collect();
        let app = App::new(
            LibraryData {
                tracks,
                playlists: Vec::new(),
                root_label: dir.display().to_string(),
            },
            None,
            Config::default(),
            Vec::new(),
        );
        (app, dir)
    }

    #[test]
    fn delete_track_asks_for_confirmation_and_cancel_keeps_file() {
        let (mut app, dir) = make_app_with_files("cancel", 3);
        app.library_state.select(Some(1));

        app.handle_key(KeyEvent::from(KeyCode::Char('D')));
        assert!(matches!(
            app.modal,
            Some(Modal::ConfirmDeleteTrack { track_id: 1 })
        ));

        app.handle_key(KeyEvent::from(KeyCode::Esc));
        assert!(app.modal.is_none());
        assert_eq!(app.tracks.len(), 3);
        assert!(dir.join("track_1.mp3").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_track_file_removes_file_and_remaps_all_state() {
        let (mut app, dir) = make_app_with_files("remap", 5);
        app.play_with_context(3, vec![0, 1, 2, 3, 4], 3);
        app.up_next = std::collections::VecDeque::from(vec![4, 2, 0]);
        app.history = vec![0, 4];
        app.playlists = vec![Playlist {
            name: "Mix".into(),
            file_path: dir.join("mix.m3u8"),
            track_ids: vec![0, 1, 4, 1],
            editable: true,
        }];
        app.playlist_list_state.select(Some(0));
        app.playlist_tracks_state.select(Some(2));
        app.library_state.select(Some(1));

        app.handle_key(KeyEvent::from(KeyCode::Char('D')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));

        assert!(!dir.join("track_1.mp3").exists());
        assert!(dir.join("track_0.mp3").exists());
        assert!(dir.join("track_2.mp3").exists());
        assert!(dir.join("track_3.mp3").exists());
        assert!(dir.join("track_4.mp3").exists());

        assert_eq!(app.tracks.len(), 4);
        for (idx, track) in app.tracks.iter().enumerate() {
            assert_eq!(track.id, idx);
        }
        assert_eq!(app.current_track, Some(2));
        assert_eq!(app.up_next, std::collections::VecDeque::from(vec![3, 1, 0]));
        assert_eq!(app.history, vec![0, 3]);
        assert_eq!(app.context_tracks, vec![0, 1, 2, 3]);
        assert_eq!(app.context_pos, 2);
        assert_eq!(
            app.context_tracks[app.play_order[app.play_order_pos]],
            app.current_track.unwrap()
        );
        assert_eq!(app.filtered_indices, vec![0, 1, 2, 3]);
        assert_eq!(app.library_state.selected(), Some(1));
        assert_eq!(app.playlists[0].track_ids, vec![0, 3]);
        assert_eq!(app.playlist_tracks_state.selected(), Some(1));

        let saved = std::fs::read_to_string(dir.join("mix.m3u8")).unwrap();
        assert!(!saved.contains("track_1.mp3"));
        assert!(saved.contains("track_4.mp3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_current_track_stops_playback() {
        let (mut app, dir) = make_app_with_files("current", 3);
        app.play_with_context(1, vec![0, 1, 2], 1);
        app.library_state.select(Some(1));

        app.handle_key(KeyEvent::from(KeyCode::Char('D')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));

        assert_eq!(app.current_track, None);
        assert_eq!(app.tracks.len(), 2);
        assert!(!dir.join("track_1.mp3").exists());
        assert_eq!(app.context_tracks, vec![0, 1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_track_failure_keeps_track_in_library() {
        let (mut app, dir) = make_app_with_files("failure", 2);
        let blocked = dir.join("blocked_dir");
        std::fs::create_dir_all(&blocked).unwrap();
        app.tracks[0].path = blocked.clone();
        app.library_state.select(Some(0));

        app.handle_key(KeyEvent::from(KeyCode::Char('D')));
        app.handle_key(KeyEvent::from(KeyCode::Enter));

        assert_eq!(app.tracks.len(), 2);
        assert!(blocked.is_dir());
        assert!(matches!(app.active_toast(), Some((_, true))));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

