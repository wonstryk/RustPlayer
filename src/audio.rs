#![allow(unsafe_op_in_unsafe_fn)] // libVLC callbacks and symbol calls are inherently unsafe FFI

//! Playback through libVLC.
//!
//! libVLC is loaded at runtime (from the portable folder, or the installed VLC
//! folder), so the program builds without VLC present and reports a clear
//! message if it cannot be found. Audio goes to the system output. Video frames
//! are delivered through libVLC's callback interface into a buffer the UI reads.

use anyhow::{anyhow, bail, Result};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const STATE_ENDED: c_int = 6;
const STATE_ERROR: c_int = 7;
const DEFAULT_FRAME: (usize, usize) = (640, 360);

type Instance = *mut c_void;
type Media = *mut c_void;
type Player = *mut c_void;
type SetupFn = unsafe extern "C" fn(*mut *mut c_void, *mut c_char, *mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint) -> c_uint;
type CleanupFn = unsafe extern "C" fn(*mut c_void);
type LockFn = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> *mut c_void;
type UnlockFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const *mut c_void);
type DisplayFn = unsafe extern "C" fn(*mut c_void, *mut c_void);

/// The most recent rendered frame, shared between libVLC's thread and the UI.
struct Shared {
    front: Vec<u8>,
    width: usize,
    height: usize,
    seq: u64,
}

/// State handed to libVLC's video callbacks. `back` is only touched by libVLC's
/// video thread, and `shared` is the only state the UI reads.
struct VideoCtx {
    back: Vec<u8>,
    width: usize,
    height: usize,
    shared: Arc<Mutex<Shared>>,
}

pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// The libVLC functions used by the player, resolved once at startup.
struct Api {
    _lib: libloading::Library,
    new: unsafe extern "C" fn(c_int, *const *const c_char) -> Instance,
    release: unsafe extern "C" fn(Instance),
    errmsg: unsafe extern "C" fn() -> *const c_char,
    media_new_path: unsafe extern "C" fn(Instance, *const c_char) -> Media,
    media_add_option: unsafe extern "C" fn(Media, *const c_char),
    media_release: unsafe extern "C" fn(Media),
    mp_new: unsafe extern "C" fn(Media) -> Player,
    mp_release: unsafe extern "C" fn(Player),
    mp_play: unsafe extern "C" fn(Player) -> c_int,
    mp_set_pause: unsafe extern "C" fn(Player, c_int),
    mp_is_playing: unsafe extern "C" fn(Player) -> c_int,
    mp_get_time: unsafe extern "C" fn(Player) -> i64,
    mp_set_time: unsafe extern "C" fn(Player, i64),
    mp_get_length: unsafe extern "C" fn(Player) -> i64,
    mp_get_state: unsafe extern "C" fn(Player) -> c_int,
    mp_set_rate: unsafe extern "C" fn(Player, f32) -> c_int,
    audio_set_volume: unsafe extern "C" fn(Player, c_int) -> c_int,
    video_set_format_callbacks: unsafe extern "C" fn(Player, SetupFn, CleanupFn),
    video_set_callbacks: unsafe extern "C" fn(Player, LockFn, UnlockFn, DisplayFn, *mut c_void),
    video_get_track: unsafe extern "C" fn(Player) -> c_int,
    video_set_track: unsafe extern "C" fn(Player, c_int) -> c_int,
    video_get_size: unsafe extern "C" fn(Player, c_uint, *mut c_uint, *mut c_uint) -> c_int,
}

macro_rules! sym {
    ($lib:expr, $name:expr, $ty:ty) => {
        unsafe { *$lib.get::<$ty>($name)? }
    };
}

