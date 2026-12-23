//! Converts library tracks to MP3 files for sharing. Runs ffmpeg in the background,
//! one track at a time, and reports progress over a channel.

use crate::library::Track;
use anyhow::{bail, Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::thread;

pub enum Event {
    Progress {
        done: usize,
        total: usize,
        current: String,
    },
    Finished {
        dir: PathBuf,
        written: usize,
        failed: Vec<String>,
    },
}

/// Converts `tracks` into `dir`, one MP3 per track, with cover art when it exists.
pub fn spawn(tracks: Vec<Track>, dir: PathBuf, tx: Sender<Event>, ctx: egui::Context) {
    thread::spawn(move || {
        let total = tracks.len();
        let mut written = 0;
        let mut failed = Vec::new();
        let mut used: HashSet<String> = HashSet::new();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            failed.push(format!("could not create the export folder: {err}"));
        } else {
            for (done, track) in tracks.iter().enumerate() {
                let _ = tx.send(Event::Progress {
                    done,
                    total,
                    current: track.title.clone(),
                });
                ctx.request_repaint();
                let target = dir.join(format!("{}.mp3", unique_stem(&file_stem(track), &mut used)));
                match convert(track, &target) {
                    Ok(()) => written += 1,
                    Err(err) => failed.push(format!("{}: {err:#}", track.title)),
                }
            }
        }
        let _ = tx.send(Event::Finished { dir, written, failed });
        ctx.request_repaint();
    });
}

/// "Artist - Title", or just the title when the artist is unknown.
fn file_stem(track: &Track) -> String {
    let title = track.title.trim();
    let artist = track.artist.trim();
    if artist.is_empty() || artist == "Unknown artist" {
        safe_name(title)
    } else {
        safe_name(&format!("{artist} - {title}"))
    }
}

/// Appends " (2)", " (3)"... so two tracks with the same name don't overwrite each other.
fn unique_stem(stem: &str, used: &mut HashSet<String>) -> String {
    let mut candidate = stem.to_string();
    let mut n = 2;
    while used.contains(&candidate.to_lowercase()) {
        candidate = format!("{stem} ({n})");
        n += 1;
    }
    used.insert(candidate.to_lowercase());
    candidate
}

/// Makes text safe for file and folder names on Windows and elsewhere.
pub fn safe_name(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let trimmed: String = cleaned.trim().trim_matches('.').trim().chars().take(120).collect();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed
    }
}

/// Runs ffmpeg once: audio to MP3 (VBR, about 190 kbps), title and artist tags, cover art if present.
fn convert(track: &Track, target: &Path) -> Result<()> {
    let mut cmd = crate::tools::command("ffmpeg");
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"]).arg(&track.audio);
    match track.cover.as_ref().filter(|c| c.exists()) {
        Some(cover) => {
            cmd.arg("-i").arg(cover).args([
                "-map", "0:a", "-map", "1:v", "-c:v", "mjpeg", "-disposition:v", "attached_pic",
            ]);
        }
        None => {
            cmd.args(["-map", "0:a"]);
        }
    }
    cmd.args(["-c:a", "libmp3lame", "-q:a", "2", "-id3v2_version", "3"])
        .arg("-metadata")
        .arg(format!("title={}", track.title))
        .arg("-metadata")
        .arg(format!("artist={}", track.artist))
        .arg(target);
    let output = cmd
        .output()
        .context("could not run ffmpeg (is ffmpeg.exe next to RustPlayer?)")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg failed");
        bail!("{}", reason.trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_names_safe() {
        assert_eq!(safe_name("AC/DC: Live?"), "AC-DC- Live-");
        assert_eq!(safe_name("  ..  "), "Untitled");
        assert_eq!(safe_name("ぴーなた"), "ぴーなた");
    }

    #[test]
    fn numbers_repeated_names() {
        let mut used = HashSet::new();
        assert_eq!(unique_stem("Song", &mut used), "Song");
        assert_eq!(unique_stem("song", &mut used), "song (2)");
        assert_eq!(unique_stem("Song", &mut used), "Song (3)");
    }

    #[test]
    fn converts_audio_with_cover_to_mp3() {
        let dir = std::env::temp_dir().join(format!("rp-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("in.m4a");
        let cover = dir.join("cover.jpg");
        let made = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1", "-c:a", "aac"])
            .arg(&audio)
            .output();
        let made_cover = std::process::Command::new("ffmpeg")
            .args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=red:s=64x64", "-frames:v", "1"])
            .arg(&cover)
            .output();
        if made.map(|o| !o.status.success()).unwrap_or(true) || made_cover.map(|o| !o.status.success()).unwrap_or(true) {
            eprintln!("skipping: ffmpeg not available");
            return;
        }
        let track = Track {
            id: "t".into(),
            title: "Test Tone".into(),
            artist: "Tester".into(),
            duration_secs: 1.0,
            audio: audio.clone(),
            video: None,
            cover: Some(cover),
            source: "local".into(),
            added_at: 0,
            settings: Default::default(),
        };
        let target = dir.join("out.mp3");
        convert(&track, &target).expect("conversion should succeed");
        let bytes = std::fs::read(&target).unwrap();
        assert!(bytes.starts_with(b"ID3") || bytes.get(0..2) == Some(&[0xFF, 0xFB][..]) || bytes.get(0..2) == Some(&[0xFF, 0xF3][..]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
