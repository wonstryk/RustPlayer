//! The user interface, and the glue between UI, audio, video and downloads.
//!
//! UI code never mutates the library directly. Widgets push `Action`s into a
//! list, and the list is applied once the panels have been drawn. This keeps
//! borrowing simple and the state changes easy to follow.

use crate::audio::Engine;
use crate::downloader::{self, Event as DlEvent};
use crate::history::{self, HistoryItem, RawEntry};
use crate::library::{self, Library, Playlist, RepeatMode, Track};
use crate::export;
use crate::tools;
use crate::theme::{self, Palette, ThemeKind};
use egui::{
    pos2, vec2, Align, Align2, Button, Color32, ColorImage, CornerRadius, FontId, Id, Key, Label,
    Layout, Margin, Order, Rect, RichText, Sense, Shape, Stroke, TextEdit, TextureHandle,
    TextureOptions, UiBuilder, Vec2, StrokeKind, Window,
};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use chrono::Utc;

const SPEEDS: [f32; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
const ROW_H: f32 = 64.0;
const MAX_PARALLEL: usize = 2;
const RANGES: [(&str, Option<i64>); 4] = [
    ("Last 30 days", Some(30)),
    ("Last 6 months", Some(182)),
    ("Last year", Some(365)),
    ("All time", None),
];
const DANGER: Color32 = Color32::from_rgb(0xE5, 0x6B, 0x6F);

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMode {
    Recent,
    Title,
    Artist,
    MostPlayed,
    Longest,
    Rating,
}

impl SortMode {
    pub const ALL: [SortMode; 6] = [
        SortMode::Recent,
        SortMode::Title,
        SortMode::Artist,
        SortMode::MostPlayed,
        SortMode::Longest,
        SortMode::Rating,
    ];

    fn label(self) -> &'static str {
        match self {
            SortMode::Recent => "Recently added",
            SortMode::Title => "Title",
            SortMode::Artist => "Artist",
            SortMode::MostPlayed => "Most played",
            SortMode::Longest => "Longest",
            SortMode::Rating => "Top rated",
        }
    }
}

/// Which tracks the library list shows.
#[derive(Clone, PartialEq, Debug)]
pub enum View {
    All,
    Favorites,
    Recent,
    Top,
    Playlist(String),
}

impl View {
    fn label(&self) -> String {
        match self {
            View::All => "All tracks".into(),
            View::Favorites => "Favorites".into(),
            View::Recent => "Recently played".into(),
            View::Top => "Top 50 most played".into(),
            View::Playlist(name) => format!("Playlist: {name}"),
        }
    }
}

const CARD_W: f32 = 150.0;
const CARD_H: f32 = CARD_W + 60.0;

const SHORTCUTS: [(&str, &str); 16] = [
    ("Space", "Play or pause"),
    ("Left / Right", "Seek 5 seconds"),
    ("Up / Down", "Volume"),
    ("N / P", "Next or previous track"),
    ("S", "Shuffle"),
    ("R", "Repeat mode"),
    ("V", "Video on or off (current track)"),
    ("F", "Favorite (current track)"),
    ("M", "Mute"),
    ("L", "Loop: set A, set B, clear"),
    ("G", "Grid or list view"),
    ("B", "Show or hide the side panel"),
    ("T", "Total time or time left"),
    ("Ctrl+F", "Search"),
    ("H", "This list"),
    ("Esc", "Close windows"),
];

struct Download {
    job: u64,
    url: String,
    label: String,
    audio_only: bool,
    started: bool,
    percent: Option<f32>,
    status: String,
    error: Option<String>,
    done: bool,
    /// True for a playlist link that still has to be read.
    listing: bool,
    /// For a video that belongs to a playlist: (playlist name, video id).
    playlist: Option<(String, String)>,
}

struct ImportState {
    entries: Vec<RawEntry>,
    days_index: usize,
    music_only: bool,
    audio_only: bool,
}

struct ExportState {
    done: usize,
    total: usize,
    current: String,
}

struct Toast {
    text: String,
    at: Instant,
    error: bool,
}

/// Something the user asked for, applied after the UI pass.
enum Action {
    Play(String),
    TogglePlay,
    Next,
    Prev,
    SeekTo(f64),
    SeekBy(f64),
    Volume(f32),
    VolumeBy(f32),
    Speed(f32),
    ToggleVideoOf(String),
    ToggleFavorite(String),
    Remove(String),
    Shuffle(bool),
    CycleRepeat,
    Download,
    ClearFinished,
    SetTheme(ThemeKind),
    SetSort(SortMode),
    ToggleMute,
    CycleLoop,
    ToggleRemaining,
    ToggleGrid,
    ToggleSidebar,
    ToggleHelp,
    PlayNext(String),
    SetRating(String, u8),
    CreatePlaylist(String),
    AddToPlaylist(String, String),
    RemoveFromPlaylist(String, String),
    ShowInfo(String),
    OpenSource(String),
    Reveal(PathBuf),
    ExportBackup,
    UpdateYtDlp,
    RetryFailed(String),
    ExportMp3,
    OpenExportFolder,
}

