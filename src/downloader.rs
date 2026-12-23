//! Downloads YouTube (and YouTube Music) tracks and imports local audio files.
//!
//! Downloads are delegated to yt-dlp (the maintained tool for this job) and
//! ffmpeg (used by yt-dlp for merging, and by us to pull out the audio).
//! Each download runs on its own thread and reports progress over a channel.

use crate::library::{local_id, media_dir, now_secs, Track, TrackSettings};
use anyhow::{anyhow, bail, Context, Result};
use rodio::{Decoder, Source};
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

/// How many times a download is tried when YouTube refuses it.
const MAX_ATTEMPTS: u32 = 3;

pub enum Event {
    Progress {
        job: u64,
        percent: Option<f32>,
        text: String,
    },
    Finished {
        job: u64,
        track: Track,
    },
    Failed {
        job: u64,
        message: String,
    },
    /// A playlist was read: its title and its videos as (video id, title), in order.
    PlaylistReady {
        job: u64,
        name: String,
        items: Vec<(String, String)>,
    },
    PlaylistFailed {
        job: u64,
        message: String,
    },
    /// A short message for the user, such as the result of updating yt-dlp.
    Notice {
        text: String,
        error: bool,
    },
}

type Report<'a> = &'a (dyn Fn(Option<f32>, String) + Sync);

/// Starts a download in the background.
pub fn spawn(job: u64, url: String, audio_only: bool, tx: Sender<Event>, ctx: egui::Context) {
    thread::spawn(move || {
        let report = |percent: Option<f32>, text: String| {
            let _ = tx.send(Event::Progress { job, percent, text });
            ctx.request_repaint();
        };
        let event = {
            let mut attempt = 1;
            loop {
                match run(&url, audio_only, &report) {
                    Ok(track) => break Event::Finished { job, track },
                    Err(err) => {
                        let message = format!("{err:#}");
                        if attempt < MAX_ATTEMPTS && is_refused(&message) {
                            // YouTube refused the request; back off and try again.
                            let wait = 10 * u64::from(attempt);
                            report(None, format!("YouTube refused, retrying in {wait}s ({attempt}/{MAX_ATTEMPTS})"));
                            thread::sleep(Duration::from_secs(wait));
                            attempt += 1;
                        } else {
                            break Event::Failed { job, message };
                        }
                    }
                }
            }
        };
        let _ = tx.send(event);
        ctx.request_repaint();
    });
}

fn run(url: &str, audio_only: bool, report: Report) -> Result<Track> {
    report(None, "Reading video details".into());
    let info = fetch_info(url)?;

    let id = info["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Could not find a video id in the response"))?;
    let id = sanitize(id);
    let title = info["title"].as_str().unwrap_or("Untitled").to_string();
    let artist = info["channel"]
        .as_str()
        .or_else(|| info["uploader"].as_str())
        .unwrap_or("Unknown artist")
        .to_string();
    let duration = info["duration"].as_f64().unwrap_or(0.0);

    let dir = media_dir().join(&id);
    fs::create_dir_all(&dir).context("creating media folder")?;

    let template = dir.join("media.%(ext)s");
    let mut args: Vec<String> = vec![
        "--no-playlist".into(),
        "--newline".into(),
        "--no-warnings".into(),
        "--no-colors".into(),
        // Pace requests and retry pieces, so a long playlist looks less like a bot.
        "--sleep-requests".into(),
        "1".into(),
        "--retries".into(),
        "5".into(),
        "--fragment-retries".into(),
        "5".into(),
        "--write-thumbnail".into(),
        "--convert-thumbnails".into(),
        "jpg".into(),
        "-o".into(),
        template.to_string_lossy().into_owned(),
    ];
    if audio_only {
        args.extend(["-f", "ba/b", "-x", "--audio-format", "m4a"].map(String::from));
    } else {
        // 720p keeps files small and playback light; audio is merged in.
        args.extend(
            [
                "-f",
                "bv*[height<=720]+ba/b[height<=720]/b",
                "--merge-output-format",
                "mp4",
            ]
            .map(String::from),
        );
    }
    args.push(url.to_string());

    download(&args, report)?;

    let (audio, video) = if audio_only {
        let audio = find_media(&dir, &["m4a", "mp3", "opus", "ogg", "webm", "aac", "wav", "flac"])
            .ok_or_else(|| anyhow!("The download finished but no audio file was produced"))?;
        (audio, None)
    } else {
        let video = find_media(&dir, &["mp4", "mkv", "webm"])
            .ok_or_else(|| anyhow!("The download finished but no video file was produced"))?;
        report(None, "Extracting audio".into());
        let audio = dir.join("audio.m4a");
        extract_audio(&video, &audio)?;
        (audio, Some(video))
    };

    let cover = find_media(&dir, &["jpg", "jpeg", "png", "webp"]);

    Ok(Track {
        id,
        title,
        artist,
        duration_secs: duration,
        audio,
        video,
        cover,
        source: url.to_string(),
        added_at: now_secs(),
        settings: TrackSettings::default(),
    })
}

