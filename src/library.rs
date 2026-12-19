//! Library model and persistence.
//!
//! Everything the player remembers lives in one JSON file under the user's
//! data directory: the track list, per-track settings (speed, volume, video
//! on/off, favourites, resume position) and global preferences.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Playback parameters that are remembered for each individual track.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct TrackSettings {
    pub speed: f32,
    pub volume: f32,
    pub video: bool,
    pub favorite: bool,
    pub resume_secs: f64,
    pub plays: u32,
    /// Star rating, 0 (unrated) to 5.
    pub rating: u8,
    /// Unix seconds of the last time the track was played.
    pub last_played: u64,
}

impl Default for TrackSettings {
    fn default() -> Self {
        Self {
            speed: 1.0,
            volume: 1.0,
            video: true,
            favorite: false,
            resume_secs: 0.0,
            plays: 0,
            rating: 0,
            last_played: 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Track {
    /// YouTube video id, or `local-<hash>` for files imported from disk.
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_secs: f64,
    /// Decodable audio file used for playback.
    pub audio: PathBuf,
    /// Optional video file (only for downloaded YouTube videos).
    pub video: Option<PathBuf>,
    /// Optional cover image (YouTube thumbnail).
    pub cover: Option<PathBuf>,
    /// Original URL, or "local" for imported files.
    pub source: String,
    pub added_at: u64,
    pub settings: TrackSettings,
}

impl Default for Track {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: String::new(),
            artist: String::new(),
            duration_secs: 0.0,
            audio: PathBuf::new(),
            video: None,
            cover: None,
            source: String::from("local"),
            added_at: now_secs(),
            settings: TrackSettings::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Copy)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Prefs {
    pub theme: crate::theme::ThemeKind,
    pub last_track: Option<String>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub sort: crate::app::SortMode,
    pub audio_only_downloads: bool,
    pub muted: bool,
    pub grid: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: crate::theme::ThemeKind::Midnight,
            muted: false,
            grid: false,
            last_track: None,
            shuffle: false,
            repeat: RepeatMode::All,
            sort: crate::app::SortMode::Recent,
            audio_only_downloads: false,
        }
    }
}

/// A user-made list of tracks, referenced by track id.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Playlist {
    pub name: String,
    pub ids: Vec<String>,
}

#[derive(Serialize, Deserialize, Default, Debug)]
#[serde(default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub prefs: Prefs,
    pub playlists: Vec<Playlist>,
}

impl Library {
    pub fn find(&self, id: &str) -> Option<usize> {
        self.tracks.iter().position(|t| t.id == id)
    }

    /// Inserts a track, or replaces the existing entry with the same id while
    /// keeping the settings the user already tuned.
    pub fn upsert(&mut self, mut track: Track) {
        match self.find(&track.id) {
            Some(i) => {
                track.settings = self.tracks[i].settings.clone();
                track.added_at = self.tracks[i].added_at;
                self.tracks[i] = track;
            }
            None => self.tracks.push(track),
        }
    }

    pub fn remove(&mut self, id: &str) {
        if let Some(i) = self.find(id) {
            let track = self.tracks.remove(i);
            // Only delete media that lives inside our own data directory.
            if let Some(dir) = track.audio.parent() {
                if dir.starts_with(media_dir()) {
                    let _ = fs::remove_dir_all(dir);
                }
            }
        }
    }
}

pub fn data_dir() -> PathBuf {
    crate::tools::data_root()
}

pub fn media_dir() -> PathBuf {
    data_dir().join("media")
}

fn library_path() -> PathBuf {
    data_dir().join("library.json")
}

/// Loads the library. A corrupt file is moved aside (never silently lost).
pub fn load() -> Library {
    let path = library_path();
    let Ok(text) = fs::read_to_string(&path) else {
        return Library::default();
    };
    match serde_json::from_str::<Library>(&text) {
        Ok(lib) => lib,
        Err(err) => {
            eprintln!("library.json is unreadable ({err}); keeping a backup");
            let _ = fs::rename(&path, path.with_extension("broken.json"));
            Library::default()
        }
    }
}

/// Saves atomically: write a temp file, then rename over the real one.
pub fn save(lib: &Library) -> Result<()> {
    let path = library_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).context("creating data directory")?;
    }
    let tmp = path.with_extension("json.tmp");
    let json = serde_json::to_string_pretty(lib)?;
    fs::write(&tmp, json).context("writing library")?;
    fs::rename(&tmp, &path).context("replacing library")?;
    Ok(())
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Stable id for a local file, derived from its absolute path.
pub fn local_id(path: &Path) -> String {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    format!("local-{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str) -> Track {
        Track {
            id: id.into(),
            title: format!("title {id}"),
            ..Default::default()
        }
    }

    #[test]
    fn upsert_keeps_existing_settings() {
        let mut lib = Library::default();
        lib.upsert(track("a"));
        lib.tracks[0].settings.speed = 1.25;
        lib.tracks[0].settings.video = false;
        lib.upsert(track("a"));
        assert_eq!(lib.tracks.len(), 1);
        assert_eq!(lib.tracks[0].settings.speed, 1.25);
        assert!(!lib.tracks[0].settings.video);
    }

    #[test]
    fn settings_default_when_missing_from_file() {
        let json = r#"{"tracks":[{"id":"x","title":"t","audio":"a.m4a"}]}"#;
        let lib: Library = serde_json::from_str(json).unwrap();
        assert_eq!(lib.tracks[0].settings.speed, 1.0);
        assert!(lib.tracks[0].settings.video);
    }

    #[test]
    fn local_ids_are_stable() {
        let p = Path::new("/music/a.mp3");
        assert_eq!(local_id(p), local_id(p));
        assert!(local_id(p).starts_with("local-"));
    }
}