pub struct App {
    lib: Library,
    engine: Engine,
    video_tex: Option<TextureHandle>,
    covers: HashMap<String, Option<TextureHandle>>,
    current: Option<String>,
    context: Vec<String>,
    shuffle_played: HashSet<String>,
    search: String,
    view: View,
    new_playlist: String,
    queue: Vec<String>,
    loop_a: Option<f64>,
    loop_b: Option<f64>,
    sleep_at: Option<Instant>,
    sleep_minutes: u32,
    info: Option<String>,
    help_open: bool,
    show_remaining: bool,
    sidebar_open: bool,
    pending_update: bool,
    list_key: u64,
    list_anim: Instant,
    track_anim: Instant,
    play_anim: Instant,
    last_anim: Instant,
    url_input: String,
    downloads: Vec<Download>,
    running: usize,
    import: Option<ImportState>,
    next_job: u64,
    dl_tx: Sender<DlEvent>,
    export_tx: Sender<export::Event>,
    export_rx: std::sync::mpsc::Receiver<export::Event>,
    export: Option<ExportState>,
    pending_export: Option<(Vec<Track>, PathBuf)>,
    last_export: Option<PathBuf>,
    dl_rx: Receiver<DlEvent>,
    toasts: Vec<Toast>,
    applied_theme: Option<ThemeKind>,
    dirty: bool,
    last_save: Instant,
    last_resume_mark: Instant,
    seek_preview: Option<f64>,
    rng: u64,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let lib = library::load();
        let theme_kind = lib.prefs.theme;
        theme::apply(&cc.egui_ctx, &theme_kind.palette());
        let (dl_tx, dl_rx) = channel();
        let (export_tx, export_rx) = channel();
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);

        let mut app = Self {
            lib,
            engine: Engine::new(),
            video_tex: None,
            covers: HashMap::new(),
            current: None,
            context: Vec::new(),
            shuffle_played: HashSet::new(),
            search: String::new(),
            view: View::All,
            new_playlist: String::new(),
            queue: Vec::new(),
            loop_a: None,
            loop_b: None,
            sleep_at: None,
            sleep_minutes: 0,
            info: None,
            help_open: false,
            show_remaining: false,
            sidebar_open: true,
            pending_update: false,
            list_key: 0,
            list_anim: Instant::now(),
            track_anim: Instant::now() - Duration::from_secs(10),
            play_anim: Instant::now() - Duration::from_secs(10),
            last_anim: Instant::now(),
            url_input: String::new(),
            downloads: Vec::new(),
            running: 0,
            import: None,
            next_job: 1,
            dl_tx,
            export_tx,
            export_rx,
            export: None,
            pending_export: None,
            last_export: None,
            dl_rx,
            toasts: Vec::new(),
            applied_theme: Some(theme_kind),
            dirty: false,
            last_save: Instant::now(),
            last_resume_mark: Instant::now(),
            seek_preview: None,
            rng: seed | 1,
        };

        if let Some(err) = app.engine.load_error().map(|e| e.to_string()) {
            app.toast(err, true);
        }
        // Reopen the track that was playing last time, paused at its position.
        if let Some(id) = app.lib.prefs.last_track.clone() {
            if app.lib.find(&id).is_some() {
                app.context = app.visible_ids();
                app.load_track(&id, false);
            }
        }
        app
    }

    fn toast(&mut self, text: String, error: bool) {
        self.kick();
        self.toasts.push(Toast {
            text,
            at: Instant::now(),
            error,
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn next_random(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    /// The volume the engine should use: silent while muted.
    fn audible(&self, volume: f32) -> f32 {
        if self.lib.prefs.muted { 0.0 } else { volume }
    }

    /// Cycles A, then B, then clear, for an A-B loop.
    fn cycle_loop(&mut self) {
        if self.current.is_none() {
            self.toast("Start a track to loop part of it".into(), false);
            return;
        }
        let pos = self.engine.position();
        match (self.loop_a, self.loop_b) {
            (None, _) => {
                self.loop_a = Some(pos);
                self.loop_b = None;
            }
            (Some(a), None) => {
                if pos > a + 0.5 {
                    self.loop_b = Some(pos);
                } else {
                    self.toast("Move past point A, then set B".into(), false);
                }
            }
            (Some(_), Some(_)) => {
                self.loop_a = None;
                self.loop_b = None;
            }
        }
    }

    fn export_backup(&mut self) {
        let path = library::data_dir().join(format!("backup-{}.json", library::now_secs()));
        let result = serde_json::to_string_pretty(&self.lib)
            .map_err(|e| e.to_string())
            .and_then(|text| std::fs::write(&path, text).map_err(|e| e.to_string()));
        match result {
            Ok(()) => self.toast(format!("Backup saved to {}", path.display()), false),
            Err(err) => self.toast(format!("Backup failed: {err}"), true),
        }
    }

    fn current_index(&self) -> Option<usize> {
        self.current.as_ref().and_then(|id| self.lib.find(id))
    }

    /// Indices of the tracks that pass the view and search, in display order.
    fn visible_indices(&self) -> Vec<usize> {
        let query = self.search.trim().to_lowercase();
        let tracks = &self.lib.tracks;
        let playlist_ids: Option<&Vec<String>> = match &self.view {
            View::Playlist(name) => self.lib.playlists.iter().find(|p| &p.name == name).map(|p| &p.ids),
            _ => None,
        };
        let mut out: Vec<usize> = (0..tracks.len())
            .filter(|&i| {
                let t = &tracks[i];
                let in_view = match &self.view {
                    View::All | View::Top => true,
                    View::Favorites => t.settings.favorite,
                    View::Recent => t.settings.last_played > 0,
                    View::Playlist(_) => playlist_ids.is_some_and(|ids| ids.contains(&t.id)),
                };
                in_view
                    && (query.is_empty()
                        || t.title.to_lowercase().contains(&query)
                        || t.artist.to_lowercase().contains(&query))
            })
            .collect();

        if let Some(ids) = playlist_ids {
            out.sort_by_key(|&i| ids.iter().position(|x| x == &tracks[i].id).unwrap_or(usize::MAX));
            return out;
        }
        match self.view {
            View::Recent => {
                out.sort_by(|&a, &b| tracks[b].settings.last_played.cmp(&tracks[a].settings.last_played));
                out.truncate(25);
                return out;
            }
            View::Top => {
                out.sort_by(|&a, &b| tracks[b].settings.plays.cmp(&tracks[a].settings.plays));
                out.truncate(50);
                return out;
            }
            _ => {}
        }

        match self.lib.prefs.sort {
            SortMode::Recent => out.sort_by(|&a, &b| tracks[b].added_at.cmp(&tracks[a].added_at)),
            SortMode::Title => out.sort_by(|&a, &b| {
                tracks[a].title.to_lowercase().cmp(&tracks[b].title.to_lowercase())
            }),
            SortMode::Artist => out.sort_by(|&a, &b| {
                tracks[a]
                    .artist
                    .to_lowercase()
                    .cmp(&tracks[b].artist.to_lowercase())
                    .then_with(|| tracks[a].title.to_lowercase().cmp(&tracks[b].title.to_lowercase()))
            }),
            SortMode::MostPlayed => {
                out.sort_by(|&a, &b| tracks[b].settings.plays.cmp(&tracks[a].settings.plays))
            }
            SortMode::Longest => out.sort_by(|&a, &b| {
                tracks[b]
                    .duration_secs
                    .partial_cmp(&tracks[a].duration_secs)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
            SortMode::Rating => out.sort_by(|&a, &b| {
                tracks[b]
                    .settings
                    .rating
                    .cmp(&tracks[a].settings.rating)
                    .then_with(|| tracks[a].title.to_lowercase().cmp(&tracks[b].title.to_lowercase()))
            }),
        }
        out
    }

    fn visible_ids(&self) -> Vec<String> {
        self.visible_indices()
            .into_iter()
            .map(|i| self.lib.tracks[i].id.clone())
            .collect()
    }

    /// Loads a track into the engine. Returns false if it could not be opened.
    fn load_track(&mut self, id: &str, autoplay: bool) -> bool {
        self.save_resume();
        let Some(i) = self.lib.find(id) else { return false };
        let track = self.lib.tracks[i].clone();
        let want_video = track.settings.video && track.video.is_some();
        let media = media_for(&track, want_video);
        let volume = self.audible(track.settings.volume);
        let result = self.engine.load(
            &media,
            track.settings.resume_secs,
            track.settings.speed,
            volume,
            want_video,
        );
        if let Err(err) = result {
            self.toast(format!("Could not play \"{}\": {err}", track.title), true);
            return false;
        }
        self.current = Some(id.to_string());
        self.track_anim = Instant::now();
        self.kick();
        self.video_tex = None;
        self.seek_preview = None;
        self.loop_a = None;
        self.loop_b = None;
        if autoplay {
            self.engine.play();
            self.lib.tracks[i].settings.plays += 1;
            self.lib.tracks[i].settings.last_played = library::now_secs();
        }
        self.lib.prefs.last_track = Some(id.to_string());
        self.dirty = true;
        true
    }

    /// Marks that something is animating so the UI keeps redrawing smoothly.
    fn kick(&mut self) {
        self.last_anim = Instant::now();
    }

    fn toggle_play(&mut self) {
        if self.engine.is_playing() {
            self.engine.pause();
            self.save_resume();
            return;
        }
        match self.current.clone() {
            None => {
                let ids = self.visible_ids();
                if let Some(first) = ids.first().cloned() {
                    self.context = ids;
                    self.shuffle_played.clear();
                    self.load_track(&first, true);
                }
            }
            Some(id) => {
                if self.engine.is_finished() {
                    self.load_track(&id, true);
                } else {
                    self.engine.play();
                }
            }
        }
    }

    /// Moves to the next or previous track in the play context.
    /// `user` is true for the Next/Prev buttons, false for automatic advance.
    fn step(&mut self, forward: bool, user: bool) {
        if forward && !self.queue.is_empty() {
            let next = self.queue.remove(0);
            if self.lib.find(&next).is_some() {
                self.load_track(&next, true);
                return;
            }
        }
        if self.context.is_empty() {
            self.context = self.visible_ids();
        }
        let n = self.context.len();
        if n == 0 {
            return;
        }
        let cur = self
            .current
            .as_ref()
            .and_then(|c| self.context.iter().position(|x| x == c));
        let repeat = self.lib.prefs.repeat;

        let target: Option<usize> = if self.lib.prefs.shuffle {
            let pick = |this: &Self| -> Vec<usize> {
                (0..n)
                    .filter(|&i| {
                        Some(i) != cur
                            && (user
                                || repeat != RepeatMode::Off
                                || !this.shuffle_played.contains(&this.context[i]))
                    })
                    .collect()
            };
            let mut candidates = pick(self);
            if candidates.is_empty() && repeat == RepeatMode::All && !user {
                // Everything has been played once: start a new shuffle round.
                self.shuffle_played.clear();
                candidates = pick(self);
            }
            if candidates.is_empty() {
                None
            } else {
                let k = (self.next_random() as usize) % candidates.len();
                Some(candidates[k])
            }
        } else {
            match (cur, forward) {
                (Some(i), true) if i + 1 < n => Some(i + 1),
                (Some(_), true) => (user || repeat == RepeatMode::All).then_some(0),
                (Some(i), false) if i > 0 => Some(i - 1),
                (Some(_), false) => (user || repeat == RepeatMode::All).then_some(n - 1),
                (None, _) => Some(0),
            }
        };

        match target {
            Some(i) => {
                let id = self.context[i].clone();
                if self.load_track(&id, true) {
                    self.shuffle_played.insert(id);
                }
            }
            None => {
                self.engine.pause();
                self.save_resume();
            }
        }
    }

    fn on_track_end(&mut self) {
        self.engine.pause();
        if let Some(id) = self.current.clone() {
            if let Some(i) = self.lib.find(&id) {
                if self.lib.tracks[i].settings.resume_secs != 0.0 {
                    self.lib.tracks[i].settings.resume_secs = 0.0;
                    self.dirty = true;
                }
            }
            if self.lib.prefs.repeat == RepeatMode::One {
                self.load_track(&id, true);
                return;
            }
        }
        self.step(true, false);
    }

    fn seek_to(&mut self, to: f64) {
        let Some(id) = self.current.clone() else { return };
        if self.engine.is_finished() {
            self.load_track(&id, false);
        }
        if let Err(err) = self.engine.seek(to) {
            self.toast(err.to_string(), true);
        }
        self.save_resume();
    }

    /// Remembers where the current track was, so it resumes next time.
    fn save_resume(&mut self) {
        let Some(i) = self.current_index() else { return };
        let pos = self.engine.position();
        let dur = self.engine.duration();
        let value = if dur > 0.0 && pos >= dur - 1.0 { 0.0 } else { pos };
        let settings = &mut self.lib.tracks[i].settings;
        if (settings.resume_secs - value).abs() > 0.5 {
            settings.resume_secs = value;
            self.dirty = true;
        }
    }

    fn playback_tick(&mut self) {
        if let Some(at) = self.sleep_at {
            if Instant::now() >= at {
                self.sleep_at = None;
                self.sleep_minutes = 0;
                self.engine.pause();
                self.toast("Sleep timer paused playback".into(), false);
            }
        }
        if !self.engine.is_playing() {
            return;
        }
        if self.engine.is_finished() {
            self.on_track_end();
            return;
        }
        if let (Some(a), Some(b)) = (self.loop_a, self.loop_b) {
            if b > a && self.engine.position() >= b {
                let _ = self.engine.seek(a);
            }
        }
        if self.last_resume_mark.elapsed() >= Duration::from_secs(5) {
            self.last_resume_mark = Instant::now();
            self.save_resume();
        }
    }

    fn set_volume(&mut self, volume: f32) {
        let Some(i) = self.current_index() else { return };
        let volume = volume.clamp(0.0, 1.0);
        self.lib.tracks[i].settings.volume = volume;
        self.dirty = true;
        let audible = self.audible(volume);
        self.engine.set_volume(audible);
    }

    fn set_speed(&mut self, speed: f32) {
        let Some(i) = self.current_index() else { return };
        self.lib.tracks[i].settings.speed = speed;
        self.dirty = true;
        self.engine.set_speed(speed);
    }

    fn toggle_video_of(&mut self, id: &str) {
        let Some(i) = self.lib.find(id) else { return };
        if self.lib.tracks[i].video.is_none() {
            self.toast("This track has no video. Download it as a video to get one.".into(), false);
            return;
        }
        let settings = &mut self.lib.tracks[i].settings;
        settings.video = !settings.video;
        self.dirty = true;
        if self.current.as_deref() == Some(id) {
            self.reload_current();
        }
    }

    /// Reloads the current track at the playback position, using the audio or video file
    /// depending on the video setting. Keeps the play or pause state.
    fn reload_current(&mut self) {
        let Some(i) = self.current_index() else { return };
        let track = self.lib.tracks[i].clone();
        let was_playing = self.engine.is_playing();
        let pos = self.engine.position();
        let want_video = track.settings.video && track.video.is_some();
        let media = media_for(&track, want_video);
        let volume = self.audible(track.settings.volume);
        match self.engine.load(&media, pos, track.settings.speed, volume, want_video) {
            Ok(()) => {
                if was_playing {
                    self.engine.play();
                }
            }
            Err(err) => self.toast(format!("Could not switch: {err}"), true),
        }
    }

    fn remove(&mut self, id: &str) {
        if self.current.as_deref() == Some(id) {
            self.engine.unload();
            self.current = None;
            self.video_tex = None;
        }
        self.lib.remove(id);
        self.covers.remove(id);
        for p in &mut self.lib.playlists {
            p.ids.retain(|x| x != id);
        }
        self.queue.retain(|x| x != id);
        if self.info.as_deref() == Some(id) {
            self.info = None;
        }
        self.context.retain(|c| c != id);
        self.dirty = true;
        self.toast("Removed from library".into(), false);
    }

    /// Whether the current track should show its picture.
    fn video_wanted(&self) -> bool {
        self.current_index()
            .is_some_and(|i| self.lib.tracks[i].settings.video && self.lib.tracks[i].video.is_some())
    }

    /// Uploads the newest video frame from libVLC to the UI texture.
    fn pump_video(&mut self, ctx: &egui::Context) {
        if !self.video_wanted() {
            return;
        }
        let Some(frame) = self.engine.take_frame() else { return };
        let image = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        match &mut self.video_tex {
            Some(tex) => tex.set(image, TextureOptions::LINEAR),
            None => {
                self.video_tex = Some(ctx.load_texture("video-frame", image, TextureOptions::LINEAR))
            }
        }
    }

    fn start_download(&mut self, url: String) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        if !(url.contains("youtube.com/") || url.contains("youtu.be/")) {
            self.toast("That does not look like a YouTube or YouTube Music link.".into(), true);
            return;
        }
        let listing = is_playlist_url(&url);
        let job = self.next_job;
        self.next_job += 1;
        self.downloads.push(Download {
            job,
            label: if listing { "Playlist".into() } else { url.clone() },
            url,
            audio_only: self.lib.prefs.audio_only_downloads,
            started: false,
            percent: None,
            status: if listing { "Waiting to read playlist".into() } else { "Queued".into() },
            error: None,
            done: false,
            listing,
            playlist: None,
        });
        self.url_input.clear();
    }

    /// Adds many videos to the download queue, skipping any already queued.
    fn enqueue(&mut self, items: Vec<(String, String)>, audio_only: bool) {
        let mut added = 0usize;
        for (id, title) in items {
            let url = format!("https://www.youtube.com/watch?v={id}");
            if self.downloads.iter().any(|d| d.url == url && !d.done && d.error.is_none()) {
                continue;
            }
            let job = self.next_job;
            self.next_job += 1;
            self.downloads.push(Download {
                job,
                url,
                label: title,
                audio_only,
                started: false,
                percent: None,
                status: "Queued".into(),
                error: None,
                done: false,
                listing: false,
                playlist: None,
            });
            added += 1;
        }
        self.toast(format!("Queued {added} download(s)"), false);
    }

    /// Starts queued downloads, keeping at most MAX_PARALLEL running at once.
    fn pump_queue(&mut self, ctx: &egui::Context) {
        if let Some((tracks, dir)) = self.pending_export.take() {
            export::spawn(tracks, dir, self.export_tx.clone(), ctx.clone());
        }
        if std::mem::take(&mut self.pending_update) {
            downloader::spawn_update(self.dl_tx.clone(), ctx.clone());
            self.toast("Updating yt-dlp...".into(), false);
        }
        for d in self.downloads.iter_mut() {
            if d.started || d.done || d.error.is_some() {
                continue;
            }
            if d.listing {
                d.started = true;
                d.status = "Reading playlist".into();
                downloader::spawn_playlist(d.job, d.url.clone(), self.dl_tx.clone(), ctx.clone());
                continue;
            }
            if self.running >= MAX_PARALLEL {
                break;
            }
            d.started = true;
            d.status = "Starting".into();
            self.running += 1;
            downloader::spawn(d.job, d.url.clone(), d.audio_only, self.dl_tx.clone(), ctx.clone());
        }
    }

    fn drain_exports(&mut self) {
        while let Ok(event) = self.export_rx.try_recv() {
            match event {
                export::Event::Progress { done, total, current } => {
                    self.export = Some(ExportState { done, total, current });
                }
                export::Event::Finished { dir, written, failed } => {
                    self.export = None;
                    self.last_export = Some(dir.clone());
                    if failed.is_empty() {
                        self.toast(format!("Exported {written} MP3s to {}", dir.display()), false);
                    } else {
                        self.toast(
                            format!("Exported {written} MP3s, {} failed. First error: {}", failed.len(), failed[0]),
                            true,
                        );
                    }
                }
            }
        }
    }

    fn drain_downloads(&mut self) {
        while let Ok(event) = self.dl_rx.try_recv() {
            match event {
                DlEvent::Progress { job, percent, text } => {
                    if let Some(d) = self.downloads.iter_mut().find(|d| d.job == job) {
                        if percent.is_some() {
                            d.percent = percent;
                        }
                        d.status = text;
                    }
                }
                DlEvent::Finished { job, track } => {
                    self.running = self.running.saturating_sub(1);
                    let title = track.title.clone();
                    self.lib.upsert(track);
                    self.dirty = true;
                    if let Some(d) = self.downloads.iter_mut().find(|d| d.job == job) {
                        d.done = true;
                        d.percent = Some(100.0);
                        d.status = "Done".into();
                    }
                    self.toast(format!("Added \"{title}\""), false);
                }
                DlEvent::PlaylistReady { job, name, items } => {
                    let index = self.downloads.iter().position(|d| d.job == job);
                    let playlist_name = unique_playlist_name(&self.lib.playlists, &name);
                    let audio_only = self.lib.prefs.audio_only_downloads;
                    let ids: Vec<String> = items.iter().map(|(id, _)| downloader::sanitize(id)).collect();
                    let mut queued = 0usize;
                    for ((video_id, title), track_id) in items.iter().zip(ids.iter()) {
                        if self.lib.find(track_id).is_some() {
                            continue;
                        }
                        let url = format!("https://www.youtube.com/watch?v={video_id}");
                        let job = self.next_job;
                        self.next_job += 1;
                        self.downloads.push(Download {
                            job,
                            url,
                            label: title.clone(),
                            audio_only,
                            started: false,
                            percent: None,
                            status: "Queued".into(),
                            error: None,
                            done: false,
                            listing: false,
                            playlist: Some((playlist_name.clone(), track_id.clone())),
                        });
                        queued += 1;
                    }
                    let total = items.len();
                    self.lib.playlists.push(Playlist { name: playlist_name.clone(), ids });
                    self.dirty = true;
                    if let Some(i) = index {
                        let d = &mut self.downloads[i];
                        d.done = true;
                        d.percent = Some(100.0);
                        d.status = format!("{total} tracks, {queued} queued");
                    }
                    self.view = View::Playlist(playlist_name.clone());
                    self.toast(format!("Playlist \"{playlist_name}\": {total} tracks, {queued} to download"), false);
                }
                DlEvent::Notice { text, error } => self.toast(text, error),
                DlEvent::PlaylistFailed { job, message } => {
                    if let Some(d) = self.downloads.iter_mut().find(|d| d.job == job) {
                        d.error = Some(message.clone());
                    }
                    self.toast(format!("Playlist failed: {message}"), true);
                }
                DlEvent::Failed { job, message } => {
                    self.running = self.running.saturating_sub(1);
                    let mut removed_from = None;
                    if let Some(d) = self.downloads.iter_mut().find(|d| d.job == job) {
                        d.error = Some(message.clone());
                        if let Some((name, track_id)) = d.playlist.clone() {
                            removed_from = Some((name, track_id));
                        }
                    }
                    // A playlist video that failed should not stay listed in its playlist.
                    if let Some((name, track_id)) = removed_from {
                        if let Some(p) = self.lib.playlists.iter_mut().find(|p| p.name == name) {
                            p.ids.retain(|x| x != &track_id);
                        }
                        self.dirty = true;
                    }
                    self.toast(format!("Download failed: {message}"), true);
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if paths.is_empty() {
            return;
        }
        let mut added = 0usize;
        for path in paths {
            let is_json = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if is_json {
                self.open_history(&path);
                continue;
            }
            match downloader::import_local(&path) {
                Ok(track) => {
                    self.lib.upsert(track);
                    added += 1;
                }
                Err(err) => self.toast(format!("{}: {err:#}", path.display()), true),
            }
        }
        if added > 0 {
            self.dirty = true;
            self.toast(format!("Imported {added} file(s)"), false);
        }
    }

    fn open_history(&mut self, path: &std::path::Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(err) => {
                self.toast(format!("Could not read {}: {err}", path.display()), true);
                return;
            }
        };
        match history::parse(&text) {
            Ok(entries) if !entries.is_empty() => {
                self.import = Some(ImportState {
                    entries,
                    days_index: 2,
                    music_only: true,
                    audio_only: true,
                });
            }
            Ok(_) => self.toast("That history file has no entries.".into(), true),
            Err(_) => self.toast(
                "That file is not a YouTube watch history export (watch-history.json).".into(),
                true,
            ),
        }
    }

    /// The history import window: pick a range, then queue the songs.
    fn show_import(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.import.take() else { return };
        let days = RANGES[state.days_index].1;
        let items: Vec<HistoryItem> = history::select(&state.entries, days, state.music_only, Utc::now());
        let fresh: Vec<(String, String)> = items
            .iter()
            .filter(|i| self.lib.find(&i.video_id).is_none())
            .map(|i| {
                let title = if i.artist.is_empty() {
                    i.title.clone()
                } else {
                    format!("{} - {}", i.artist, i.title)
                };
                (i.video_id.clone(), title)
            })
            .collect();

        let mut keep_open = true;
        let mut queue_now = false;
        let _ = egui::Window::new("Import YouTube history")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.label(format!(
                    "Found {} videos in this range. {} are not in your library yet.",
                    items.len(),
                    fresh.len()
                ));
                ui.add_space(6.0);
                egui::ComboBox::from_id_salt("history-range")
                    .selected_text(RANGES[state.days_index].0)
                    .show_ui(ui, |ui| {
                        for (i, (name, _)) in RANGES.iter().enumerate() {
                            ui.selectable_value(&mut state.days_index, i, *name);
                        }
                    });
                ui.checkbox(&mut state.music_only, "Only YouTube Music videos");
                ui.checkbox(&mut state.audio_only, "Audio only (recommended, much smaller)");
                ui.add_space(8.0);
                ui.label(
                    RichText::new("Two downloads run at a time. Large imports can take hours.")
                        .small()
                        .weak(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let label = format!("Download {} songs", fresh.len());
                    if ui.add_enabled(!fresh.is_empty(), Button::new(label)).clicked() {
                        queue_now = true;
                    }
                    if ui.button("Close").clicked() {
                        keep_open = false;
                    }
                });
            });

        if queue_now {
            let audio_only = state.audio_only;
            self.enqueue(fresh, audio_only);
            keep_open = false;
        }
        if keep_open {
            self.import = Some(state);
        }
    }

    /// Loads cover art for visible rows, a few images per frame to stay smooth.
    fn ensure_covers(&mut self, ctx: &egui::Context, visible: &[usize]) {
        let mut budget = 6;
        for &i in visible {
            if budget == 0 {
                break;
            }
            let track = &self.lib.tracks[i];
            if self.covers.contains_key(&track.id) {
                continue;
            }
            let loaded = track
                .cover
                .as_ref()
                .and_then(|path| load_cover(ctx, &track.id, path));
            self.covers.insert(track.id.clone(), loaded);
            budget -= 1;
        }
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Play(id) => {
                self.context = self.visible_ids();
                self.shuffle_played.clear();
                self.load_track(&id, true);
            }
            Action::TogglePlay => {
                self.play_anim = Instant::now();
                self.kick();
                self.toggle_play();
            }
            Action::Next => self.step(true, true),
            Action::Prev => {
                if self.engine.position() > 3.0 {
                    self.seek_to(0.0);
                } else {
                    self.step(false, true);
                }
            }
            Action::SeekTo(to) => self.seek_to(to),
            Action::SeekBy(delta) => {
                let to = self.engine.position() + delta;
                self.seek_to(to);
            }
            Action::Volume(v) => self.set_volume(v),
            Action::VolumeBy(delta) => {
                if let Some(i) = self.current_index() {
                    let v = self.lib.tracks[i].settings.volume + delta;
                    self.set_volume(v);
                }
            }
            Action::Speed(s) => self.set_speed(s),
            Action::ToggleVideoOf(id) => self.toggle_video_of(&id),
            Action::ToggleFavorite(id) => {
                if let Some(i) = self.lib.find(&id) {
                    let fav = &mut self.lib.tracks[i].settings.favorite;
                    *fav = !*fav;
                    self.dirty = true;
                }
            }
            Action::Remove(id) => self.remove(&id),
            Action::Shuffle(on) => {
                self.lib.prefs.shuffle = on;
                self.shuffle_played.clear();
                self.dirty = true;
            }
            Action::CycleRepeat => {
                self.lib.prefs.repeat = match self.lib.prefs.repeat {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                self.dirty = true;
            }
            Action::Download => {
                let url = self.url_input.clone();
                self.start_download(url);
            }
            Action::ClearFinished => self.downloads.retain(|d| !d.done && d.error.is_none()),
            Action::SetTheme(theme) => {
                self.lib.prefs.theme = theme;
                self.dirty = true;
            }
            Action::SetSort(sort) => {
                self.lib.prefs.sort = sort;
                self.dirty = true;
            }
            Action::ToggleMute => {
                self.lib.prefs.muted = !self.lib.prefs.muted;
                let v = self.current_index().map(|i| self.lib.tracks[i].settings.volume).unwrap_or(1.0);
                let audible = self.audible(v);
                self.engine.set_volume(audible);
                self.dirty = true;
            }
            Action::CycleLoop => self.cycle_loop(),
            Action::ToggleRemaining => self.show_remaining = !self.show_remaining,
            Action::ToggleGrid => {
                self.lib.prefs.grid = !self.lib.prefs.grid;
                self.dirty = true;
            }
            Action::ToggleSidebar => self.sidebar_open = !self.sidebar_open,
            Action::ToggleHelp => self.help_open = !self.help_open,
            Action::PlayNext(id) => {
                if self.lib.find(&id).is_some() {
                    self.queue.retain(|x| x != &id);
                    self.queue.push(id);
                    self.toast("Added to play next".into(), false);
                }
            }
            Action::SetRating(id, rating) => {
                if let Some(i) = self.lib.find(&id) {
                    self.lib.tracks[i].settings.rating = rating;
                    self.dirty = true;
                }
            }
            Action::CreatePlaylist(name) => {
                if self.lib.playlists.iter().any(|p| p.name == name) {
                    self.toast("A playlist with that name already exists".into(), true);
                } else {
                    self.lib.playlists.push(Playlist { name: name.clone(), ids: Vec::new() });
                    self.view = View::Playlist(name);
                    self.dirty = true;
                }
            }
            Action::AddToPlaylist(name, id) => {
                if let Some(p) = self.lib.playlists.iter_mut().find(|p| p.name == name) {
                    if !p.ids.contains(&id) {
                        p.ids.push(id);
                    }
                    self.dirty = true;
                }
            }
            Action::RemoveFromPlaylist(name, id) => {
                if let Some(p) = self.lib.playlists.iter_mut().find(|p| p.name == name) {
                    p.ids.retain(|x| x != &id);
                    self.dirty = true;
                }
            }
            Action::ShowInfo(id) => self.info = Some(id),
            Action::OpenSource(url) => {
                if let Err(err) = tools::open_external(&url) {
                    self.toast(format!("Could not open the link: {err}"), true);
                }
            }
            Action::Reveal(path) => {
                if let Err(err) = tools::reveal(&path) {
                    self.toast(format!("Could not open the folder: {err}"), true);
                }
            }
            Action::ExportBackup => self.export_backup(),
            Action::UpdateYtDlp => self.pending_update = true,
            Action::ExportMp3 => {
                if self.export.is_some() {
                    self.toast("An export is already running".into(), false);
                } else {
                    let tracks: Vec<Track> = self
                        .visible_indices()
                        .into_iter()
                        .map(|i| self.lib.tracks[i].clone())
                        .collect();
                    let name = match &self.view {
                        View::All => "All tracks".to_string(),
                        other => other.label(),
                    };
                    let dir = library::data_dir().join("exports").join(export::safe_name(&name));
                    self.export = Some(ExportState { done: 0, total: tracks.len(), current: String::new() });
                    self.pending_export = Some((tracks, dir.clone()));
                    self.last_export = Some(dir);
                }
            }
            Action::OpenExportFolder => {
                if let Some(dir) = self.last_export.clone() {
                    if let Err(err) = tools::open_external(&dir.to_string_lossy()) {
                        self.toast(format!("Could not open the folder: {err}"), true);
                    }
                }
            }
            Action::RetryFailed(name) => {
                for d in self.downloads.iter_mut() {
                    let Some((playlist, track_id)) = d.playlist.clone() else { continue };
                    if playlist != name || d.error.is_none() {
                        continue;
                    }
                    d.error = None;
                    d.started = false;
                    d.done = false;
                    d.percent = None;
                    d.status = "Queued".into();
                    if let Some(p) = self.lib.playlists.iter_mut().find(|p| p.name == name) {
                        if !p.ids.contains(&track_id) {
                            p.ids.push(track_id);
                        }
                    }
                }
                self.dirty = true;
            }
        }
    }

    fn collect_keys(&self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        // Do not hijack typing in the search or URL boxes.
        if ctx.memory(|m| m.focused().is_some()) {
            return;
        }
        let current = self.current.clone();
        let shuffle = self.lib.prefs.shuffle;
        ctx.input(|i| {
            if i.key_pressed(Key::Space) {
                actions.push(Action::TogglePlay);
            }
            if i.key_pressed(Key::M) {
                actions.push(Action::ToggleMute);
            }
            if i.key_pressed(Key::L) {
                actions.push(Action::CycleLoop);
            }
            if i.key_pressed(Key::G) {
                actions.push(Action::ToggleGrid);
            }
            if i.key_pressed(Key::B) {
                actions.push(Action::ToggleSidebar);
            }
            if i.key_pressed(Key::T) {
                actions.push(Action::ToggleRemaining);
            }
            if i.key_pressed(Key::H) {
                actions.push(Action::ToggleHelp);
            }
            if i.key_pressed(Key::ArrowRight) {
                actions.push(Action::SeekBy(5.0));
            }
            if i.key_pressed(Key::ArrowLeft) {
                actions.push(Action::SeekBy(-5.0));
            }
            if i.key_pressed(Key::ArrowUp) {
                actions.push(Action::VolumeBy(0.05));
            }
            if i.key_pressed(Key::ArrowDown) {
                actions.push(Action::VolumeBy(-0.05));
            }
            if i.key_pressed(Key::N) {
                actions.push(Action::Next);
            }
            if i.key_pressed(Key::P) {
                actions.push(Action::Prev);
            }
            if i.key_pressed(Key::S) {
                actions.push(Action::Shuffle(!shuffle));
            }
            if i.key_pressed(Key::R) {
                actions.push(Action::CycleRepeat);
            }
            if let Some(id) = current.clone() {
                if i.key_pressed(Key::V) {
                    actions.push(Action::ToggleVideoOf(id.clone()));
                }
                if i.key_pressed(Key::F) && !i.modifiers.command {
                    actions.push(Action::ToggleFavorite(id));
                }
            }
        });
    }

    fn persist(&mut self, force: bool) {
        if self.dirty && (force || self.last_save.elapsed() > Duration::from_millis(1500)) {
            match library::save(&self.lib) {
                Ok(()) => self.dirty = false,
                Err(err) => self.toast(format!("Could not save library: {err:#}"), true),
            }
            self.last_save = Instant::now();
        }
    }

    #[allow(deprecated)] // Area needs a concrete Id; the salt-based API does not accept one here.
    fn show_toasts(&mut self, ctx: &egui::Context, pal: Palette) {
        self.toasts.retain(|t| t.at.elapsed() < Duration::from_secs(5));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(Id::new("rustplayer-toasts"))
            .anchor(Align2::RIGHT_BOTTOM, vec2(-16.0, -130.0))
            .order(Order::Foreground)
            .show(ctx, |ui| {
                for t in &self.toasts {
                    let age = t.at.elapsed().as_secs_f32();
                    let alpha = (age / 0.25).min(1.0) * ((5.0 - age) / 0.6).clamp(0.0, 1.0);
                    let slide = 1.0 - ease_out(age / 0.35);
                    let fill = if t.error { DANGER } else { pal.surface_hi };
                    let fg = if t.error { Color32::WHITE } else { pal.text };
                    ui.horizontal(|ui| {
                        ui.add_space(slide * 80.0);
                        egui::Frame::default()
                            .fill(fill.gamma_multiply(alpha))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.label(RichText::new(&t.text).color(fg.gamma_multiply(alpha)));
                            });
                    });
                    ui.add_space(6.0);
                }
            });
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    fn schedule_repaint(&self, ctx: &egui::Context) {
        if self.last_anim.elapsed() < Duration::from_millis(1000) {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        if self.sleep_at.is_some() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if self.video_wanted() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if self.engine.is_playing() {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.downloads.iter().any(|d| !d.done && d.error.is_none()) {
            ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_resume();
        self.persist(true);
    }
}

/// The file to play: the small audio file, unless the picture is wanted and a video exists.
fn media_for(track: &Track, want_video: bool) -> PathBuf {
    match (&track.video, want_video) {
        (Some(video), true) => video.clone(),
        _ => track.audio.clone(),
    }
}

fn load_cover(ctx: &egui::Context, id: &str, path: &Path) -> Option<TextureHandle> {
    let image = image::open(path).ok()?;
    let thumb = image.thumbnail(160, 160).to_rgba8();
    let (w, h) = thumb.dimensions();
    let color = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], thumb.as_raw());
    Some(ctx.load_texture(format!("cover-{id}"), color, TextureOptions::LINEAR))
}

fn hash_id(id: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

fn fmt_time(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".into();
    }
    let total = secs as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn short(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}...", text.chars().take(max).collect::<String>())
    } else {
        text.to_string()
    }
}

impl App {
    fn top_bar(&mut self, root: &mut egui::Ui, actions: &mut Vec<Action>, pal: Palette) {
        egui::Panel::top("top")
            .frame(egui::Frame::default().fill(pal.panel).inner_margin(Margin::symmetric(16, 8)))
            .show(root, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rust Player").size(20.0).strong().color(pal.accent));
                ui.add_space(14.0);
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .id(search_id())
                        .hint_text("Search (Ctrl+F)")
                        .desired_width(200.0),
                );
                let mut view = self.view.clone();
                egui::ComboBox::from_id_salt("view")
                    .selected_text(view.label())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut view, View::All, View::All.label());
                        ui.selectable_value(&mut view, View::Favorites, View::Favorites.label());
                        ui.selectable_value(&mut view, View::Recent, View::Recent.label());
                        ui.selectable_value(&mut view, View::Top, View::Top.label());
                        for p in &self.lib.playlists {
                            let option = View::Playlist(p.name.clone());
                            let text = option.label();
                            ui.selectable_value(&mut view, option, text);
                        }
                    });
                if view != self.view {
                    self.view = view;
                }

                let mut sort = self.lib.prefs.sort;
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(format!("Sort: {}", sort.label()))
                    .show_ui(ui, |ui| {
                        for option in SortMode::ALL {
                            ui.selectable_value(&mut sort, option, option.label());
                        }
                    });
                if sort != self.lib.prefs.sort {
                    actions.push(Action::SetSort(sort));
                }

                let mut sleep = self.sleep_minutes;
                egui::ComboBox::from_id_salt("sleep")
                    .selected_text(if sleep == 0 {
                        "Sleep: off".to_string()
                    } else {
                        format!("Sleep: {sleep} min")
                    })
                    .show_ui(ui, |ui| {
                        for minutes in [0u32, 15, 30, 60, 90] {
                            let text = if minutes == 0 {
                                "Off".to_string()
                            } else {
                                format!("{minutes} minutes")
                            };
                            ui.selectable_value(&mut sleep, minutes, text);
                        }
                    });
                if sleep != self.sleep_minutes {
                    self.sleep_minutes = sleep;
                    self.sleep_at =
                        (sleep > 0).then(|| Instant::now() + Duration::from_secs(u64::from(sleep) * 60));
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut theme = self.lib.prefs.theme;
                    egui::ComboBox::from_id_salt("theme")
                        .selected_text(format!("Theme: {}", theme.name()))
                        .show_ui(ui, |ui| {
                            for option in ThemeKind::ALL {
                                ui.selectable_value(&mut theme, option, option.name());
                            }
                        });
                    if theme != self.lib.prefs.theme {
                        actions.push(Action::SetTheme(theme));
                    }
                });
            });
            ui.add_space(6.0);
        });
    }

    fn left_panel(&mut self, root: &mut egui::Ui, actions: &mut Vec<Action>, pal: Palette, open: f32) {
        egui::Panel::left("left")
            .exact_size(300.0 * open)
            .resizable(false)
            .frame(egui::Frame::default().fill(pal.panel).inner_margin(Margin::same(12)))
            .show(root, |ui| {
                ui.set_min_width(276.0);
                card(ui, pal, |ui| {
                    ui.label(RichText::new("Add music").size(18.0).strong().color(pal.text));
                    ui.label(RichText::new("Paste a video or playlist link from YouTube or YouTube Music.").small().color(pal.muted));
                    ui.add_space(6.0);
                    let input = ui.add(
                        TextEdit::singleline(&mut self.url_input)
                            .hint_text("https://music.youtube.com/watch?v=...")
                            .desired_width(f32::INFINITY),
                    );
                    let enter_pressed = input.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    if ui
                        .checkbox(&mut self.lib.prefs.audio_only_downloads, "Audio only (smaller files)")
                        .changed()
                    {
                        self.dirty = true;
                    }
                    ui.add_space(6.0);
                    let download = ui.add_sized(
                        [ui.available_width(), 36.0],
                        Button::new(RichText::new("Download").strong().color(pal.accent_text))
                            .fill(pal.accent)
                            .corner_radius(CornerRadius::same(10)),
                    );
                    if download.clicked() || enter_pressed {
                        actions.push(Action::Download);
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Video keeps the picture and cover art. Drop audio files onto the window to import them.")
                            .small()
                            .color(pal.muted),
                    );
                });

                ui.add_space(10.0);
                card(ui, pal, |ui| {
                    ui.label(RichText::new("Share as MP3").strong().size(16.0).color(pal.text));
                    ui.label(
                        RichText::new("Converts the tracks in this view to MP3 files with cover art.")
                            .small()
                            .color(pal.muted),
                    );
                    match &self.export {
                        Some(e) => {
                            ui.add(
                                egui::ProgressBar::new(e.done as f32 / e.total.max(1) as f32)
                                    .text(format!("{} of {}: {}", e.done, e.total, short(&e.current, 24))),
                            );
                        }
                        None => {
                            let count = self.visible_indices().len();
                            if ui
                                .add_enabled(count > 0, Button::new(format!("Export {count} as MP3")))
                                .clicked()
                            {
                                actions.push(Action::ExportMp3);
                            }
                            if self.last_export.is_some() && ui.small_button("Open export folder").clicked() {
                                actions.push(Action::OpenExportFolder);
                            }
                        }
                    }
                });

                ui.add_space(10.0);
                card(ui, pal, |ui| {
                    ui.label(RichText::new("Playlists").strong().size(16.0).color(pal.text));
                    ui.horizontal(|ui| {
                        let box_ = ui.add(
                            TextEdit::singleline(&mut self.new_playlist)
                                .hint_text("New playlist")
                                .desired_width(170.0),
                        );
                        let enter = box_.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if ui.button("Create").clicked() || enter {
                            let name = self.new_playlist.trim().to_string();
                            if !name.is_empty() {
                                actions.push(Action::CreatePlaylist(name));
                                self.new_playlist.clear();
                            }
                        }
                    });
                });

                ui.add_space(10.0);
                card(ui, pal, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Downloads").strong().size(16.0).color(pal.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Clear finished").clicked() {
                                actions.push(Action::ClearFinished);
                            }
                        });
                    });
                    // One summary per playlist; single items show individually.
                    let mut groups: Vec<(String, usize, usize, usize)> = Vec::new();
                    for d in &self.downloads {
                        if let Some((name, _)) = &d.playlist {
                            match groups.iter_mut().find(|g| &g.0 == name) {
                                Some(g) => {
                                    g.1 += 1;
                                    g.2 += usize::from(d.done);
                                    g.3 += usize::from(d.error.is_some());
                                }
                                None => groups.push((
                                    name.clone(),
                                    1,
                                    usize::from(d.done),
                                    usize::from(d.error.is_some()),
                                )),
                            }
                        }
                    }
                    egui::ScrollArea::vertical()
                        .id_salt("downloads")
                        .max_height((ui.available_height() - 40.0).max(60.0))
                        .show(ui, |ui| {
                            if self.downloads.is_empty() {
                                ui.label(RichText::new("No downloads yet.").color(pal.muted));
                            }
                            for (name, total, done, failed) in &groups {
                                ui.label(RichText::new(name).strong().color(pal.text));
                                ui.add(
                                    egui::ProgressBar::new(*done as f32 / (*total).max(1) as f32)
                                        .text(format!("{done} of {total} done, {failed} failed")),
                                );
                                if *failed > 0 && ui.small_button("Retry failed").clicked() {
                                    actions.push(Action::RetryFailed(name.clone()));
                                }
                                ui.add_space(8.0);
                            }
                            for d in &self.downloads {
                                if d.listing && d.done {
                                    continue;
                                }
                                let shown_alone = match &d.playlist {
                                    None => true,
                                    Some(_) => d.error.is_some() || (d.started && !d.done),
                                };
                                if !shown_alone {
                                    continue;
                                }
                                let shown = if d.label.is_empty() { &d.url } else { &d.label };
                                ui.label(RichText::new(short(shown, 42)).small().color(pal.muted));
                                if let Some(err) = &d.error {
                                    ui.label(RichText::new(err.as_str()).color(DANGER));
                                } else if d.done {
                                    ui.label(RichText::new(d.status.as_str()).color(pal.accent));
                                } else {
                                    ui.add(
                                        egui::ProgressBar::new(d.percent.unwrap_or(0.0) / 100.0)
                                            .text(d.status.as_str())
                                            .animate(d.percent.is_none()),
                                    );
                                }
                                ui.add_space(6.0);
                            }
                        });
                });

                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    if ui.small_button("Export library backup").clicked() {
                        actions.push(Action::ExportBackup);
                    }
                    if ui.small_button("Update yt-dlp").clicked() {
                        actions.push(Action::UpdateYtDlp);
                    }
                    ui.label(
                        RichText::new(format!("Data folder: {}", library::data_dir().display()))
                            .small()
                            .color(pal.muted),
                    );
                    ui.label(
                        RichText::new(format!("{} tracks in library", self.lib.tracks.len()))
                            .small()
                            .color(pal.muted),
                    );
                });
            });
    }

    fn bottom_bar(&mut self, root: &mut egui::Ui, actions: &mut Vec<Action>, pal: Palette) {
        let current: Option<Track> = self.current_index().map(|i| self.lib.tracks[i].clone());
        let cover = current
            .as_ref()
            .and_then(|t| self.covers.get(&t.id))
            .and_then(|c| c.clone());
        let has_track = current.is_some();
        let playing = self.engine.is_playing();
        let position = self
            .seek_preview
            .unwrap_or_else(|| if has_track { self.engine.position() } else { 0.0 });
        let duration = if has_track { self.engine.duration() } else { 0.0 };
        let settings = current
            .as_ref()
            .map(|t| t.settings.clone())
            .unwrap_or_default();
        let muted = self.lib.prefs.muted;
        let k = ease_out(self.track_anim.elapsed().as_secs_f32() / 0.45);
        let loop_text = match (self.loop_a, self.loop_b) {
            (None, _) => "Loop: off".to_string(),
            (Some(a), None) => format!("Loop from {}", fmt_time(a)),
            (Some(a), Some(b)) => format!("Loop {} to {}", fmt_time(a), fmt_time(b)),
        };
        let loop_button = match (self.loop_a, self.loop_b) {
            (None, _) => "Loop",
            (Some(_), None) => "Set B",
            (Some(_), Some(_)) => "A-B",
        };
        let time_text = if self.show_remaining {
            format!("-{}", fmt_time((duration - position).max(0.0)))
        } else {
            fmt_time(duration)
        };

        egui::Panel::bottom("player")
            .frame(egui::Frame::default().fill(pal.panel).inner_margin(Margin::symmetric(18, 10)))
            .show(root, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                let painter = ui.painter().clone();
                match (&cover, &current) {
                    (Some(tex), _) => {
                        let art = Rect::from_center_size(rect.center(), Vec2::splat(52.0 * (0.7 + 0.3 * k)));
                        painter.image(tex.id(), art, full_uv(), Color32::WHITE);
                    }
                    (None, Some(track)) => {
                        let art = Rect::from_center_size(rect.center(), Vec2::splat(52.0 * (0.7 + 0.3 * k)));
                        draw_placeholder(&painter, art, track)
                    }
                    (None, None) => {
                        painter.rect_filled(rect, CornerRadius::same(8), pal.surface);
                    }
                }
                ui.add_space(8.0 + (1.0 - k) * 26.0);
                ui.vertical(|ui| {
                    ui.set_width(230.0);
                    let title = current.as_ref().map(|t| t.title.as_str()).unwrap_or("Nothing playing");
                    let artist = current
                        .as_ref()
                        .map(|t| t.artist.as_str())
                        .unwrap_or("Pick a track or press Download");
                    ui.add(Label::new(RichText::new(title).strong().size(15.0)).truncate());
                    ui.add(Label::new(RichText::new(artist).size(12.0).color(pal.muted)).truncate());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut volume = settings.volume;
                    ui.spacing_mut().slider_width = 120.0;
                    if ui
                        .add_enabled(
                            has_track,
                            egui::Slider::new(&mut volume, 0.0..=1.0).show_value(false),
                        )
                        .changed()
                    {
                        actions.push(Action::Volume(volume));
                    }
                    ui.label(RichText::new("Volume").small().color(pal.muted));
                    if ui
                        .add_enabled(true, egui::Button::new(if muted { "Muted" } else { "Mute" }).selected(muted))
                        .clicked()
                    {
                        actions.push(Action::ToggleMute);
                    }
                    ui.add_space(8.0);

                    let mut speed = settings.speed;
                    ui.add_enabled_ui(has_track, |ui| {
                        egui::ComboBox::from_id_salt("speed")
                            .width(78.0)
                            .selected_text(format!("{speed}x"))
                            .show_ui(ui, |ui| {
                                for option in SPEEDS {
                                    if ui
                                        .selectable_value(&mut speed, option, format!("{option}x"))
                                        .clicked()
                                    {
                                        actions.push(Action::Speed(option));
                                    }
                                }
                            });
                    });
                    ui.add_space(8.0);

                    let has_video = current.as_ref().is_some_and(|t| t.video.is_some());
                    let video_on = has_video && settings.video;
                    let video_id = current.as_ref().map(|t| t.id.clone());
                    if ui
                        .add_enabled(has_video, egui::Button::new("Video").selected(video_on))
                        .clicked()
                    {
                        if let Some(id) = video_id.clone() {
                            actions.push(Action::ToggleVideoOf(id));
                        }
                    }
                    if let Some(id) = video_id {
                        let fav = settings.favorite;
                        if ui.selectable_label(fav, "Favorite").clicked() {
                            actions.push(Action::ToggleFavorite(id));
                        }
                    }
                });
            });

            ui.add_space(4.0);
            ui.vertical_centered(|ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.lib.prefs.shuffle, "Shuffle").clicked() {
                        actions.push(Action::Shuffle(!self.lib.prefs.shuffle));
                    }
                    ui.add_space(6.0);
                    let prev = icon_button(ui, 40.0, pal.text, pal.surface_hi, |p, r, c| {
                        draw_skip(p, r, true, c)
                    });
                    if prev.clicked() {
                        actions.push(Action::Prev);
                    }
                    // Play/pause morphs between its two shapes.
                    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::click());
                    let morph = ui.ctx().animate_bool_with_time(ui.scope_id().with("play-morph"), playing, 0.18);
                    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
                    let painter = ui.painter().clone();
                    painter.circle_filled(rect.center(), 26.0 + 2.0 * hover, pal.accent);
                    let ripple = self.play_anim.elapsed().as_secs_f32() / 0.55;
                    if ripple < 1.0 {
                        painter.circle_stroke(
                            rect.center(),
                            26.0 + 24.0 * ease_out(ripple),
                            Stroke::new(2.0, pal.accent.gamma_multiply(1.0 - ripple)),
                        );
                    }
                    draw_play_pause(&painter, rect.shrink(16.0), morph, pal.accent_text);
                    if resp.clicked() {
                        actions.push(Action::TogglePlay);
                    }
                    let next = icon_button(ui, 40.0, pal.text, pal.surface_hi, |p, r, c| {
                        draw_skip(p, r, false, c)
                    });
                    if next.clicked() {
                        actions.push(Action::Next);
                    }
                    ui.add_space(6.0);
                    let repeat = self.lib.prefs.repeat;
                    let repeat_text = match repeat {
                        RepeatMode::Off => "Repeat: Off",
                        RepeatMode::All => "Repeat: All",
                        RepeatMode::One => "Repeat: One",
                    };
                    if ui.selectable_label(repeat != RepeatMode::Off, repeat_text).clicked() {
                        actions.push(Action::CycleRepeat);
                    }
                    if ui
                        .selectable_label(self.loop_a.is_some(), loop_button)
                        .on_hover_text(loop_text.clone())
                        .clicked()
                    {
                        actions.push(Action::CycleLoop);
                    }
                });
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(fmt_time(position)).monospace().color(pal.muted));
                let width = (ui.available_width() - 70.0).max(120.0);
                let (rect, resp) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click_and_drag());
                let live = has_track && duration > 0.0;
                let hot = ui.ctx().animate_bool_with_time(
                    resp.id.with("hot"),
                    resp.hovered() || resp.dragged(),
                    0.12,
                );
                let frac = if live { (position / duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
                let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0 + 3.0 * hot));
                let filled = Rect::from_min_max(
                    bar.min,
                    pos2(bar.left() + bar.width() * frac, bar.bottom()),
                );
                let painter = ui.painter();
                painter.rect_filled(bar, CornerRadius::same(3), pal.surface_hi);
                painter.rect_filled(filled, CornerRadius::same(3), pal.accent);
                painter.circle_filled(pos2(filled.right(), bar.center().y), 3.0 + 3.0 * hot, pal.accent);
                if live && (resp.clicked() || resp.dragged()) {
                    if let Some(p) = resp.interact_pointer_pos() {
                        let f = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64;
                        self.seek_preview = Some(f * duration);
                    }
                }
                if live && (resp.drag_stopped() || resp.clicked()) {
                    if let Some(to) = self.seek_preview.take() {
                        actions.push(Action::SeekTo(to));
                    }
                }
                let time = ui.add(
                    Label::new(RichText::new(time_text).monospace().color(pal.muted)).sense(Sense::click()),
                );
                if time.on_hover_text("Click: total or time left").clicked() {
                    actions.push(Action::ToggleRemaining);
                }
            });
        });
    }

    fn central_panel(&self, root: &mut egui::Ui, visible: &[usize], actions: &mut Vec<Action>, pal: Palette, video_t: f32) {
        egui::CentralPanel::default().show(root, |ui| {
            if video_t > 0.001 {
                if let Some(tex) = &self.video_tex {
                    let size = tex.resolution_vec2();
                    let aspect = size.x / size.y.max(1.0);
                    let pad = 10.0;
                    let avail = ui.available_width() - 2.0 * pad - 8.0;
                    let max_h = (ui.available_height() * 0.62).max(140.0);
                    let mut w = avail.min(960.0);
                    let mut h = w / aspect;
                    if h > max_h {
                        h = max_h;
                        w = h * aspect;
                    }
                    ui.add_space(14.0 * video_t);
                    ui.vertical_centered(|ui| {
                        // Reserve the card's full height and reveal it from the centre while it opens.
                        let full = vec2(w + 2.0 * pad, h + 2.0 * pad);
                        let (outer, _) = ui.allocate_exact_size(vec2(full.x, full.y * video_t), Sense::hover());
                        let painter = ui.painter().with_clip_rect(outer);
                        let card = Rect::from_center_size(outer.center(), full);
                        painter.rect_filled(
                            card.translate(vec2(0.0, 8.0)).expand(3.0),
                            CornerRadius::same(22),
                            Color32::BLACK.gamma_multiply(0.38 * video_t),
                        );
                        painter.rect_filled(card, CornerRadius::same(18), pal.panel);
                        painter.rect_stroke(
                            card,
                            CornerRadius::same(18),
                            Stroke::new(1.0, pal.surface_hi),
                            StrokeKind::Inside,
                        );
                        let picture = Rect::from_center_size(card.center(), vec2(w, h));
                        painter.image(
                            tex.id(),
                            picture,
                            full_uv(),
                            Color32::WHITE.gamma_multiply(video_t),
                        );
                    });
                    ui.add_space(18.0 * video_t);
                }
            }

            let total: f64 = visible.iter().map(|&i| self.lib.tracks[i].duration_secs).sum();
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} tracks  |  {}", visible.len(), fmt_total(total))).color(pal.muted));
                if !self.queue.is_empty() {
                    ui.label(RichText::new(format!("Up next: {}", self.queue.len())).color(pal.accent));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.selectable_label(self.lib.prefs.grid, "Grid view").clicked() {
                        actions.push(Action::ToggleGrid);
                    }
                });
            });
            ui.add_space(4.0);

            if self.lib.tracks.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(90.0);
                    ui.label(RichText::new("Your library is empty").size(20.0).strong());
                    ui.label(
                        RichText::new("Paste a YouTube link on the left, or drop audio files onto the window.")
                            .color(pal.muted),
                    );
                });
                return;
            }
            if visible.is_empty() {
                ui.label(RichText::new("No tracks match this view or search.").color(pal.muted));
                return;
            }

            let current = self.current.as_deref();
            let playing = self.engine.is_playing();
            let since = self.list_anim.elapsed().as_secs_f32();
            let stagger = |index: usize| ease_out((since - (index as f32 * 0.05).min(0.6)) / 0.5);
            if self.lib.prefs.grid {
                let cols = ((ui.available_width() + 8.0) / (CARD_W + 8.0)).floor().max(1.0) as usize;
                let rows = visible.len().div_ceil(cols);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, CARD_H, rows, |ui, range| {
                        for row in range {
                            ui.horizontal(|ui| {
                                for c in 0..cols {
                                    let Some(&idx) = visible.get(row * cols + c) else { break };
                                    let track = &self.lib.tracks[idx];
                                    let is_current = current == Some(track.id.as_str());
                                    let cover = self.covers.get(&track.id).and_then(|c| c.as_ref());
                                    let enter = stagger(row * cols + c);
                                    draw_card(ui, track, is_current, cover, &self.lib.playlists, pal, enter, actions);
                                }
                            });
                        }
                    });
            } else {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, ROW_H, visible.len(), |ui, range| {
                        for row in range {
                            let track = &self.lib.tracks[visible[row]];
                            let is_current = current == Some(track.id.as_str());
                            let cover = self.covers.get(&track.id).and_then(|c| c.as_ref());
                            let enter = stagger(row);
                            ui.horizontal(|ui| {
                                ui.add_space((1.0 - enter) * 90.0);
                                draw_row(
                                    ui,
                                    track,
                                    is_current,
                                    is_current && playing,
                                    cover,
                                    &self.lib.playlists,
                                    pal,
                                    actions,
                                );
                            });
                        }
                    });
            }
        });
    }

    fn show_info(&mut self, ctx: &egui::Context) {
        let Some(id) = self.info.clone() else { return };
        let Some(i) = self.lib.find(&id) else {
            self.info = None;
            return;
        };
        let t = self.lib.tracks[i].clone();
        let mut open = true;
        Window::new("Track info")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label(RichText::new(&t.title).strong().size(16.0));
                ui.label(if t.artist.is_empty() { "Unknown artist" } else { t.artist.as_str() });
                ui.separator();
                let rating = if t.settings.rating == 0 {
                    "Unrated".to_string()
                } else {
                    format!("{} / 5", t.settings.rating)
                };
                let last = if t.settings.last_played == 0 {
                    "Never".to_string()
                } else {
                    fmt_date(t.settings.last_played)
                };
                let mut rows: Vec<(&str, String)> = vec![
                    ("Length", fmt_time(t.duration_secs)),
                    ("Plays", t.settings.plays.to_string()),
                    ("Rating", rating),
                    ("Favorite", if t.settings.favorite { "Yes".into() } else { "No".into() }),
                    ("Speed", format!("{}x", t.settings.speed)),
                    ("Volume", format!("{:.0}%", t.settings.volume * 100.0)),
                    ("Added", fmt_date(t.added_at)),
                    ("Last played", last),
                    ("Source", t.source.clone()),
                    ("Audio file", t.audio.display().to_string()),
                ];
                if let Some(video) = &t.video {
                    rows.push(("Video file", video.display().to_string()));
                }
                egui::Grid::new("info-grid")
                    .num_columns(2)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        for (key, value) in rows {
                            ui.label(RichText::new(key).strong());
                            ui.label(value);
                            ui.end_row();
                        }
                    });
            });
        if !open {
            self.info = None;
        }
    }

    fn show_help(&mut self, ctx: &egui::Context) {
        if !self.help_open {
            return;
        }
        let mut open = true;
        Window::new("Keyboard shortcuts")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                egui::Grid::new("help-grid")
                    .num_columns(2)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for (key, what) in SHORTCUTS {
                            ui.label(RichText::new(key).monospace().strong());
                            ui.label(what);
                            ui.end_row();
                        }
                    });
            });
        if !open {
            self.help_open = false;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx_owned = root.ctx().clone();
        let ctx = &ctx_owned;
        let theme_kind = self.lib.prefs.theme;
        if self.applied_theme != Some(theme_kind) {
            theme::apply(ctx, &theme_kind.palette());
            self.applied_theme = Some(theme_kind);
        }
        let pal = theme_kind.palette();

        self.drain_downloads();
        self.drain_exports();
        self.pump_queue(ctx);
        self.handle_dropped_files(ctx);
        self.playback_tick();
        self.pump_video(ctx);

        let visible = self.visible_indices();
        let key = format!(
            "{}|{}|{:?}|{}|{}",
            self.view.label(),
            self.search,
            self.lib.prefs.sort,
            self.lib.prefs.grid,
            visible.len()
        );
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let key_hash = hasher.finish();
        if key_hash != self.list_key {
            self.list_key = key_hash;
            self.list_anim = Instant::now();
            self.kick();
        }
        self.ensure_covers(ctx, &visible);

        let mut actions = Vec::new();
        self.collect_keys(ctx, &mut actions);
        if ctx.input(|i| i.modifiers.command && i.key_pressed(Key::F)) {
            ctx.memory_mut(|m| m.request_focus(search_id()));
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.help_open = false;
            self.info = None;
        }
        let open = ctx.animate_bool_with_time(uid("sidebar"), self.sidebar_open, 0.22);
        let video_t = ctx.animate_bool_with_time(uid("video-open"), self.video_wanted(), 0.28);
        self.top_bar(root, &mut actions, pal);
        if open > 0.01 {
            self.left_panel(root, &mut actions, pal, open);
        }
        self.bottom_bar(root, &mut actions, pal);
        self.central_panel(root, &visible, &mut actions, pal, video_t);
        self.show_toasts(ctx, pal);
        self.show_import(ctx);
        self.show_info(ctx);
        self.show_help(ctx);

        for action in actions {
            self.apply(action);
        }
        self.persist(false);
        self.schedule_repaint(ctx);
    }
}