impl Api {
    fn load(path: &Path) -> Result<Api> {
        let lib = unsafe { libloading::Library::new(path) }
            .map_err(|e| anyhow!("could not load {}: {e}", path.display()))?;
        Ok(Api {
            new: sym!(lib, b"libvlc_new\0", unsafe extern "C" fn(c_int, *const *const c_char) -> Instance),
            release: sym!(lib, b"libvlc_release\0", unsafe extern "C" fn(Instance)),
            errmsg: sym!(lib, b"libvlc_errmsg\0", unsafe extern "C" fn() -> *const c_char),
            media_new_path: sym!(lib, b"libvlc_media_new_path\0", unsafe extern "C" fn(Instance, *const c_char) -> Media),
            media_add_option: sym!(lib, b"libvlc_media_add_option\0", unsafe extern "C" fn(Media, *const c_char)),
            media_release: sym!(lib, b"libvlc_media_release\0", unsafe extern "C" fn(Media)),
            mp_new: sym!(lib, b"libvlc_media_player_new_from_media\0", unsafe extern "C" fn(Media) -> Player),
            mp_release: sym!(lib, b"libvlc_media_player_release\0", unsafe extern "C" fn(Player)),
            mp_play: sym!(lib, b"libvlc_media_player_play\0", unsafe extern "C" fn(Player) -> c_int),
            mp_set_pause: sym!(lib, b"libvlc_media_player_set_pause\0", unsafe extern "C" fn(Player, c_int)),
            mp_is_playing: sym!(lib, b"libvlc_media_player_is_playing\0", unsafe extern "C" fn(Player) -> c_int),
            mp_get_time: sym!(lib, b"libvlc_media_player_get_time\0", unsafe extern "C" fn(Player) -> i64),
            mp_set_time: sym!(lib, b"libvlc_media_player_set_time\0", unsafe extern "C" fn(Player, i64)),
            mp_get_length: sym!(lib, b"libvlc_media_player_get_length\0", unsafe extern "C" fn(Player) -> i64),
            mp_get_state: sym!(lib, b"libvlc_media_player_get_state\0", unsafe extern "C" fn(Player) -> c_int),
            mp_set_rate: sym!(lib, b"libvlc_media_player_set_rate\0", unsafe extern "C" fn(Player, f32) -> c_int),
            audio_set_volume: sym!(lib, b"libvlc_audio_set_volume\0", unsafe extern "C" fn(Player, c_int) -> c_int),
            video_set_format_callbacks: sym!(
                lib,
                b"libvlc_video_set_format_callbacks\0",
                unsafe extern "C" fn(Player, SetupFn, CleanupFn)
            ),
            video_set_callbacks: sym!(
                lib,
                b"libvlc_video_set_callbacks\0",
                unsafe extern "C" fn(Player, LockFn, UnlockFn, DisplayFn, *mut c_void)
            ),
            video_get_track: sym!(lib, b"libvlc_video_get_track\0", unsafe extern "C" fn(Player) -> c_int),
            video_set_track: sym!(lib, b"libvlc_video_set_track\0", unsafe extern "C" fn(Player, c_int) -> c_int),
            video_get_size: sym!(
                lib,
                b"libvlc_video_get_size\0",
                unsafe extern "C" fn(Player, c_uint, *mut c_uint, *mut c_uint) -> c_int
            ),
            _lib: lib,
        })
    }
}

/// Where libVLC might be: the portable folder first, then an installed VLC.
fn library_candidates() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = crate::tools::exe_dir() {
        if cfg!(windows) {
            out.push(dir.join("libvlc.dll"));
        } else {
            out.push(dir.join("libvlc.so.5"));
        }
    }
    if cfg!(windows) {
        out.push(PathBuf::from(r"C:\Program Files\VideoLAN\VLC\libvlc.dll"));
        out.push(PathBuf::from(r"C:\Program Files (x86)\VideoLAN\VLC\libvlc.dll"));
        out.push(PathBuf::from("libvlc.dll"));
    } else {
        out.push(PathBuf::from("libvlc.so.5"));
        out.push(PathBuf::from("libvlc.so"));
    }
    out
}

fn load_api() -> Result<Api> {
    let mut last = String::from("no libVLC candidates");
    for candidate in library_candidates() {
        if candidate.is_absolute() && !candidate.exists() {
            continue;
        }
        match Api::load(&candidate) {
            Ok(api) => return Ok(api),
            Err(e) => last = e.to_string(),
        }
    }
    Err(anyhow!(
        "libVLC was not found ({last}). Copy libvlc.dll, libvlccore.dll and the plugins folder from your VLC installation into the RustPlayer folder."
    ))
}

unsafe extern "C" fn setup_cb(
    opaque: *mut *mut c_void,
    chroma: *mut c_char,
    width: *mut c_uint,
    height: *mut c_uint,
    pitches: *mut c_uint,
    lines: *mut c_uint,
) -> c_uint {
    let ctx = &mut *(*opaque as *mut VideoCtx);
    let mut w = *width as usize;
    let mut h = *height as usize;
    if w == 0 || h == 0 {
        (w, h) = DEFAULT_FRAME;
    }
    std::ptr::copy_nonoverlapping(b"RV32".as_ptr(), chroma as *mut u8, 4);
    *width = w as c_uint;
    *height = h as c_uint;
    *pitches = (w * 4) as c_uint;
    *lines = h as c_uint;
    ctx.width = w;
    ctx.height = h;
    ctx.back = vec![0; w * h * 4];
    if let Ok(mut shared) = ctx.shared.lock() {
        shared.width = w;
        shared.height = h;
        shared.front = vec![0; w * h * 4];
    }
    1
}

