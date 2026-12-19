//! The user interface, and the glue between UI, audio, video and downloads.
//!
//! UI code never mutates the library directly. Widgets push `Action`s into a
//! list, and the list is applied once the panels have been drawn. This keeps
//! borrowing simple and the state changes easy to follow.

use crate::audio::Engine;
use crate::downloader::{self, Event as DlEvent};
use crate::history::{self, HistoryItem, RawEntry};
use crate::library::{self, Library, RepeatMode, Track};
use crate::theme::{self, Palette, ThemeKind};
use crate::video::{self, VideoDecoder};
use egui::{
    pos2, vec2, Align, Align2, Button, Color32, ColorImage, CornerRadius, FontId, Id, Key, Label,
    Layout, Margin, Order, Rect, RichText, Sense, Shape, Stroke, TextEdit, TextureHandle,
    TextureOptions, UiBuilder, Vec2,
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
}

impl SortMode {
    pub const ALL: [SortMode; 5] = [
        SortMode::Recent,
        SortMode::Title,
        SortMode::Artist,
        SortMode::MostPlayed,
        SortMode::Longest,
    ];

    fn label(self) -> &'static str {
        match self {
            SortMode::Recent => "Recently added",
            SortMode::Title => "Title",
            SortMode::Artist => "Artist",
            SortMode::MostPlayed => "Most played",
            SortMode::Longest => "Longest",
        }
    }
}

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
}

struct ImportState {
    entries: Vec<RawEntry>,
    days_index: usize,
    music_only: bool,
    audio_only: bool,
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
}

