//! A frame out of a video.

use std::io;
use std::path::Path;
use std::time::Duration;

/// How far into the video it is taken: behind the opening, before anything is given away.
const AT: f64 = 0.2;

/// shortcut: a frame of an HDR film looks pale, since its colours are taken as they are. It matters once many of the
/// films without an entry at TMDB are in HDR.
pub async fn frame(
    ffmpeg: &Path,
    file: &Path,
    duration: Duration,
    limit: Duration,
) -> io::Result<Vec<u8>> {
    let at = format!("{:.3}", duration.as_secs_f64() * AT);
    // The nearest whole picture before that place needs no other to be read.
    let before = ["-noaccurate_seek", "-ss", &at];
    // Discs keep some pictures squeezed.
    let after = [
        "-map",
        "0:V:0",
        "-vf",
        "scale=iw*sar:ih,scale='min(1280,iw)':-2,format=rgb24",
    ];
    super::picture(ffmpeg, &before, file, &after, limit).await
}