fn full_uv() -> Rect {
    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
}

/// A round icon button with a hover highlight that fades in.
fn icon_button(
    ui: &mut egui::Ui,
    size: f32,
    color: Color32,
    hover_fill: Color32,
    draw: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.12);
    let painter = ui.painter();
    if hover > 0.0 {
        painter.circle_filled(rect.center(), size / 2.0, hover_fill.gamma_multiply(hover));
    }
    draw(painter, rect.shrink(size * 0.3), color);
    resp
}

/// Previous/next icon: a triangle with a bar on the outer side.
fn draw_skip(painter: &egui::Painter, rect: Rect, left: bool, color: Color32) {
    let c = rect.center();
    let w = rect.width() / 2.0;
    let h = rect.height() / 2.0;
    let (bar_x, tip_x, base_x) = if left {
        (c.x - w, c.x + w * 0.4, c.x + w * 0.1)
    } else {
        (c.x + w, c.x - w * 0.4, c.x - w * 0.1)
    };
    painter.add(Shape::convex_polygon(
        vec![pos2(base_x, c.y - h), pos2(base_x, c.y + h), pos2(tip_x, c.y)],
        color,
        Stroke::NONE,
    ));
    painter.rect_filled(
        Rect::from_center_size(pos2(bar_x, c.y), vec2(2.5, h * 2.0)),
        CornerRadius::same(1),
        color,
    );
}

