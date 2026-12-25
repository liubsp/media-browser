//! The cover inside a video's file.

use std::io;
use std::path::Path;
use std::time::Duration;

/// The first one, where there are several.
pub async fn cover(ffmpeg: &Path, file: &Path, limit: Duration) -> io::Result<Vec<u8>> {
    // All pictures and videos, without the videos.
    let only_covers = ["-map", "0:v", "-map", "-0:V"];
    super::picture(ffmpeg, &[], file, &only_covers, limit).await
}