pub struct App {
    lib: Library,
    engine: Engine,
    video: Option<VideoDecoder>,
    video_tex: Option<TextureHandle>,
    video_blocked: Option<String>,
    covers: HashMap<String, Option<TextureHandle>>,
    current: Option<String>,
    context: Vec<String>,
    shuffle_played: HashSet<String>,
    search: String,
    favorites_only: bool,
    url_input: String,
    downloads: Vec<Download>,
    running: usize,
    import: Option<ImportState>,
    next_job: u64,
    dl_tx: Sender<DlEvent>,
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
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);

        let mut app = Self {
            lib,
            engine: Engine::new(),
            video: None,
            video_tex: None,
            video_blocked: None,
            covers: HashMap::new(),
            current: None,
            context: Vec::new(),
            shuffle_played: HashSet::new(),
            search: String::new(),
            favorites_only: false,
            url_input: String::new(),
            downloads: Vec::new(),
            running: 0,
            import: None,
            next_job: 1,
            dl_tx,
            dl_rx,
            toasts: Vec::new(),
            applied_theme: Some(theme_kind),
            dirty: false,
            last_save: Instant::now(),
            last_resume_mark: Instant::now(),
            seek_preview: None,
            rng: seed | 1,
        };

        if !app.engine.has_output() {
            app.toast("No audio output device was found. Playback is unavailable.".into(), true);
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

    fn current_index(&self) -> Option<usize> {
        self.current.as_ref().and_then(|id| self.lib.find(id))
    }

    /// Indices of the tracks that pass the search and filter, in sort order.
    fn visible_indices(&self) -> Vec<usize> {
        let query = self.search.trim().to_lowercase();
        let tracks = &self.lib.tracks;
        let mut out: Vec<usize> = (0..tracks.len())
            .filter(|&i| {
                let t = &tracks[i];
                (!self.favorites_only || t.settings.favorite)
                    && (query.is_empty()
                        || t.title.to_lowercase().contains(&query)
                        || t.artist.to_lowercase().contains(&query))
            })
            .collect();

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
        let mut result = self.engine.load(
            &track.audio,
            track.settings.resume_secs,
            track.settings.speed,
            track.settings.volume,
        );
        // Older downloads may have a broken audio file. Rebuild it from the video once.
        if let (Err(_), Some(video)) = (&result, track.video.as_ref()) {
            self.toast(format!("Repairing audio for \"{}\"...", track.title), false);
            if downloader::repair_audio(video, &track.audio).is_ok() {
                result = self.engine.load(
                    &track.audio,
                    track.settings.resume_secs,
                    track.settings.speed,
                    track.settings.volume,
                );
            }
        }
        if let Err(err) = result {
            self.toast(format!("Could not play \"{}\": {err}", track.title), true);
            return false;
        }
        self.current = Some(id.to_string());
        self.video = None;
        self.video_tex = None;
        self.video_blocked = None;
        self.seek_preview = None;
        if autoplay {
            self.engine.play();
            self.lib.tracks[i].settings.plays += 1;
        }
        self.lib.prefs.last_track = Some(id.to_string());
        self.dirty = true;
        true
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
        // The video decoder restarts at the new position on the next frame.
        self.video = None;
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
        if !self.engine.is_playing() {
            return;
        }
        if self.engine.is_finished() {
            self.on_track_end();
            return;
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
        self.engine.set_volume(volume);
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
        let on = settings.video;
        self.dirty = true;
        if on {
            self.video_blocked = None;
        } else if self.current.as_deref() == Some(id) {
            self.video = None;
            self.video_tex = None;
        }
    }

    fn remove(&mut self, id: &str) {
        if self.current.as_deref() == Some(id) {
            self.engine.unload();
            self.current = None;
            self.video = None;
            self.video_tex = None;
        }
        self.lib.remove(id);
        self.covers.remove(id);
        self.context.retain(|c| c != id);
        self.dirty = true;
        self.toast("Removed from library".into(), false);
    }

    /// Creates the video decoder for the current track when it should be showing.
    fn sync_video(&mut self) {
        let Some(i) = self.current_index() else {
            self.drop_video();
            return;
        };
        let (wanted, id, path) = {
            let t = &self.lib.tracks[i];
            (t.settings.video, t.id.clone(), t.video.clone())
        };
        let Some(path) = path.filter(|_| wanted) else {
            self.drop_video();
            return;
        };
        if self.video.is_some() || self.video_blocked.as_deref() == Some(id.as_str()) {
            return;
        }
        match VideoDecoder::start(&path, self.engine.position()) {
            Ok(decoder) => self.video = Some(decoder),
            Err(err) => {
                self.video_blocked = Some(id);
                self.toast(err.to_string(), true);
            }
        }
    }

    fn drop_video(&mut self) {
        if self.video.is_some() || self.video_tex.is_some() {
            self.video = None;
            self.video_tex = None;
        }
    }

    /// Uploads the newest decoded frame that is due at the audio clock.
    fn pump_video(&mut self, ctx: &egui::Context) {
        let now = self.engine.position();
        let Some(decoder) = self.video.as_mut() else { return };
        let Some(frame) = decoder.frame_for(now) else { return };
        let image = ColorImage::from_rgba_unmultiplied([video::FRAME_W, video::FRAME_H], &frame.rgba);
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
        let job = self.next_job;
        self.next_job += 1;
        self.downloads.push(Download {
            job,
            label: url.clone(),
            url,
            audio_only: self.lib.prefs.audio_only_downloads,
            started: false,
            percent: None,
            status: "Queued".into(),
            error: None,
            done: false,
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
            });
            added += 1;
        }
        self.toast(format!("Queued {added} download(s)"), false);
    }

    /// Starts queued downloads, keeping at most MAX_PARALLEL running at once.
    fn pump_queue(&mut self, ctx: &egui::Context) {
        for d in self.downloads.iter_mut() {
            if self.running >= MAX_PARALLEL {
                break;
            }
            if d.started || d.done || d.error.is_some() {
                continue;
            }
            d.started = true;
            d.status = "Starting".into();
            self.running += 1;
            downloader::spawn(d.job, d.url.clone(), d.audio_only, self.dl_tx.clone(), ctx.clone());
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
                DlEvent::Failed { job, message } => {
                    self.running = self.running.saturating_sub(1);
                    if let Some(d) = self.downloads.iter_mut().find(|d| d.job == job) {
                        d.error = Some(message.clone());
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
            Action::TogglePlay => self.toggle_play(),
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
                if i.key_pressed(Key::F) {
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
                    let fill = if t.error { DANGER } else { pal.surface_hi };
                    let fg = if t.error { Color32::WHITE } else { pal.text };
                    egui::Frame::default()
                        .fill(fill)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&t.text).color(fg));
                        });
                    ui.add_space(6.0);
                }
            });
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn schedule_repaint(&self, ctx: &egui::Context) {
        if self.video.is_some() {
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
        egui::Panel::top("top").show(root, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Rust Player").size(20.0).strong().color(pal.accent));
                ui.add_space(14.0);
                ui.add(
                    TextEdit::singleline(&mut self.search)
                        .hint_text("Search title or artist")
                        .desired_width(240.0),
                );
                if ui.selectable_label(self.favorites_only, "Favorites only").clicked() {
                    self.favorites_only = !self.favorites_only;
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

    fn left_panel(&mut self, root: &mut egui::Ui, actions: &mut Vec<Action>, pal: Palette) {
        egui::Panel::left("left")
            .exact_size(300.0)
            .resizable(false)
            .show(root, |ui| {
                ui.add_space(8.0);
                ui.label(RichText::new("Add music").size(18.0).strong());
                ui.label(RichText::new("Paste a YouTube or YouTube Music link.").color(pal.muted));
                ui.add_space(4.0);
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
                    [ui.available_width(), 34.0],
                    Button::new(RichText::new("Download").strong().color(pal.accent_text))
                        .fill(pal.accent),
                );
                if download.clicked() || enter_pressed {
                    actions.push(Action::Download);
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Video downloads keep the picture and cover art. Drop audio files onto the window to import them.")
                        .small()
                        .color(pal.muted),
                );
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Downloads").strong().size(16.0));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Clear finished").clicked() {
                            actions.push(Action::ClearFinished);
                        }
                    });
                });
                egui::ScrollArea::vertical()
                    .id_salt("downloads")
                    .max_height(ui.available_height() - 60.0)
                    .show(ui, |ui| {
                        if self.downloads.is_empty() {
                            ui.label(RichText::new("No downloads yet.").color(pal.muted));
                        }
                        for d in &self.downloads {
                            let shown = if d.label.is_empty() { &d.url } else { &d.label };
                            ui.label(RichText::new(short(shown, 42)).small().color(pal.muted));
                            if let Some(err) = &d.error {
                                ui.label(RichText::new(err.as_str()).color(DANGER));
                            } else if d.done {
                                ui.label(RichText::new("Added to library").color(pal.accent));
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
                ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(format!(
                            "Data folder: {}",
                            library::data_dir().display()
                        ))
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

        egui::Panel::bottom("player").show(root, |ui| {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                let painter = ui.painter().clone();
                match (&cover, &current) {
                    (Some(tex), _) => {
                        painter.image(tex.id(), rect, full_uv(), Color32::WHITE);
                    }
                    (None, Some(track)) => draw_placeholder(&painter, rect, track),
                    (None, None) => {
                        painter.rect_filled(rect, CornerRadius::same(8), pal.surface);
                    }
                }
                ui.add_space(8.0);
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
                });
            });

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(fmt_time(position)).monospace().color(pal.muted));
                let width = (ui.available_width() - 64.0).max(120.0);
                ui.spacing_mut().slider_width = width;
                let mut pos = position;
                let max = duration.max(1.0);
                let resp = ui.add_enabled(
                    has_track && duration > 0.0,
                    egui::Slider::new(&mut pos, 0.0..=max).show_value(false),
                );
                if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
                    actions.push(Action::SeekTo(pos));
                    self.seek_preview = None;
                } else if resp.dragged() {
                    self.seek_preview = Some(pos);
                }
                ui.label(RichText::new(fmt_time(duration)).monospace().color(pal.muted));
            });
            ui.add_space(6.0);
            let _ = playing;
        });
    }

    fn central_panel(&self, root: &mut egui::Ui, visible: &[usize], actions: &mut Vec<Action>, pal: Palette) {
        egui::CentralPanel::default().show(root, |ui| {
            if self.video.is_some() {
                if let Some(tex) = &self.video_tex {
                    let avail = ui.available_width();
                    let w = (avail.min(480.0 * 16.0 / 9.0 * 0.9)).min(avail);
                    let h = w * 9.0 / 16.0;
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Image::new(egui::load::SizedTexture::new(tex.id(), vec2(w, h)))
                                .corner_radius(CornerRadius::same(14)),
                        );
                    });
                    ui.add_space(8.0);
                }
            }

            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} tracks", visible.len())).color(pal.muted));
                if self.favorites_only {
                    ui.label(RichText::new("Favorites only").color(pal.accent));
                }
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
                ui.label(RichText::new("No tracks match your search or filter.").color(pal.muted));
                return;
            }

            let current = self.current.as_deref();
            let playing = self.engine.is_playing();
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, ROW_H, visible.len(), |ui, range| {
                    for row in range {
                        let track = &self.lib.tracks[visible[row]];
                        let is_current = current == Some(track.id.as_str());
                        let cover = self.covers.get(&track.id).and_then(|c| c.as_ref());
                        draw_row(ui, track, is_current, is_current && playing, cover, pal, actions);
                    }
                });
        });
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
        self.pump_queue(ctx);
        self.handle_dropped_files(ctx);
        self.playback_tick();
        self.sync_video();
        self.pump_video(ctx);

        let visible = self.visible_indices();
        self.ensure_covers(ctx, &visible);

        let mut actions = Vec::new();
        self.collect_keys(ctx, &mut actions);
        self.top_bar(root, &mut actions, pal);
        self.left_panel(root, &mut actions, pal);
        self.bottom_bar(root, &mut actions, pal);
        self.central_panel(root, &visible, &mut actions, pal);
        self.show_toasts(ctx, pal);
        self.show_import(ctx);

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

