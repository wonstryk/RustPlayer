Rust Player (portable)
======================

No installation is needed. Keep this folder together and run rustplayer.exe.

Your library and downloaded media are stored in the "data" folder next to
rustplayer.exe, so you can carry the whole folder on a USB drive. If that
folder cannot be written to, the player falls back to your user profile.

Playback needs VLC's playback library. Install VLC from https://www.videolan.org
(64-bit), then copy these from its install folder (C:\Program Files\VideoLAN\VLC)
into the RustPlayer folder:

  libvlc.dll
  libvlccore.dll
  plugins   (the whole folder)

Downloads need two helper programs. Put these next to rustplayer.exe:

  yt-dlp.exe   https://github.com/yt-dlp/yt-dlp/releases
  ffmpeg.exe   https://www.gyan.dev/ffmpeg/builds/  (the "essentials" build)

The player uses them from this folder first, then from your PATH.
Without ffmpeg.exe, downloads and video playback will not work.

Note: downloading YouTube content may breach YouTube's terms of service.
Use it only for content you have the right to download.

WHAT'S NEW
- Audio and video are separate files. Playback uses the small audio file;
  the video file is only loaded when the picture is switched on.
- 20 themes, animated side panel, grid view with hover lift.
- Mute (M), A-B loop (L), sleep timer, star ratings, playlists,
  views (Favorites, Recently played, Top 50), play next queue,
  track info, open source page, show file location, keyboard
  shortcuts (H), time-left toggle (T), search focus (Ctrl+F),
  library backup export.