unsafe extern "C" fn cleanup_cb(_opaque: *mut c_void) {}

unsafe extern "C" fn lock_cb(opaque: *mut c_void, planes: *mut *mut c_void) -> *mut c_void {
    let ctx = &mut *(opaque as *mut VideoCtx);
    *planes = ctx.back.as_mut_ptr() as *mut c_void;
    std::ptr::null_mut()
}

unsafe extern "C" fn unlock_cb(_opaque: *mut c_void, _picture: *mut c_void, _planes: *const *mut c_void) {}

unsafe extern "C" fn display_cb(opaque: *mut c_void, _picture: *mut c_void) {
    let ctx = &mut *(opaque as *mut VideoCtx);
    if let Ok(mut shared) = ctx.shared.lock() {
        std::mem::swap(&mut shared.front, &mut ctx.back);
        shared.seq += 1;
    }
}

pub struct Engine {
    api: Option<Api>,
    load_error: Option<String>,
    instance: Instance,
    player: Player,
    ctx: *mut VideoCtx,
    shared: Arc<Mutex<Shared>>,
    last_seq: u64,
    video_track: c_int,
    duration: f64,
    last_position: f64,
}

impl Engine {
    /// Starts libVLC. `extra_args` are passed to libVLC (used by tests, e.g. `--aout=dummy`).
    pub fn with_args(extra_args: &[&str]) -> Self {
        let shared = Arc::new(Mutex::new(Shared {
            front: Vec::new(),
            width: 0,
            height: 0,
            seq: 0,
        }));
        let ctx = Box::into_raw(Box::new(VideoCtx {
            back: Vec::new(),
            width: 0,
            height: 0,
            shared: shared.clone(),
        }));
        let mut engine = Engine {
            api: None,
            load_error: None,
            instance: std::ptr::null_mut(),
            player: std::ptr::null_mut(),
            ctx,
            shared,
            last_seq: 0,
            video_track: 1,
            duration: 0.0,
            last_position: 0.0,
        };
        match load_api() {
            Ok(api) => {
                let mut args: Vec<String> = vec![
                    "rustplayer".into(),
                    "--no-video-title-show".into(),
                    "--no-osd".into(),
                    "--quiet".into(),
                ];
                if let Some(dir) = crate::tools::exe_dir() {
                    let plugins = dir.join("plugins");
                    if plugins.is_dir() {
                        args.push(format!("--plugin-path={}", plugins.display()));
                    }
                }
                args.extend(extra_args.iter().map(|s| s.to_string()));
                let c_args: Vec<CString> = args.iter().map(|a| CString::new(a.as_str()).unwrap()).collect();
                let ptrs: Vec<*const c_char> = c_args.iter().map(|a| a.as_ptr()).collect();
                let instance = unsafe { (api.new)(ptrs.len() as c_int, ptrs.as_ptr()) };
                if instance.is_null() {
                    engine.load_error = Some(format!("libVLC failed to start: {}", last_error(&api)));
                } else {
                    engine.instance = instance;
                }
                engine.api = Some(api);
            }
            Err(e) => engine.load_error = Some(e.to_string()),
        }
        engine
    }

    pub fn new() -> Self {
        Self::with_args(&[])
    }

    /// True when libVLC is ready to play.
    pub fn has_output(&self) -> bool {
        self.api.is_some() && !self.instance.is_null()
    }

