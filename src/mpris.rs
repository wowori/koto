#[cfg(not(target_os = "linux"))]
use crate::app::App;

#[cfg(not(target_os = "linux"))]
pub struct MprisService;

#[cfg(not(target_os = "linux"))]
impl MprisService {
    pub fn start(_app: &App) -> Self {
        Self
    }

    pub fn poll_commands(&mut self, _app: &mut App) -> bool {
        false
    }

    pub fn sync(&mut self, _app: &App) {}
}

#[cfg(target_os = "linux")]
pub use linux::MprisService;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Instant;

    use zbus::blocking::Connection;
    use zbus::blocking::connection::Builder;
    use zbus::interface;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    use crate::app::{App, RepeatMode};
    use crate::config::app_cache_dir;

    const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
    const ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
    const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
    const NO_TRACK_PATH: &str = "/org/mpris/MediaPlayer2/TrackList/NoTrack";

    #[derive(Debug)]
    enum MprisCommand {
        Play,
        Pause,
        PlayPause,
        Stop,
        Next,
        Previous,
        SeekUs(i64),
        SetPosition { track_id: String, position_us: i64 },
        SetShuffle(bool),
        SetRepeat(RepeatMode),
        SetVolume(f64),
        Quit,
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Snapshot {
        playback_status: &'static str,
        loop_status: &'static str,
        shuffle: bool,
        volume: f64,
        track_id: Option<usize>,
        has_tracks: bool,
        title: String,
        artist: String,
        album: String,
        track_number: Option<u32>,
        duration_us: Option<i64>,
        track_uri: String,
        art_uri: Option<String>,
        pos_us: i64,
    }

    impl Snapshot {
        fn empty() -> Self {
            Self {
                playback_status: "Stopped",
                loop_status: "None",
                shuffle: false,
                volume: 0.8,
                track_id: None,
                has_tracks: false,
                title: String::new(),
                artist: String::new(),
                album: String::new(),
                track_number: None,
                duration_us: None,
                track_uri: String::new(),
                art_uri: None,
                pos_us: 0,
            }
        }
    }

    struct SharedState {
        snap: Snapshot,
        anchor_instant: Instant,
    }

    impl SharedState {
        fn current_position_us(&self) -> i64 {
            let pos = if self.snap.playback_status == "Playing" {
                self.snap.pos_us + self.anchor_instant.elapsed().as_micros() as i64
            } else {
                self.snap.pos_us
            };
            match self.snap.duration_us {
                Some(dur) if dur > 0 => pos.clamp(0, dur),
                _ => pos.max(0),
            }
        }

        fn track_object_path(&self) -> String {
            match self.snap.track_id {
                Some(id) => track_object_path(id),
                None => NO_TRACK_PATH.to_string(),
            }
        }

        fn build_metadata(&self) -> HashMap<String, OwnedValue> {
            build_metadata_map(&self.snap)
        }
    }

    enum SignalMsg {
        Sync {
            changed: Vec<ChangedProp>,
            seeked_us: Option<i64>,
        },
        Shutdown,
    }

    #[derive(Clone, Copy)]
    enum ChangedProp {
        PlaybackStatus,
        LoopStatus,
        Shuffle,
        Volume,
        Metadata,
        CanControls,
    }

    struct MprisRoot {
        cmd_tx: Sender<MprisCommand>,
    }

    #[interface(name = "org.mpris.MediaPlayer2")]
    impl MprisRoot {
        fn raise(&self) {}

        fn quit(&self) {
            let _ = self.cmd_tx.send(MprisCommand::Quit);
        }

        #[zbus(property)]
        fn can_quit(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn can_raise(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn has_track_list(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn identity(&self) -> &'static str {
            "koto"
        }

        #[zbus(property)]
        fn desktop_entry(&self) -> &'static str {
            "koto"
        }

        #[zbus(property)]
        fn supported_uri_schemes(&self) -> Vec<&'static str> {
            vec!["file"]
        }

        #[zbus(property)]
        fn supported_mime_types(&self) -> Vec<&'static str> {
            vec![
                "audio/mpeg",
                "audio/flac",
                "audio/ogg",
                "audio/mp4",
                "audio/wav",
                "audio/aac",
                "audio/x-opus+ogg",
            ]
        }
    }

    struct MprisPlayer {
        shared: Arc<Mutex<SharedState>>,
        cmd_tx: Sender<MprisCommand>,
    }

    #[interface(name = "org.mpris.MediaPlayer2.Player")]
    impl MprisPlayer {
        fn next(&self) {
            let _ = self.cmd_tx.send(MprisCommand::Next);
        }

        fn previous(&self) {
            let _ = self.cmd_tx.send(MprisCommand::Previous);
        }

        fn pause(&self) {
            let _ = self.cmd_tx.send(MprisCommand::Pause);
        }

        fn play_pause(&self) {
            let _ = self.cmd_tx.send(MprisCommand::PlayPause);
        }

        fn stop(&self) {
            let _ = self.cmd_tx.send(MprisCommand::Stop);
        }

        fn play(&self) {
            let _ = self.cmd_tx.send(MprisCommand::Play);
        }

        fn seek(&self, offset: i64) {
            let _ = self.cmd_tx.send(MprisCommand::SeekUs(offset));
        }

        fn set_position(&self, track_id: OwnedObjectPath, position: i64) {
            let _ = self.cmd_tx.send(MprisCommand::SetPosition {
                track_id: track_id.to_string(),
                position_us: position,
            });
        }

        fn open_uri(&self, _uri: String) {}

        #[zbus(property)]
        fn playback_status(&self) -> String {
            self.shared
                .lock()
                .map(|s| s.snap.playback_status.to_string())
                .unwrap_or_else(|_| "Stopped".to_string())
        }

        #[zbus(property)]
        fn loop_status(&self) -> String {
            self.shared
                .lock()
                .map(|s| s.snap.loop_status.to_string())
                .unwrap_or_else(|_| "None".to_string())
        }

        #[zbus(property)]
        fn set_loop_status(&self, value: &str) -> zbus::fdo::Result<()> {
            let mode = match value {
                "Track" => RepeatMode::One,
                "Playlist" => RepeatMode::All,
                "None" => RepeatMode::Off,
                _ => {
                    return Err(zbus::fdo::Error::InvalidArgs(format!(
                        "Invalid LoopStatus: {value}"
                    )));
                }
            };
            let _ = self.cmd_tx.send(MprisCommand::SetRepeat(mode));
            Ok(())
        }

        #[zbus(property)]
        fn rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn set_rate(&self, _rate: f64) -> zbus::fdo::Result<()> {
            Ok(())
        }

        #[zbus(property)]
        fn shuffle(&self) -> bool {
            self.shared.lock().map(|s| s.snap.shuffle).unwrap_or(false)
        }

        #[zbus(property)]
        fn set_shuffle(&self, value: bool) -> zbus::fdo::Result<()> {
            let _ = self.cmd_tx.send(MprisCommand::SetShuffle(value));
            Ok(())
        }

        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, OwnedValue> {
            self.shared
                .lock()
                .map(|s| s.build_metadata())
                .unwrap_or_default()
        }

        #[zbus(property)]
        fn volume(&self) -> f64 {
            self.shared.lock().map(|s| s.snap.volume).unwrap_or(0.8)
        }

        #[zbus(property)]
        fn set_volume(&self, value: f64) -> zbus::fdo::Result<()> {
            let _ = self.cmd_tx.send(MprisCommand::SetVolume(value));
            Ok(())
        }

        #[zbus(property)]
        fn position(&self) -> i64 {
            self.shared
                .lock()
                .map(|s| s.current_position_us())
                .unwrap_or(0)
        }

        #[zbus(property)]
        fn minimum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn maximum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn can_go_next(&self) -> bool {
            self.shared
                .lock()
                .map(|s| s.snap.has_tracks)
                .unwrap_or(false)
        }

        #[zbus(property)]
        fn can_go_previous(&self) -> bool {
            self.shared
                .lock()
                .map(|s| s.snap.has_tracks)
                .unwrap_or(false)
        }

        #[zbus(property)]
        fn can_play(&self) -> bool {
            self.shared
                .lock()
                .map(|s| s.snap.has_tracks)
                .unwrap_or(false)
        }

        #[zbus(property)]
        fn can_pause(&self) -> bool {
            self.shared
                .lock()
                .map(|s| s.snap.has_tracks)
                .unwrap_or(false)
        }

        #[zbus(property)]
        fn can_seek(&self) -> bool {
            self.shared
                .lock()
                .map(|s| s.snap.track_id.is_some())
                .unwrap_or(false)
        }

        #[zbus(property)]
        fn can_control(&self) -> bool {
            true
        }
    }

    pub struct MprisService {
        cmd_rx: Receiver<MprisCommand>,
        sig_tx: Sender<SignalMsg>,
        shared: Arc<Mutex<SharedState>>,
        last_snap: Snapshot,
        last_art_track_id: Option<usize>,
        last_art_uri: Option<String>,
        cover_file_path: PathBuf,
        active: bool,
    }

    impl MprisService {
        pub fn start(app: &App) -> Self {
            let (cmd_tx, cmd_rx) = mpsc::channel();
            let (sig_tx, sig_rx) = mpsc::channel();
            let cover_file_path = app_cache_dir().join("mpris_cover.png");

            let mut service = Self {
                cmd_rx,
                sig_tx: sig_tx.clone(),
                shared: Arc::new(Mutex::new(SharedState {
                    snap: Snapshot::empty(),
                    anchor_instant: Instant::now(),
                })),
                last_snap: Snapshot::empty(),
                last_art_track_id: None,
                last_art_uri: None,
                cover_file_path,
                active: false,
            };

            let initial = service.capture_snapshot(app);
            service.last_snap = initial.clone();
            if let Ok(mut guard) = service.shared.lock() {
                guard.snap = initial;
                guard.anchor_instant = Instant::now();
            }

            let shared_for_dbus = Arc::clone(&service.shared);
            let conn = Builder::session()
                .and_then(|b| {
                    b.serve_at(OBJECT_PATH, MprisRoot { cmd_tx: cmd_tx.clone() })
                })
                .and_then(|b| {
                    b.serve_at(
                        OBJECT_PATH,
                        MprisPlayer {
                            shared: Arc::clone(&shared_for_dbus),
                            cmd_tx,
                        },
                    )
                })
                .and_then(|b| b.build());

            if let Ok(conn) = conn {
                let primary_name = "org.mpris.MediaPlayer2.koto";
                let registered = conn.request_name(primary_name).is_ok() || {
                    let fallback = format!("org.mpris.MediaPlayer2.koto.instance{}", std::process::id());
                    conn.request_name(fallback.as_str()).is_ok()
                };

                if registered {
                    service.active = true;
                    let shared_for_worker = Arc::clone(&service.shared);
                    let _ = thread::Builder::new()
                        .name("koto-mpris".into())
                        .spawn(move || run_signal_worker(conn, shared_for_worker, sig_rx));
                }
            }

            service
        }

        pub fn poll_commands(&mut self, app: &mut App) -> bool {
            let mut handled = false;
            while let Ok(cmd) = self.cmd_rx.try_recv() {
                handled = true;
                match cmd {
                    MprisCommand::Play => app.play_or_resume(),
                    MprisCommand::Pause => app.pause_playback(),
                    MprisCommand::PlayPause => app.toggle_play_pause(),
                    MprisCommand::Stop => app.stop_playback(),
                    MprisCommand::Next => app.play_next_manual(),
                    MprisCommand::Previous => app.play_previous(),
                    MprisCommand::SeekUs(offset_us) => app.seek_relative_us(offset_us),
                    MprisCommand::SetPosition {
                        track_id,
                        position_us,
                    } => {
                        let matches_current = self
                            .shared
                            .lock()
                            .map(|s| s.track_object_path() == track_id)
                            .unwrap_or(false);
                        if matches_current {
                            app.seek_absolute_us(position_us);
                        }
                    }
                    MprisCommand::SetShuffle(enabled) => app.set_shuffle(enabled),
                    MprisCommand::SetRepeat(mode) => app.set_repeat(mode),
                    MprisCommand::SetVolume(vol) => app.set_volume_ratio(vol),
                    MprisCommand::Quit => app.should_quit = true,
                }
            }
            handled
        }

        pub fn sync(&mut self, app: &App) {
            if !self.active {
                return;
            }

            let next = self.capture_snapshot(app);
            let mut changed = Vec::new();
            let mut seeked_us = None;

            if next.playback_status != self.last_snap.playback_status {
                changed.push(ChangedProp::PlaybackStatus);
            }
            if next.loop_status != self.last_snap.loop_status {
                changed.push(ChangedProp::LoopStatus);
            }
            if next.shuffle != self.last_snap.shuffle {
                changed.push(ChangedProp::Shuffle);
            }
            if (next.volume - self.last_snap.volume).abs() > 0.005 {
                changed.push(ChangedProp::Volume);
            }
            let track_changed = next.track_id != self.last_snap.track_id
                || next.title != self.last_snap.title
                || next.art_uri != self.last_snap.art_uri;
            if track_changed {
                changed.push(ChangedProp::Metadata);
                changed.push(ChangedProp::CanControls);
                seeked_us = Some(next.pos_us);
            } else if next.has_tracks != self.last_snap.has_tracks {
                changed.push(ChangedProp::CanControls);
            }

            if seeked_us.is_none()
                && next.track_id.is_some()
                && let Ok(guard) = self.shared.lock()
            {
                let predicted = guard.current_position_us();
                if (next.pos_us - predicted).abs() > 750_000 {
                    seeked_us = Some(next.pos_us);
                }
            }

            let pos_drifted = if let Ok(mut guard) = self.shared.lock() {
                let was_playing = guard.snap.playback_status == "Playing";
                let drift = (next.pos_us - guard.current_position_us()).abs() > 400_000;
                guard.snap = next.clone();
                if track_changed
                    || drift
                    || was_playing != (next.playback_status == "Playing")
                    || seeked_us.is_some()
                {
                    guard.anchor_instant = Instant::now();
                }
                drift
            } else {
                false
            };

            if !changed.is_empty() || seeked_us.is_some() || pos_drifted {
                self.last_snap = next;
                if !changed.is_empty() || seeked_us.is_some() {
                    let _ = self.sig_tx.send(SignalMsg::Sync { changed, seeked_us });
                }
            }
        }

        fn capture_snapshot(&mut self, app: &App) -> Snapshot {
            let playback_status = if app.is_playing() {
                "Playing"
            } else if app.is_paused() {
                "Paused"
            } else {
                "Stopped"
            };

            let loop_status = match app.repeat {
                RepeatMode::Off => "None",
                RepeatMode::All => "Playlist",
                RepeatMode::One => "Track",
            };

            let art_uri = self.sync_cover_art(app);
            let pos_us = app.position().as_micros().min(i64::MAX as u128) as i64;
            let volume = app.volume_percent() as f64 / 100.0;

            if let Some(track) = app.current_track_ref() {
                let duration_us = app
                    .duration()
                    .map(|d| d.as_micros().min(i64::MAX as u128) as i64);
                Snapshot {
                    playback_status,
                    loop_status,
                    shuffle: app.shuffle,
                    volume,
                    track_id: Some(track.id),
                    has_tracks: !app.tracks.is_empty(),
                    title: track.title.clone(),
                    artist: track.display_artist().to_string(),
                    album: track.display_album().to_string(),
                    track_number: track.track_number,
                    duration_us,
                    track_uri: path_to_file_uri(&track.path),
                    art_uri,
                    pos_us,
                }
            } else {
                Snapshot {
                    playback_status,
                    loop_status,
                    shuffle: app.shuffle,
                    volume,
                    track_id: None,
                    has_tracks: !app.tracks.is_empty(),
                    title: String::new(),
                    artist: String::new(),
                    album: String::new(),
                    track_number: None,
                    duration_us: None,
                    track_uri: String::new(),
                    art_uri: None,
                    pos_us: 0,
                }
            }
        }

        fn sync_cover_art(&mut self, app: &App) -> Option<String> {
            let track_id = app.current_track;
            if track_id == self.last_art_track_id {
                return self.last_art_uri.clone();
            }
            self.last_art_track_id = track_id;

            if track_id.is_none() {
                self.last_art_uri = None;
                return None;
            }

            if let Some(img) = app.cover_cache.image() {
                if let Some(parent) = self.cover_file_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                if img.save(&self.cover_file_path).is_ok() {
                    let uri = Some(path_to_file_uri(&self.cover_file_path));
                    self.last_art_uri = uri.clone();
                    return uri;
                }
            }

            self.last_art_uri = None;
            None
        }
    }

    impl Drop for MprisService {
        fn drop(&mut self) {
            if self.active {
                let _ = self.sig_tx.send(SignalMsg::Shutdown);
                let _ = fs::remove_file(&self.cover_file_path);
            }
        }
    }

    fn run_signal_worker(
        conn: Connection,
        shared: Arc<Mutex<SharedState>>,
        sig_rx: Receiver<SignalMsg>,
    ) {
        while let Ok(msg) = sig_rx.recv() {
            match msg {
                SignalMsg::Shutdown => break,
                SignalMsg::Sync { changed, seeked_us } => {
                    if !changed.is_empty()
                        && let Ok(guard) = shared.lock()
                    {
                        let mut props: HashMap<&str, Value<'_>> = HashMap::new();
                        for prop in changed {
                            match prop {
                                ChangedProp::PlaybackStatus => {
                                    props.insert(
                                        "PlaybackStatus",
                                        Value::from(guard.snap.playback_status),
                                    );
                                }
                                ChangedProp::LoopStatus => {
                                    props.insert(
                                        "LoopStatus",
                                        Value::from(guard.snap.loop_status),
                                    );
                                }
                                ChangedProp::Shuffle => {
                                    props.insert("Shuffle", Value::from(guard.snap.shuffle));
                                }
                                ChangedProp::Volume => {
                                    props.insert("Volume", Value::from(guard.snap.volume));
                                }
                                ChangedProp::Metadata => {
                                    props.insert(
                                        "Metadata",
                                        Value::from(build_metadata_value_map(&guard.snap)),
                                    );
                                }
                                ChangedProp::CanControls => {
                                    let has_tracks = guard.snap.has_tracks;
                                    let can_seek = guard.snap.track_id.is_some();
                                    props.insert("CanGoNext", Value::from(has_tracks));
                                    props.insert("CanGoPrevious", Value::from(has_tracks));
                                    props.insert("CanPlay", Value::from(has_tracks));
                                    props.insert("CanPause", Value::from(has_tracks));
                                    props.insert("CanSeek", Value::from(can_seek));
                                }
                            }
                        }

                        let invalidated: Vec<&str> = Vec::new();
                        let _ = conn.emit_signal(
                            None::<&str>,
                            OBJECT_PATH,
                            "org.freedesktop.DBus.Properties",
                            "PropertiesChanged",
                            &(PLAYER_IFACE, props, invalidated),
                        );
                    }

                    if let Some(pos_us) = seeked_us {
                        let _ = conn.emit_signal(
                            None::<&str>,
                            OBJECT_PATH,
                            PLAYER_IFACE,
                            "Seeked",
                            &(pos_us,),
                        );
                    }
                }
            }
        }
        let _ = ROOT_IFACE;
    }

    fn track_object_path(track_id: usize) -> String {
        format!("/org/koto/track/{track_id}")
    }

    fn build_metadata_value_map(snap: &Snapshot) -> HashMap<&'static str, Value<'static>> {
        let mut map: HashMap<&'static str, Value<'static>> = HashMap::new();
        let Some(track_id) = snap.track_id else {
            if let Ok(path) = ObjectPath::try_from(NO_TRACK_PATH.to_string()) {
                map.insert("mpris:trackid", Value::from(path));
            }
            return map;
        };

        if let Ok(path) = ObjectPath::try_from(track_object_path(track_id)) {
            map.insert("mpris:trackid", Value::from(path));
        }
        if let Some(len_us) = snap.duration_us {
            map.insert("mpris:length", Value::from(len_us));
        }
        if !snap.title.is_empty() {
            map.insert("xesam:title", Value::from(snap.title.clone()));
        }
        if !snap.artist.is_empty() {
            map.insert("xesam:artist", Value::from(vec![snap.artist.clone()]));
        }
        if !snap.album.is_empty() {
            map.insert("xesam:album", Value::from(snap.album.clone()));
        }
        if let Some(num) = snap.track_number
            && let Ok(n) = i32::try_from(num)
        {
            map.insert("xesam:trackNumber", Value::from(n));
        }
        if !snap.track_uri.is_empty() {
            map.insert("xesam:url", Value::from(snap.track_uri.clone()));
        }
        if let Some(art) = &snap.art_uri {
            map.insert("mpris:artUrl", Value::from(art.clone()));
        }
        map
    }

    fn build_metadata_map(snap: &Snapshot) -> HashMap<String, OwnedValue> {
        build_metadata_value_map(snap)
            .into_iter()
            .filter_map(|(k, v)| OwnedValue::try_from(v).ok().map(|ov| (k.to_string(), ov)))
            .collect()
    }

    pub fn path_to_file_uri(path: &Path) -> String {
        let raw = path.to_string_lossy();
        let mut out = String::with_capacity(raw.len() + 16);
        out.push_str("file://");
        for byte in raw.as_bytes() {
            let b = *byte;
            let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
            if unreserved {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn path_to_file_uri_encodes_spaces_and_symbols() {
            let uri = path_to_file_uri(Path::new("/home/wowo/Aphex Twin - Xtal #1?.mp3"));
            assert_eq!(
                uri,
                "file:///home/wowo/Aphex%20Twin%20-%20Xtal%20%231%3F.mp3"
            );
        }

        #[test]
        fn metadata_contains_required_mpris_fields() {
            let snap = Snapshot {
                playback_status: "Playing",
                loop_status: "None",
                shuffle: true,
                volume: 0.8,
                track_id: Some(7),
                has_tracks: true,
                title: "Xtal".into(),
                artist: "Aphex Twin".into(),
                album: "Selected Ambient Works 85-92".into(),
                track_number: Some(1),
                duration_us: Some(294_000_000),
                track_uri: "file:///music/xtal.mp3".into(),
                art_uri: Some("file:///cache/cover.png".into()),
                pos_us: 10_000_000,
            };

            let map = build_metadata_map(&snap);
            assert!(map.contains_key("mpris:trackid"));
            assert!(map.contains_key("mpris:length"));
            assert!(map.contains_key("xesam:title"));
            assert!(map.contains_key("xesam:artist"));
            assert!(map.contains_key("xesam:album"));
            assert!(map.contains_key("mpris:artUrl"));
        }
    }
}
