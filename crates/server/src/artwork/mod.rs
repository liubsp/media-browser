//! Pictures of films, series and episodes: covers inside the videos, what the lookup fetched, and frames of the videos.
//! Each is made once, in every width there is, and kept in the data folder.

mod cover;
mod frame;
mod making;
mod store;

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::time::timeout;

pub use self::making::{Options, keep_making};
pub use self::store::{Artwork, KeepError, Key, Stored, wide_enough};
use crate::reads;

/// What every PNG ends with.
const PNG_END: &[u8] = b"\0\0\0\0IEND\xaeB`\x82";

/// Why there is no picture.
enum Trouble {
    /// The disk says nothing, which tells nothing of the video.
    Silent,
    /// It isn't in what may be read of the video, and won't be before the file changes.
    TooFar,
    Failed(io::Error),
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// The best pictures there are, for a tall tile and for a wide one.
#[derive(Clone, Debug, Default)]
pub struct Chosen {
    pub poster: Option<(Key, Stored)>,
    pub wide: Option<(Key, Stored)>,
}

impl Chosen {
    /// The first of `all`, likeliest first, that has the shape; a poster may also have the other for want of a better.
    pub fn of(all: impl IntoIterator<Item = (Key, Stored)>) -> Self {
        let all: Vec<_> = all.into_iter().collect();
        let first = |is_tall| {
            all.iter()
                .find(|(_, stored)| stored.is_tall == is_tall)
                .cloned()
        };
        let wide = first(false);
        Self {
            poster: first(true).or_else(|| wide.clone()),
            wide,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.poster.is_none()
    }
}

/// Runs ffmpeg for one picture, which it writes as a PNG. `before` and `after` are its arguments on either side of the
/// file. It is ended as soon as the picture is there: for a cover it would read the film to its end. Dropping this ends
/// it too.
async fn picture(
    ffmpeg: &Path,
    before: &[&str],
    file: &Path,
    after: &[&str],
    limit: Duration,
) -> Result<Vec<u8>, Trouble> {
    // Says that it is a file, whatever its name looks like.
    let mut input = std::ffi::OsString::from("file:");
    input.push(file);
    let mut child = Command::new(ffmpeg)
        .args(["-v", "error", "-nostdin", "-threads", "1"])
        .args(before)
        .arg("-i")
        .arg(input)
        .args(after)
        .args(["-frames:v", "1", "-c:v", "png", "-f", "image2pipe", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let id = child.id();
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    let mut said = Vec::new();
    let made = async {
        let picture = png(stdout.ok_or(io::ErrorKind::BrokenPipe)?);
        let mut stderr = stderr.ok_or(io::ErrorKind::BrokenPipe)?;
        // Both are read at once, since ffmpeg stops when one of them is full.
        tokio::pin!(picture);
        tokio::select! {
            made = &mut picture => {
                if let Some(picture) = made? {
                    return Ok(Some(picture));
                }
                stderr.read_to_end(&mut said).await?;
                return Ok(None);
            }
            _ = stderr.read_to_end(&mut said) => {}
        }
        picture.await
    };
    let made = tokio::select! {
        made = timeout(limit, made) => made,
        () = reads::too_much(id) => return Err(Trouble::TooFar),
    };
    let late = |_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            format!("no picture within {limit:?}"),
        )
    };
    if let Some(picture) = made.map_err(late)?? {
        return Ok(picture);
    }
    let said = String::from_utf8_lossy(&said);
    let reason = said.lines().last().unwrap_or("there is no picture");
    Err(io::Error::other(reason.to_owned()).into())
}

/// Reads a PNG up to its end and no further. There is none if it breaks off.
async fn png(mut from: impl AsyncRead + Unpin) -> io::Result<Option<Vec<u8>>> {
    let mut picture = Vec::new();
    while from.read_buf(&mut picture).await? > 0 {
        if picture.ends_with(PNG_END) {
            return Ok(Some(picture));
        }
    }
    Ok(None)
}

/// Where the pictures lie in the data folder.
fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("artwork")
}