/// True when YouTube refused the request (rate limit or forbidden), which a retry can fix.
fn is_refused(message: &str) -> bool {
    message.contains("403") || message.contains("429") || message.contains("Too Many Requests")
}

/// Runs `yt-dlp -U` in the background and reports the result as a notice.
pub fn spawn_update(tx: Sender<Event>, ctx: egui::Context) {
    thread::spawn(move || {
        let event = match crate::tools::command("yt-dlp").arg("-U").output() {
            Ok(output) => {
                let text = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .chain(String::from_utf8_lossy(&output.stderr).lines().collect::<Vec<_>>())
                    .filter(|l| !l.trim().is_empty())
                    .last()
                    .unwrap_or("yt-dlp update finished")
                    .trim()
                    .to_string();
                Event::Notice { text, error: !output.status.success() }
            }
            Err(err) => Event::Notice {
                text: format!("Could not run yt-dlp: {err}"),
                error: true,
            },
        };
        let _ = tx.send(event);
        ctx.request_repaint();
    });
}

/// Reads a playlist in the background; nothing is downloaded here.
pub fn spawn_playlist(job: u64, url: String, tx: Sender<Event>, ctx: egui::Context) {
    thread::spawn(move || {
        let event = match list_playlist(&url) {
            Ok((name, items)) => Event::PlaylistReady { job, name, items },
            Err(err) => Event::PlaylistFailed {
                job,
                message: format!("{err:#}"),
            },
        };
        let _ = tx.send(event);
        ctx.request_repaint();
    });
}

/// Lists a playlist's title and videos as (video id, title), in playlist order.
pub fn list_playlist(url: &str) -> Result<(String, Vec<(String, String)>)> {
    let output = crate::tools::command("yt-dlp")
        .args(["--flat-playlist", "--yes-playlist", "--no-warnings", "--dump-single-json", url])
        .output()
        .map_err(spawn_error)?;
    ensure_success(&output, "Could not read this playlist")?;
    let json: Value = serde_json::from_slice(&output.stdout).context("unexpected response from yt-dlp")?;
    let (name, items) = parse_playlist(&json);
    if items.is_empty() {
        bail!("This playlist has no videos, or it is private");
    }
    Ok((name, items))
}

/// Pulls the title and (id, title) entries out of yt-dlp's playlist JSON.
fn parse_playlist(json: &Value) -> (String, Vec<(String, String)>) {
    let name = json
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Playlist")
        .to_string();
    let items = json
        .get("entries")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let id = entry.get("id")?.as_str()?.to_string();
                    let title = entry
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    Some((id, title))
                })
                .collect()
        })
        .unwrap_or_default();
    (name, items)
}

#[cfg(test)]
mod playlist_tests {
    use super::*;