    /// Why playback is unavailable, if it is.
    pub fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    /// Loads a file paused at `start` seconds. With `video` false, the video track is turned off.
    pub fn load(&mut self, path: &Path, start: f64, speed: f32, volume: f32, video: bool) -> Result<()> {
        let api = self.api.as_ref().ok_or_else(|| anyhow!("libVLC is not available"))?;
        if !self.has_output() {
            bail!("libVLC is not available");
        }
        let cpath = CString::new(path.to_string_lossy().as_bytes())?;
        unsafe {
            let media = (api.media_new_path)(self.instance, cpath.as_ptr());
            if media.is_null() {
                bail!("libVLC cannot open this file: {}", last_error(api));
            }
            if start > 0.5 {
                let opt = CString::new(format!(":start-time={start:.3}"))?;
                (api.media_add_option)(media, opt.as_ptr());
            }
            let player = (api.mp_new)(media);
            (api.media_release)(media);
            if player.is_null() {
                bail!("libVLC could not create a player: {}", last_error(api));
            }
            (api.video_set_format_callbacks)(player, setup_cb, cleanup_cb);
            (api.video_set_callbacks)(player, lock_cb, unlock_cb, display_cb, self.ctx as *mut c_void);

            let old = std::mem::replace(&mut self.player, player);
            if !old.is_null() {
                (api.mp_release)(old);
            }
            self.last_seq = 0;
            self.duration = 0.0;
            self.last_position = start;
            (api.mp_play)(player);
            (api.mp_set_pause)(player, 1);
            (api.mp_set_rate)(player, speed.clamp(0.25, 4.0));
            (api.audio_set_volume)(player, (volume.clamp(0.0, 1.0) * 100.0) as c_int);
        }
        self.set_video(video);
        Ok(())
    }

    /// Stops and forgets the current file.
    pub fn unload(&mut self) {
        self.release_player();
        self.duration = 0.0;
        self.last_position = 0.0;
    }

    fn release_player(&mut self) {
        if !self.player.is_null() {
            if let Some(api) = &self.api {
                unsafe { (api.mp_release)(self.player) };
            }
            self.player = std::ptr::null_mut();
        }
    }

    pub fn play(&mut self) {
        if let (Some(api), false) = (&self.api, self.player.is_null()) {
            unsafe { (api.mp_set_pause)(self.player, 0) };
        }
    }

    pub fn pause(&mut self) {
        if let (Some(api), false) = (&self.api, self.player.is_null()) {
            self.last_position = self.position();
            unsafe { (api.mp_set_pause)(self.player, 1) };
        }
    }

    pub fn is_playing(&self) -> bool {
        match &self.api {
            Some(api) if !self.player.is_null() => unsafe { (api.mp_is_playing)(self.player) != 0 },
            _ => false,
        }
    }

    /// True once the loaded file has played to its end (or failed).
    pub fn is_finished(&self) -> bool {
        match &self.api {
            Some(api) if !self.player.is_null() => {
                let state = unsafe { (api.mp_get_state)(self.player) };
                state == STATE_ENDED || state == STATE_ERROR
            }
            _ => false,
        }
    }

    /// Current position in seconds.
    pub fn position(&self) -> f64 {
        match &self.api {
            Some(api) if !self.player.is_null() => {
                let ms = unsafe { (api.mp_get_time)(self.player) };
                if ms >= 0 {
                    ms as f64 / 1000.0
                } else {
                    self.last_position
                }
            }
            _ => self.last_position,
        }
    }

    /// Length in seconds, or 0 while libVLC has not read it yet.
    pub fn duration(&mut self) -> f64 {
        if self.duration <= 0.0 {
            if let (Some(api), false) = (&self.api, self.player.is_null()) {
                let ms = unsafe { (api.mp_get_length)(self.player) };
                if ms > 0 {
                    self.duration = ms as f64 / 1000.0;
                }
            }
        }
        self.duration
    }

    pub fn seek(&mut self, to: f64) -> Result<()> {
        let api = self.api.as_ref().ok_or_else(|| anyhow!("libVLC is not available"))?;
        if self.player.is_null() {
            bail!("nothing is loaded");
        }
        let ms = (to.max(0.0) * 1000.0) as i64;
        unsafe { (api.mp_set_time)(self.player, ms) };
        self.last_position = to.max(0.0);
        Ok(())
    }

    pub fn set_speed(&mut self, speed: f32) {
        if let (Some(api), false) = (&self.api, self.player.is_null()) {
            unsafe { (api.mp_set_rate)(self.player, speed.clamp(0.25, 4.0)) };
        }
    }

    pub fn set_volume(&self, volume: f32) {
        if let (Some(api), false) = (&self.api, self.player.is_null()) {
            unsafe { (api.audio_set_volume)(self.player, (volume.clamp(0.0, 1.0) * 100.0) as c_int) };
        }
    }

