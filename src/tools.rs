//! Helper programs (yt-dlp, ffmpeg) and the executable's own folder.
//!
//! A copy of `yt-dlp.exe` / `ffmpeg.exe` placed next to the player is used in
//! preference to one on the PATH, so the whole player can travel as a folder.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

/// Folder containing the running executable.
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// A command for a helper program that does not flash a console window on Windows.
pub fn command(name: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(resolve(name));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn resolve(name: &str) -> PathBuf {
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    if let Some(local) = exe_dir().map(|d| d.join(&file)) {
        if local.is_file() {
            return local;
        }
    }
    PathBuf::from(file)
}

/// The folder for the library and downloaded media, cached after the first call.
///
/// Portable by default: a `data` folder beside the executable is used when it
/// can be written to. Otherwise the normal per-user application data folder.
pub fn data_root() -> PathBuf {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        if let Some(portable) = exe_dir().map(|d| d.join("data")) {
            if is_writable(&portable) {
                return portable;
            }
        }
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("rustplayer")
    })
    .clone()
}

fn is_writable(dir: &std::path::Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(".write-test");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}