    #[test]
    fn reads_playlist_title_and_entries_in_order() {
        let json: Value = serde_json::json!({
            "title": "Night Drive",
            "entries": [
                {"id": "aaa111", "title": "First"},
                {"id": "bbb222", "title": "Second"},
                {"title": "No id, skipped"}
            ]
        });
        let (name, items) = parse_playlist(&json);
        assert_eq!(name, "Night Drive");
        assert_eq!(
            items,
            vec![
                ("aaa111".to_string(), "First".to_string()),
                ("bbb222".to_string(), "Second".to_string())
            ]
        );
    }

    #[test]
    fn empty_playlist_gives_no_items() {
        let (name, items) = parse_playlist(&serde_json::json!({}));
        assert_eq!(name, "Playlist");
        assert!(items.is_empty());
    }
}

/// Reads metadata without downloading anything.
fn fetch_info(url: &str) -> Result<Value> {
    let output = crate::tools::command("yt-dlp")
        .args(["--no-playlist", "--no-warnings", "--dump-single-json", url])
        .output()
        .map_err(spawn_error)?;
    ensure_success(&output, "Could not read this link")?;
    serde_json::from_slice(&output.stdout).context("unexpected response from yt-dlp")
}

/// Runs yt-dlp, streaming its progress lines to `report`.
fn download(args: &[String], report: Report) -> Result<()> {
    let mut child = crate::tools::command("yt-dlp")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;

    let stdout = child.stdout.take().context("no stdout from yt-dlp")?;
    let stderr = child.stderr.take().context("no stderr from yt-dlp")?;
    let errors: Mutex<Vec<String>> = Mutex::new(Vec::new());

    thread::scope(|scope| {
        scope.spawn(|| pump(stderr, report, &errors));
        pump(stdout, report, &errors);
    });

    let status = child.wait()?;
    if !status.success() {
        let last = errors
            .lock()
            .ok()
            .and_then(|e| e.last().cloned())
            .unwrap_or_else(|| "yt-dlp exited with an error".into());
        bail!("{}", last.trim_start_matches("ERROR: "));
    }
    Ok(())
}

fn pump(reader: impl Read, report: Report, errors: &Mutex<Vec<String>>) {
    for line in BufReader::new(reader).lines().map_while(Result::ok) {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.contains("ERROR:") {
            if let Ok(mut list) = errors.lock() {
                list.push(line.to_string());
            }
            continue;
        }
        if let Some(percent) = parse_percent(line) {
            report(Some(percent), "Downloading".into());
        } else if let Some(text) = stage_text(line) {
            report(None, text.into());
        }
    }
}

/// Parses lines such as `[download]  45.3% of 10.00MiB at 1.2MiB/s ETA 00:05`.
fn parse_percent(line: &str) -> Option<f32> {
    if !line.starts_with("[download]") {
        return None;
    }
    line.split_whitespace()
        .find(|tok| tok.ends_with('%'))
        .and_then(|tok| tok.trim_end_matches('%').parse::<f32>().ok())
        .map(|p| p.clamp(0.0, 100.0))
}

fn stage_text(line: &str) -> Option<&'static str> {
    if line.starts_with("[Merger]") {
        Some("Merging audio and video")
    } else if line.starts_with("[ExtractAudio]") {
        Some("Converting audio")
    } else if line.starts_with("[ThumbnailsConvertor]") || line.starts_with("[EmbedThumbnail]") {
        Some("Preparing cover art")
    } else if line.starts_with("[youtube") {
        Some("Contacting YouTube")
    } else {
        None
    }
}