/// One library row: cover, title, artist, and badges. Clicking plays it.
fn draw_row(
    ui: &mut egui::Ui,
    track: &Track,
    is_current: bool,
    is_playing: bool,
    cover: Option<&TextureHandle>,
    pal: Palette,
    actions: &mut Vec<Action>,
) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("hover"), resp.hovered(), 0.14);
    let painter = ui.painter().clone();

    let fill = if is_current {
        pal.accent.gamma_multiply(0.22)
    } else {
        pal.surface_hi.gamma_multiply(hover)
    };
    painter.rect_filled(rect.shrink2(vec2(2.0, 3.0)), CornerRadius::same(12), fill);

    let cover_rect = Rect::from_min_size(
        rect.min + vec2(12.0, (ROW_H - 44.0) / 2.0),
        Vec2::splat(44.0),
    );
    match cover {
        Some(tex) => {
            painter.image(tex.id(), cover_rect, full_uv(), Color32::WHITE);
        }
        None => draw_placeholder(&painter, cover_rect, track),
    }
    if is_current && is_playing {
        painter.rect_filled(
            Rect::from_min_size(rect.min + vec2(3.0, 16.0), vec2(4.0, ROW_H - 32.0)),
            CornerRadius::same(2),
            pal.accent,
        );
    }

    let text_rect = Rect::from_min_max(
        pos2(cover_rect.right() + 12.0, rect.top() + 6.0),
        pos2(rect.right() - 230.0, rect.bottom() - 6.0),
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
    if track.video.is_some() && track.settings.video {
        x = pill(&painter, x, cy, "VIDEO", pal.surface, pal.text);
    }
    if (track.settings.speed - 1.0).abs() > 0.001 {
        let _ = pill(&painter, x, cy, &format!("{}x", track.settings.speed), pal.surface, pal.text);
    }

    if resp.clicked() {
        actions.push(Action::Play(track.id.clone()));
    }
    resp.context_menu(|ui| {
        if ui.button("Play").clicked() {
            actions.push(Action::Play(track.id.clone()));
            ui.close();
        }
        let fav_text = if track.settings.favorite {
            "Remove from favorites"
        } else {
            "Add to favorites"
        };
        if ui.button(fav_text).clicked() {
            actions.push(Action::ToggleFavorite(track.id.clone()));
            ui.close();
        }
        if track.video.is_some() {
            let video_text = if track.settings.video { "Turn video off" } else { "Turn video on" };
            if ui.button(video_text).clicked() {
                actions.push(Action::ToggleVideoOf(track.id.clone()));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Remove from library").clicked() {
            actions.push(Action::Remove(track.id.clone()));
            ui.close();
        }
    });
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