/// Play/pause icon. `t` = 0 shows the play triangle, `t` = 1 shows the pause bars.
fn draw_play_pause(painter: &egui::Painter, rect: Rect, t: f32, color: Color32) {
    let c = rect.center();
    let s = rect.height() / 2.0;
    let tri_alpha = 1.0 - t;
    if tri_alpha > 0.01 {
        let shift = t * s * 0.25;
        let pts = vec![
            pos2(c.x - s * 0.7 + shift, c.y - s),
            pos2(c.x - s * 0.7 + shift, c.y + s),
            pos2(c.x + s * 0.9 + shift, c.y),
        ];
        painter.add(Shape::convex_polygon(pts, color.gamma_multiply(tri_alpha), Stroke::NONE));
    }
    if t > 0.01 {
        let bar_w = s * 0.55;
        let gap = s * 0.42;
        for x in [c.x - gap, c.x + gap] {
            painter.rect_filled(
                Rect::from_center_size(pos2(x, c.y), vec2(bar_w, s * 2.0)),
                CornerRadius::same(2),
                color.gamma_multiply(t),
            );
        }
    }
}

/// Coloured square with the track's initial, used when there is no cover art.
fn draw_placeholder(painter: &egui::Painter, rect: Rect, track: &Track) {
    let h = hash_id(&track.id);
    let color = Color32::from_rgb(
        70 + (h & 0x7F) as u8,
        70 + ((h >> 8) & 0x7F) as u8,
        110 + ((h >> 16) & 0x7F) as u8,
    );
    painter.rect_filled(rect, CornerRadius::same(8), color);
    let letter = track
        .title
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".into());
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        letter,
        FontId::proportional(rect.height() * 0.42),
        Color32::WHITE,
    );
}