/// Extracts the audio track from a downloaded video as AAC in an MP4 container.
///
/// The audio is always re-encoded (rather than copied) so the output format is
/// predictable, and the result is checked with the same decoder used for playback.
fn extract_audio(video: &Path, audio: &Path) -> Result<()> {
    let _ = fs::remove_file(audio);
    let status = crate::tools::command("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(video)
        .args(["-vn", "-c:a", "aac", "-b:a", "256k", "-ac", "2", "-ar", "44100", "-movflags", "+faststart"])
        .arg(audio)
        .status()
        .map_err(spawn_error)?;
    if !status.success() || !audio.exists() {
        bail!("ffmpeg could not extract the audio track");
    }
    let check = File::open(audio).context("opening extracted audio")?;
    Decoder::new(BufReader::new(check))
        .map_err(|e| anyhow!("the extracted audio could not be read ({e})"))?;
    Ok(())
}

/// Finds `media.<ext>` in a folder for the first matching extension.
fn find_media(dir: &Path, exts: &[&str]) -> Option<PathBuf> {
    exts.iter().find_map(|ext| {
        let candidate = dir.join(format!("media.{ext}"));
        candidate.exists().then_some(candidate)
    })
}

/// Imports a local audio file in place (nothing is copied).
pub fn import_local(path: &Path) -> Result<Track> {
    let file = File::open(path).context("opening file")?;
    let decoder = Decoder::new(BufReader::new(file))
        .map_err(|e| anyhow!("not a playable audio file ({e})"))?;
    let duration = decoder.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled".into());
    Ok(Track {
        id: local_id(path),
        title,
        artist: "Local file".into(),
        duration_secs: duration,
        audio: path.to_path_buf(),
        video: None,
        cover: None,
        source: "local".into(),
        added_at: now_secs(),
        settings: TrackSettings::default(),
    })
}

/// Makes a value safe to use as a folder name.
/// Makes a YouTube id safe to use as a folder name and library id.
pub fn sanitize(value: &str) -> String {
    value
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect()
}

fn spawn_error(err: std::io::Error) -> anyhow::Error {
    if err.kind() == std::io::ErrorKind::NotFound {
        anyhow!(
            "yt-dlp or ffmpeg was not found. Install yt-dlp (https://github.com/yt-dlp/yt-dlp) \
             and ffmpeg, and make sure both are on your PATH"
        )
    } else {
        anyhow!("could not start a helper program: {err}")
    }
}

fn ensure_success(output: &Output, context: &str) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr
        .lines()
        .rev()
        .find(|l| l.contains("ERROR:"))
        .unwrap_or("unknown error")
        .trim_start_matches("ERROR: ");
    bail!("{context}: {reason}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_only_refusals() {
        assert!(is_refused("unable to download video data: HTTP Error 403: Forbidden"));
        assert!(is_refused("HTTP Error 429: Too Many Requests"));
        assert!(!is_refused("Video unavailable"));
    }

    #[test]
    fn parses_yt_dlp_progress_lines() {
        let line = "[download]  45.3% of 10.00MiB at 1.2MiB/s ETA 00:05";
        assert_eq!(parse_percent(line), Some(45.3));
        assert_eq!(parse_percent("[download] 100% of 3.00MiB"), Some(100.0));
        assert_eq!(parse_percent("[Merger] Merging formats"), None);
        assert_eq!(parse_percent("random text 50%"), None);
    }

    #[test]
    fn maps_stage_lines() {
        assert_eq!(stage_text("[Merger] Merging formats into x.mp4"), Some("Merging audio and video"));
        assert_eq!(stage_text("[ExtractAudio] Destination: x.m4a"), Some("Converting audio"));
        assert_eq!(stage_text("[info] something"), None);
    }

    #[test]
    fn sanitizes_ids_for_folder_names() {
        assert_eq!(sanitize("abc-_123"), "abc-_123");
        assert_eq!(sanitize("../evil id"), "___evil_id");
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;

    /// Generates real AAC (m4a) and MP3 files with ffmpeg and imports them.
    #[test]
    fn imports_generated_audio_with_duration() {
        let dir = std::env::temp_dir().join("rustplayer-import-test");
        fs::create_dir_all(&dir).unwrap();
        for (name, codec) in [("tone.m4a", "aac"), ("tone.mp3", "libmp3lame")] {
            let path = dir.join(name);
            let status = crate::tools::command("ffmpeg")
                .args(["-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:a", codec])
                .arg(&path)
                .status();
            let Ok(status) = status else {
                eprintln!("ffmpeg not available; skipping");
                return;
            };
            assert!(status.success());
            let track = import_local(&path).expect("should decode");
            assert_eq!(track.title, "tone");
            assert!((track.duration_secs - 3.0).abs() < 0.2, "duration {}", track.duration_secs);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}




