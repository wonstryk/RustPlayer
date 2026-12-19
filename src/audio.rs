//! Audio playback built on rodio.
//!
//! The engine keeps its own playback clock (media position = base + elapsed
//! wall time * speed). This makes the position independent of rodio's
//! internal counters and gives the video decoder a stable time base to sync to.

use anyhow::{anyhow, Result};
use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Player, Source};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::{Duration, Instant};

pub struct Engine {
    stream: Option<MixerDeviceSink>,
    player: Option<Player>,
    base: f64,
    started: Option<Instant>,
    speed: f32,
    duration: f64,
}

impl Engine {
    pub fn new() -> Self {
        let stream = match DeviceSinkBuilder::open_default_sink() {
            Ok(stream) => Some(stream),
            Err(err) => {
                eprintln!("no audio output: {err}");
                None
            }
        };
        Self {
            stream,
            player: None,
            base: 0.0,
            started: None,
            speed: 1.0,
            duration: 0.0,
        }
    }

    pub fn has_output(&self) -> bool {
        self.stream.is_some()
    }

    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// Loads a file paused at `start` seconds, with the given speed and volume.
    pub fn load(&mut self, path: &Path, start: f64, speed: f32, volume: f32) -> Result<()> {
        let stream = self
            .stream
            .as_ref()
            .ok_or_else(|| anyhow!("No audio output device is available"))?;
        let file = File::open(path).map_err(|e| anyhow!("Cannot open file: {e}"))?;
        let decoder = Decoder::new(BufReader::new(file))
            .map_err(|e| anyhow!("Cannot decode audio: {e}"))?;

        let duration = decoder.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
        // A track that was saved at its very end should start over.
        let start = if duration > 0.0 && start >= duration - 1.0 {
            0.0
        } else {
            start.max(0.0)
        };

        let player = Player::connect_new(stream.mixer());
        player.set_speed(speed);
        player.set_volume(volume);
        player.append(decoder);
        if start > 0.0 {
            let _ = player.try_seek(Duration::from_secs_f64(start));
        }
        player.pause();

        // Dropping the old player stops its audio.
        self.player = Some(player);
        self.duration = duration;
        self.base = start;
        self.started = None;
        self.speed = speed;
        Ok(())
    }

    pub fn unload(&mut self) {
        self.player = None;
        self.base = 0.0;
        self.started = None;
        self.duration = 0.0;
    }

    pub fn play(&mut self) {
        if let Some(player) = &self.player {
            player.play();
            if self.started.is_none() {
                self.started = Some(Instant::now());
            }
        }
    }

    pub fn pause(&mut self) {
        if let Some(player) = &self.player {
            player.pause();
        }
        if self.started.is_some() {
            self.base = self.position();
            self.started = None;
        }
    }

    pub fn is_playing(&self) -> bool {
        self.started.is_some()
    }

    /// Current media position in seconds, honouring the playback speed.
    pub fn position(&self) -> f64 {
        let pos = match self.started {
            Some(t) => self.base + t.elapsed().as_secs_f64() * f64::from(self.speed),
            None => self.base,
        };
        if self.duration > 0.0 {
            pos.min(self.duration)
        } else {
            pos
        }
    }

    pub fn seek(&mut self, to: f64) -> Result<()> {
        let to = if self.duration > 0.0 {
            to.clamp(0.0, self.duration)
        } else {
            to.max(0.0)
        };
        if let Some(player) = &self.player {
            player
                .try_seek(Duration::from_secs_f64(to))
                .map_err(|e| anyhow!("Seeking failed: {e}"))?;
        }
        self.base = to;
        if self.started.is_some() {
            self.started = Some(Instant::now());
        }
        Ok(())
    }

    pub fn set_speed(&mut self, speed: f32) {
        // Rebase the clock first so the position stays continuous.
        let pos = self.position();
        self.base = pos;
        if self.started.is_some() {
            self.started = Some(Instant::now());
        }
        self.speed = speed;
        if let Some(player) = &self.player {
            player.set_speed(speed);
        }
    }

    pub fn set_volume(&self, volume: f32) {
        if let Some(player) = &self.player {
            player.set_volume(volume);
        }
    }

    /// True once a loaded track has played to its end.
    pub fn is_finished(&self) -> bool {
        self.player.as_ref().is_some_and(|p| p.empty())
    }
}
