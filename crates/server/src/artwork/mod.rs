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

use tokio::process::Command;
use tokio::time::timeout;

pub use self::making::{Options, keep_making};
pub use self::store::{Artwork, KeepError, Key, Stored, wide_enough};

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
/// file. Dropping this ends it.
async fn picture(
    ffmpeg: &Path,
    before: &[&str],
    file: &Path,
    after: &[&str],
    limit: Duration,
) -> io::Result<Vec<u8>> {
    // Says that it is a file, whatever its name looks like.
    let mut input = std::ffi::OsString::from("file:");
    input.push(file);
    let run = Command::new(ffmpeg)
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
        .spawn()?
        .wait_with_output();
    let output = timeout(limit, run)
        .await
        .map_err(|_| io::Error::other(format!("no picture within {limit:?}")))??;
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(output.stdout);
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let reason = said.lines().last().unwrap_or("there is no picture");
    Err(io::Error::other(reason.to_owned()))
}

/// Where the pictures lie in the data folder.
fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("artwork")
}