/// Draws a small rounded label ending at `right`. Returns the new right edge.
fn pill(painter: &egui::Painter, right: f32, cy: f32, text: &str, fill: Color32, fg: Color32) -> f32 {
    let galley = painter.layout_no_wrap(text.to_string(), FontId::proportional(11.0), fg);
    let w = galley.size().x + 14.0;
    let rect = Rect::from_min_size(pos2(right - w, cy - 9.0), vec2(w, 18.0));
    painter.rect_filled(rect, CornerRadius::same(9), fill);
    let text_pos = rect.min + vec2(7.0, (18.0 - galley.size().y) / 2.0);
    painter.galley(text_pos, galley, fg);
    rect.left() - 6.0
}

/// True for a playlist link. A watch link with a list parameter is treated as one video.
fn is_playlist_url(url: &str) -> bool {
    url.contains("/playlist?") && url.contains("list=")
}

/// "Name", or "Name (2)", "Name (3)"... if that name is already taken.
fn unique_playlist_name(playlists: &[Playlist], base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Playlist" } else { base };
    let mut candidate = base.to_string();
    let mut n = 2;
    while playlists.iter().any(|p| p.name == candidate) {
        candidate = format!("{base} ({n})");
        n += 1;
    }
    candidate
}

#[cfg(test)]
mod playlist_name_tests {
    use super::*;

