//! Video playback through an ffmpeg child process.
//!
//! ffmpeg decodes the video into fixed-size RGBA frames written to a pipe.
//! A background thread reads them into a small bounded channel (so memory
//! stays flat and decoding never runs far ahead of the picture). The UI then
//! shows the frame whose timestamp matches the audio clock.

use anyhow::{anyhow, Result};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::thread;

pub const FRAME_W: usize = 480;
pub const FRAME_H: usize = 270;
const FPS: u32 = 30;

pub struct Frame {
    /// Media time in seconds at which this frame should be shown.
    pub pts: f64,
    pub rgba: Vec<u8>,
}

pub struct VideoDecoder {
    child: Child,
    rx: Receiver<Frame>,
    pending: Option<Frame>,
}

impl VideoDecoder {
    pub fn start(path: &Path, start: f64) -> Result<Self> {
        let filter = format!(
            "fps={FPS},scale={FRAME_W}:{FRAME_H}:force_original_aspect_ratio=decrease,\
             pad={FRAME_W}:{FRAME_H}:(ow-iw)/2:(oh-ih)/2:color=black"
        );
        let mut child = crate::tools::command("ffmpeg")
            .args(["-v", "error", "-ss"])
            .arg(format!("{start:.3}"))
            .arg("-i")
            .arg(path)
            .args(["-an", "-vf", &filter, "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| anyhow!("ffmpeg is needed for video playback ({e})"))?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("ffmpeg produced no output pipe"))?;
        let (tx, rx) = sync_channel::<Frame>(8);

        thread::spawn(move || {
            let frame_bytes = FRAME_W * FRAME_H * 4;
            let mut index: u64 = 0;
            loop {
                let mut rgba = vec![0u8; frame_bytes];
                if stdout.read_exact(&mut rgba).is_err() {
                    break; // end of stream, or the child was killed
                }
                let pts = start + index as f64 / f64::from(FPS);
                index += 1;
                if tx.send(Frame { pts, rgba }).is_err() {
                    break; // the decoder was dropped
                }
            }
        });

        Ok(Self {
            child,
            rx,
            pending: None,
        })
    }

    /// Returns the newest frame that should be on screen at media time `now`.
    pub fn frame_for(&mut self, now: f64) -> Option<Frame> {
        let mut shown = None;
        loop {
            let frame = match self.pending.take() {
                Some(frame) => frame,
                None => match self.rx.try_recv() {
                    Ok(frame) => frame,
                    Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
                },
            };
            if frame.pts <= now {
                shown = Some(frame);
            } else {
                self.pending = Some(frame);
                break;
            }
        }
        shown
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Decodes a generated 2 second clip and checks frame count and timing.
    #[test]
    fn decodes_frames_with_increasing_timestamps() {
        let dir = std::env::temp_dir().join("rustplayer-video-test");
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        let status = crate::tools::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=640x360:rate=25", "-t", "2", "-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status();
        let Ok(status) = status else {
            eprintln!("ffmpeg not available; skipping");
            return;
        };
        assert!(status.success());

        let decoder = VideoDecoder::start(&clip, 0.0).unwrap();
        let mut frames = 0usize;
        let mut last_pts = -1.0f64;
        let deadline = Instant::now() + Duration::from_secs(20);
        // Ask for every frame by moving "now" far forward.
        while Instant::now() < deadline {
            match decoder.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(frame) => {
                    assert_eq!(frame.rgba.len(), FRAME_W * FRAME_H * 4);
                    assert!(frame.pts > last_pts);
                    last_pts = frame.pts;
                    frames += 1;
                }
                Err(_) => break,
            }
        }
        assert!((55..=65).contains(&frames), "expected about 60 frames, got {frames}");
        assert!(last_pts > 1.8 && last_pts < 2.1, "last pts was {last_pts}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_for_returns_only_due_frames() {
        let (tx, rx) = sync_channel::<Frame>(8);
        for i in 0..3 {
            tx.send(Frame { pts: i as f64 * 0.1, rgba: vec![0; 4] }).unwrap();
        }
        let mut dec = VideoDecoder {
            child: std::process::Command::new("true").spawn().unwrap(),
            rx,
            pending: None,
        };
        // At t=0.15 frames 0 and 1 are due; the newest due one is frame 1.
        let shown = dec.frame_for(0.15).unwrap();
        assert!((shown.pts - 0.1).abs() < 1e-9);
        // Frame 2 (t=0.2) is not due yet at t=0.15.
        assert!(dec.frame_for(0.15).is_none());
        assert!((dec.frame_for(0.25).unwrap().pts - 0.2).abs() < 1e-9);
    }
}