    /// Turns the video track on or off. Audio keeps playing either way.
    pub fn set_video(&mut self, enabled: bool) {
        let Some(api) = &self.api else { return };
        if self.player.is_null() {
            return;
        }
        unsafe {
            if enabled {
                (api.video_set_track)(self.player, self.video_track.max(1));
            } else {
                let current = (api.video_get_track)(self.player);
                if current >= 1 {
                    self.video_track = current;
                }
                (api.video_set_track)(self.player, -1);
            }
        }
    }

    /// The picture size reported by libVLC, if known.
    fn picture_size(&self) -> Option<(usize, usize)> {
        let api = self.api.as_ref()?;
        if self.player.is_null() {
            return None;
        }
        let (mut w, mut h): (c_uint, c_uint) = (0, 0);
        let ok = unsafe { (api.video_get_size)(self.player, 0, &mut w, &mut h) };
        (ok == 0 && w > 0 && h > 0).then_some((w as usize, h as usize))
    }

    /// Returns the newest video frame since the last call, if there is one.
    /// The frame is cropped to the picture size, so libVLC's padding is dropped.
    pub fn take_frame(&mut self) -> Option<VideoFrame> {
        let (src_w, src_h, seq, rows) = {
            let shared = self.shared.lock().ok()?;
            if shared.seq == self.last_seq || shared.front.len() != shared.width * shared.height * 4 {
                return None;
            }
            // Copy the rows out while the lock is held; the conversion happens below.
            (shared.width, shared.height, shared.seq, shared.front.clone())
        };
        self.last_seq = seq;
        let (w, h) = self
            .picture_size()
            .map(|(pw, ph)| (pw.min(src_w), ph.min(src_h)))
            .unwrap_or((src_w, src_h));
        // libVLC's RV32 is B,G,R,X in memory; the UI wants R,G,B,A.
        let mut rgba = vec![255u8; w * h * 4];
        for y in 0..h {
            let src_row = &rows[y * src_w * 4..y * src_w * 4 + w * 4];
            let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
            for (out, src) in dst_row.chunks_exact_mut(4).zip(src_row.chunks_exact(4)) {
                out[0] = src[2];
                out[1] = src[1];
                out[2] = src[0];
            }
        }
        Some(VideoFrame {
            width: w,
            height: h,
            rgba,
        })
    }
}

fn last_error(api: &Api) -> String {
    let ptr = unsafe { (api.errmsg)() };
    if ptr.is_null() {
        return "unknown error".into();
    }
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.release_player();
        if let Some(api) = &self.api {
            if !self.instance.is_null() {
                unsafe { (api.release)(self.instance) };
            }
        }
        if !self.ctx.is_null() {
            unsafe { drop(Box::from_raw(self.ctx)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Plays a generated red clip through libVLC: checks the picture colour,
    /// timing, seeking and pausing. Skips when libVLC or ffmpeg is missing.
    #[test]
    fn plays_renders_seeks_and_pauses() {
        let dir = std::env::temp_dir().join("rustplayer-vlc-test");
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("red.mp4");
        let made = crate::tools::command("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=c=red:size=320x180:rate=25"])
            .args(["-f", "lavfi", "-i", "sine=frequency=440", "-t", "3", "-shortest"])
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"])
            .arg(&clip)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            eprintln!("ffmpeg not available; skipping");
            return;
        }
        let mut e = Engine::with_args(&["--aout=dummy"]);
        if !e.has_output() {
            eprintln!("libVLC not available; skipping: {:?}", e.load_error());
            return;
        }
        e.load(&clip, 0.0, 1.0, 1.0, true).expect("load");
        e.play();

        let start = Instant::now();
        let mut frame = None;
        while start.elapsed() < Duration::from_secs(10) && frame.is_none() {
            std::thread::sleep(Duration::from_millis(50));
            frame = e.take_frame();
        }
        let f = frame.expect("no video frame");
        assert_eq!((f.width, f.height), (320, 180));
        let i = (f.height / 2 * f.width + f.width / 2) * 4;
        assert!(f.rgba[i] > 200 && f.rgba[i + 1] < 60 && f.rgba[i + 2] < 60, "frame is not red");

        std::thread::sleep(Duration::from_millis(500));
        assert!(e.is_playing());
        assert!(e.position() > 0.2);
        assert!((e.duration() - 3.0).abs() < 0.3);

        e.seek(2.0).unwrap();
        std::thread::sleep(Duration::from_millis(400));
        assert!(e.position() > 1.8);

        e.set_video(false);
        e.set_video(true);
        e.set_speed(2.0);
        e.pause();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!e.is_playing());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