    #[test]
    fn recognises_playlist_links_only() {
        assert!(is_playlist_url("https://www.youtube.com/playlist?list=PLabc"));
        assert!(is_playlist_url("https://music.youtube.com/playlist?list=OLAK5uy_x"));
        assert!(!is_playlist_url("https://www.youtube.com/watch?v=abc&list=PLabc"));
        assert!(!is_playlist_url("https://youtu.be/abc"));
    }

    #[test]
    fn numbers_duplicate_playlist_names() {
        let existing = vec![
            Playlist { name: "Mix".into(), ids: vec![] },
            Playlist { name: "Mix (2)".into(), ids: vec![] },
        ];
        assert_eq!(unique_playlist_name(&existing, "Mix"), "Mix (3)");
        assert_eq!(unique_playlist_name(&existing, "Other"), "Other");
        assert_eq!(unique_playlist_name(&existing, "  "), "Playlist");
    }
}

/// A rounded surface that groups related controls in a panel.
fn card(ui: &mut egui::Ui, pal: Palette, add: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::default()
        .fill(pal.surface)
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// Ease-out curve: fast start, soft landing. Input is clamped to 0..1.
fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

#[allow(deprecated)]
fn uid(name: &'static str) -> Id {
    Id::new(name)
}

fn search_id() -> Id {
    uid("search-box")
}

/// "2 h 5 min" style length for the header.
fn fmt_total(secs: f64) -> String {
    let total = secs.max(0.0) as u64;
    let (h, m) = (total / 3600, (total % 3600) / 60);
    if h > 0 {
        format!("{h} h {m} min")
    } else {
        format!("{m} min")
    }
}

fn fmt_date(secs: u64) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|d| d.with_timezone(&chrono::Local).format("%d %b %Y, %H:%M").to_string())
        .unwrap_or_default()
}

