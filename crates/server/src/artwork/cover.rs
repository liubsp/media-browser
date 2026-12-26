//! The cover inside a video's file.

use std::io;
use std::path::Path;
use std::time::Duration;

/// Fails for one that is damaged, which ffmpeg would fill up with grey: a picture from elsewhere is better.
pub async fn cover(
    ffmpeg: &Path,
    file: &Path,
    stream: u32,
    limit: Duration,
) -> io::Result<Vec<u8>> {
    let only_whole = ["-err_detect:v", "explode"];
    let map = ["-map", &format!("0:{stream}")];
    super::picture(ffmpeg, &only_whole, file, &map, limit).await
}
