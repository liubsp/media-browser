//! The cover inside a video's file.

use std::path::Path;
use std::time::Duration;

use super::Trouble;

/// Fails for one that is damaged, which ffmpeg would fill up with grey: a picture from elsewhere is better.
pub async fn cover(
    ffmpeg: &Path,
    file: &Path,
    stream: u32,
    limit: Duration,
) -> Result<Vec<u8>, Trouble> {
    let only_whole = ["-err_detect:v", "explode", "-xerror"];
    // ffmpeg reads on while it makes the picture, and nothing else stops it from taking hundreds of MB in that time. By
    // the clock of the film it can go only beside a stream that has one.
    let slowly = ["-readrate", "1"];
    let stream = format!("0:{stream}");
    let film = ["-map", "0:V:0", "-c", "copy", "-f", "null", "-"];
    let before = [&only_whole[..], &slowly].concat();
    let after = [&film[..], &["-map", &stream]].concat();
    super::picture(ffmpeg, &before, file, &after, limit).await
}