/// One library row: cover, title, artist, and badges. Clicking plays it.
fn draw_row(
    ui: &mut egui::Ui,
    track: &Track,
    is_current: bool,
    is_playing: bool,
    cover: Option<&TextureHandle>,
    playlists: &[Playlist],
    pal: Palette,
    actions: &mut Vec<Action>,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.14);
    let painter = ui.painter().clone();

    let cur = ui.ctx().animate_bool_with_time(resp.id.with("cur"), is_current, 0.2);
    painter.rect_filled(
        rect.shrink2(vec2(2.0, 3.0)),
        CornerRadius::same(12),
        pal.surface_hi.gamma_multiply(hover),
    );
    if cur > 0.0 {
        painter.rect_filled(
            rect.shrink2(vec2(2.0, 3.0)),
            CornerRadius::same(12),
            pal.accent.gamma_multiply(0.22 * cur),
        );
    }

    let cover_rect = Rect::from_min_size(rect.min + vec2(12.0, (ROW_H - 44.0) / 2.0), Vec2::splat(44.0));
    match cover {
        Some(tex) => {
            painter.image(tex.id(), cover_rect, full_uv(), Color32::WHITE);
        }
        None => draw_placeholder(&painter, cover_rect, track),
    }
    if is_current && is_playing {
        // Three bouncing bars on the cover corner.
        let t = ui.ctx().input(|i| i.time) as f32;
        let base = cover_rect.right_bottom() - vec2(7.0, 7.0);
        painter.circle_filled(base, 12.0, pal.bg);
        for k in 0..3 {
            let h = 4.0 + 9.0 * (0.5 + 0.5 * (t * 7.0 + k as f32 * 2.1).sin());
            let x = base.x - 5.0 + k as f32 * 4.0;
            painter.rect_filled(
                Rect::from_min_max(pos2(x - 1.5, base.y + 5.0 - h), pos2(x + 1.5, base.y + 5.0)),
                CornerRadius::same(1),
                pal.accent,
            );
        }
    }

    let text_rect = Rect::from_min_max(
        pos2(cover_rect.right() + 12.0, rect.top() + 6.0),
        pos2(rect.right() - 260.0, rect.bottom() - 6.0),
    );
    let artist = if track.artist.is_empty() { "Unknown artist" } else { track.artist.as_str() };
    let title_color = if is_current { pal.accent } else { pal.text };
    ui.scope_builder(UiBuilder::new().max_rect(text_rect), |ui| {
        ui.vertical(|ui| {
            ui.add(Label::new(RichText::new(&track.title).size(15.0).color(title_color)).truncate());
            ui.add(Label::new(RichText::new(artist).size(12.0).color(pal.muted)).truncate());
        });
    });

    // Right-hand side: duration, then badges from right to left.
    let cy = rect.center().y;
    let mut x = rect.right() - 14.0;
    let duration = fmt_time(track.duration_secs);
    let dur_galley = painter.layout_no_wrap(duration, FontId::monospace(12.0), pal.muted);
    let dur_w = dur_galley.size().x;
    painter.galley(pos2(x - dur_w, cy - dur_galley.size().y / 2.0), dur_galley, pal.muted);
    x -= dur_w + 12.0;
    if track.settings.favorite {
        x = pill(&painter, x, cy, "Favorite", pal.accent.gamma_multiply(0.35), pal.text);
    }
    if track.settings.rating > 0 {
        x = pill(&painter, x, cy, &format!("{}/5", track.settings.rating), pal.surface, pal.text);
    }
    if track.video.is_some() && track.settings.video {
        x = pill(&painter, x, cy, "VIDEO", pal.surface, pal.text);
    }
    if (track.settings.speed - 1.0).abs() > 0.001 {
        let _ = pill(&painter, x, cy, &format!("{}x", track.settings.speed), pal.surface, pal.text);
    }

    if resp.clicked() {
        actions.push(Action::Play(track.id.clone()));
    }
    resp.context_menu(|ui| track_menu(ui, track, playlists, actions));
}

/// One grid card: square cover that lifts on hover, title and artist below.
fn draw_card(
    ui: &mut egui::Ui,
    track: &Track,
    is_current: bool,
    cover: Option<&TextureHandle>,
    playlists: &[Playlist],
    pal: Palette,
    enter: f32,
    actions: &mut Vec<Action>,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(CARD_W, CARD_H - 8.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.15);
    let painter = ui.painter().clone();

    let side = (CARD_W - 8.0) * (0.8 + 0.2 * enter);
    let grow = 4.0 * hover;
    let base_top = rect.top() + 4.0;
    let img = Rect::from_center_size(
        pos2(rect.center().x, base_top + side / 2.0 - grow),
        Vec2::splat(side + 2.0 * grow),
    );
    match cover {
        Some(tex) => {
            painter.image(tex.id(), img, full_uv(), Color32::WHITE.gamma_multiply(enter));
        }
        None => draw_placeholder(&painter, img, track),
    }
    if is_current {
        painter.rect_stroke(
            img.expand(2.0),
            CornerRadius::same(14),
            Stroke::new(2.0, pal.accent),
            StrokeKind::Outside,
        );
    }

    let title_color = if is_current { pal.accent } else { pal.text };
    let ty = base_top + side + 8.0;
    painter.text(
        pos2(rect.left() + 4.0, ty),
        Align2::LEFT_TOP,
        short(&track.title, 20),
        FontId::proportional(13.0),
        title_color,
    );
    let artist = if track.artist.is_empty() { "Unknown artist" } else { track.artist.as_str() };
    painter.text(
        pos2(rect.left() + 4.0, ty + 18.0),
        Align2::LEFT_TOP,
        short(artist, 24),
        FontId::proportional(11.5),
        pal.muted,
    );

    if resp.clicked() {
        actions.push(Action::Play(track.id.clone()));
    }
    resp.context_menu(|ui| track_menu(ui, track, playlists, actions));
}

/// Right-click menu shared by list rows and grid cards.
fn track_menu(ui: &mut egui::Ui, track: &Track, playlists: &[Playlist], actions: &mut Vec<Action>) {
    let id = track.id.clone();
    if ui.button("Play").clicked() {
        actions.push(Action::Play(id.clone()));
        ui.close();
    }
    if ui.button("Play next").clicked() {
        actions.push(Action::PlayNext(id.clone()));
        ui.close();
    }
    let fav_text = if track.settings.favorite { "Remove from favorites" } else { "Add to favorites" };
    if ui.button(fav_text).clicked() {
        actions.push(Action::ToggleFavorite(id.clone()));
        ui.close();
    }
    ui.menu_button("Rating", |ui| {
        for r in 0..=5u8 {
            let label = if r == 0 { "Unrated".to_string() } else { format!("{r} / 5") };
            if ui.selectable_label(track.settings.rating == r, label).clicked() {
                actions.push(Action::SetRating(id.clone(), r));
                ui.close();
            }
        }
    });
    if track.video.is_some() {
        let video_text = if track.settings.video { "Turn video off" } else { "Turn video on" };
        if ui.button(video_text).clicked() {
            actions.push(Action::ToggleVideoOf(id.clone()));
            ui.close();
        }
    }
    ui.menu_button("Playlists", |ui| {
        if playlists.is_empty() {
            ui.label("Create a playlist on the left first.");
        }
        for p in playlists {
            let has = p.ids.contains(&id);
            let text = if has { format!("Remove from {}", p.name) } else { format!("Add to {}", p.name) };
            if ui.button(text).clicked() {
                actions.push(if has {
                    Action::RemoveFromPlaylist(p.name.clone(), id.clone())
                } else {
                    Action::AddToPlaylist(p.name.clone(), id.clone())
                });
                ui.close();
            }
        }
    });
    ui.separator();
    if ui.button("Track info").clicked() {
        actions.push(Action::ShowInfo(id.clone()));
        ui.close();
    }
    if track.source.starts_with("http") && ui.button("Open source page").clicked() {
        actions.push(Action::OpenSource(track.source.clone()));
        ui.close();
    }
    if ui.button("Show file location").clicked() {
        actions.push(Action::Reveal(track.audio.clone()));
        ui.close();
    }
    ui.separator();
    if ui.button("Remove from library").clicked() {
        actions.push(Action::Remove(id));
        ui.close();
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_times() {
        assert_eq!(fmt_time(0.0), "0:00");
        assert_eq!(fmt_time(65.9), "1:05");
        assert_eq!(fmt_time(3723.0), "1:02:03");
        assert_eq!(fmt_time(f64::NAN), "0:00");
    }

    #[test]
    fn shortens_long_text() {
        assert_eq!(short("abc", 5), "abc");
        assert_eq!(short("abcdefgh", 3), "abc...");
    }
}
