//! Takes covers and frames out of the videos, one at a time.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use media_browser_names::Recognised;
use tokio::task::spawn_blocking;
use tokio::time::sleep_until;

use super::cover::cover;
use super::frame::{ToneMapping, frame};
use super::store::Key;
use crate::library::reading::wait;
use crate::library::{Item, Library, Light, Version, probe};
use crate::metadata::Metadata;
use crate::stream::MediaFiles;

/// What only tests change.
#[derive(Clone, Debug)]
pub struct Options {
    /// A name is looked for on PATH.
    pub ffmpeg: PathBuf,
    /// How long ffmpeg may take for a picture.
    pub limit: Duration,
    /// How long a disk may take to hand over a video's first byte.
    pub disk_limit: Duration,
    /// A minute of the schedule by which a picture is tried again that couldn't be taken.
    pub minute: Duration,
    /// The least time between two pictures from a disk while a video streams from it.
    pub beside_streams: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ffmpeg: "ffmpeg".into(),
            limit: Duration::from_secs(60),
            disk_limit: probe::DISK_LIMIT,
            minute: Duration::from_secs(60),
            beside_streams: Duration::from_secs(30),
        }
    }
}

/// A picture that couldn't be taken from this version of its video.
struct Failure {
    version: Version,
    since: Instant,
    due: Instant,
}

/// Why there is no picture.
enum Trouble {
    /// The disk says nothing, which tells nothing of the video.
    Silent,
    Failed(io::Error),
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

#[derive(Default)]
struct Maker {
    failures: HashMap<Key, Failure>,
    /// Roots whose disk stopped answering, and when they are tried again. A scan finds out sooner or later that it is
    /// gone; until then no other root's pictures wait for it again and again.
    silent: HashMap<Arc<str>, Instant>,
    /// Of each root, when a picture was last taken from it.
    last: HashMap<Arc<str>, Instant>,
    is_missing_told: bool,
    /// Once ffmpeg was asked.
    tones: Option<ToneMapping>,
}

/// Goes on until it is dropped.
pub async fn keep_making(library: Library, metadata: Metadata, options: Options) {
    let mut events = library.events();
    let mut maker = Maker::default();
    loop {
        let due = match maker.next(&library, &metadata, &options) {
            Ok((key, item)) => {
                maker.last.insert(Arc::clone(&item.root), Instant::now());
                let made = make(&library, &metadata, &options, &mut maker.tones, &key, &item).await;
                maker.settle(key, &item, made, &options);
                continue;
            }
            Err(due) => due,
        };
        let due = async {
            match due {
                Some(due) => sleep_until(due.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = events.recv() => {}
            () = metadata.artwork().wake.notified() => {}
            () = due => {}
        }
    }
}

impl Maker {
    /// The next picture to be taken, else when there may be one. Those that never failed come first, the newest video's
    /// before the others.
    fn next(
        &self,
        library: &Library,
        metadata: &Metadata,
        options: &Options,
    ) -> Result<(Key, Arc<Item>), Option<Instant>> {
        let mut items = library.items();
        items.retain(|item| item.probed && item.available && item.recognised != Recognised::Extra);
        items.sort_by_key(|item| (std::cmp::Reverse(item.added), item.id));

        let now = Instant::now();
        let mut later: Option<Instant> = None;
        let mut retry = None;
        for item in items {
            let wanted = metadata.wanted(&item);
            if wanted.is_waiting {
                let due = now + options.minute;
                later = Some(later.map_or(due, |later| later.min(due)));
            }
            for key in wanted.keys {
                let failure = self.failures.get(&key);
                let failure = failure.filter(|failure| failure.version == item.version);
                let last = self.last.get(&item.root);
                let pause = last.map(|last| *last + options.beside_streams);
                let is_streaming = || {
                    library
                        .file(&item.id)
                        .is_some_and(|f| f.disk.is_streaming())
                };
                let pause = pause.filter(|pause| *pause > now && is_streaming());
                let silent = self.silent.get(&item.root).copied();
                let due = failure.map(|failure| failure.due).max(pause).max(silent);
                match due.filter(|due| *due > now) {
                    Some(due) => later = Some(later.map_or(due, |later| later.min(due))),
                    None if failure.is_none() => return Ok((key, item)),
                    None => {
                        retry.get_or_insert_with(|| (key, Arc::clone(&item)));
                    }
                }
            }
        }
        retry.ok_or(later)
    }

    fn settle(&mut self, key: Key, item: &Item, made: Result<(), Trouble>, options: &Options) {
        let error = match made {
            Ok(()) => {
                self.silent.remove(&item.root);
                self.failures.remove(&key);
                self.is_missing_told = false;
                return;
            }
            Err(Trouble::Silent) => {
                let due = Instant::now() + options.minute;
                if self.silent.insert(Arc::clone(&item.root), due).is_none() {
                    tracing::warn!("the root {:?} doesn't answer, its pictures wait", item.root);
                }
                return;
            }
            Err(Trouble::Failed(error)) => error,
        };
        let is_missing = error.kind() == io::ErrorKind::NotFound;
        let now = Instant::now();
        let before = self.failures.get(&key);
        let before = before.filter(|before| before.version == item.version);
        let since = before.map_or(now, |before| before.since);
        if is_missing && !std::mem::replace(&mut self.is_missing_told, true) {
            tracing::error!(
                "cannot run {}, so videos show no frame and no cover: {error}",
                options.ffmpeg.display()
            );
        } else if before.is_none() && !is_missing {
            let what = if matches!(key, Key::Cover(_)) {
                "cover"
            } else {
                "frame"
            };
            tracing::warn!(
                "no {what} can be taken from {} yet, it is tried again: {error}",
                item.path.display()
            );
        }
        let failure = Failure {
            version: item.version,
            since,
            due: now + wait(now - since, options.minute),
        };
        self.failures.insert(key, failure);
    }
}

async fn make(
    library: &Library,
    metadata: &Metadata,
    options: &Options,
    tones: &mut Option<ToneMapping>,
    key: &Key,
    item: &Item,
) -> Result<(), Trouble> {
    let gone = || io::Error::other("the video is gone");
    let disk = library.file(&item.id).ok_or_else(gone)?.disk;
    match probe::trouble(&disk, item, options.disk_limit).await {
        None => {}
        // It isn't ffmpeg that wasn't found.
        Some(probe::Outcome::NotNow(error)) => {
            return Err(io::Error::other(error.to_string()).into());
        }
        Some(_) => return Err(Trouble::Silent),
    }
    let (ffmpeg, limit) = (&options.ffmpeg, options.limit);
    let technical = item.technical.as_deref().ok_or_else(gone)?;
    let bytes = match (key, technical.cover) {
        (Key::Cover(_), Some(stream)) => cover(ffmpeg, &item.path, stream, limit).await?,
        _ => {
            let filters = if technical.light == Light::Standard {
                String::new()
            } else {
                let tones = match *tones {
                    Some(tones) => tones,
                    None => *tones.insert(ToneMapping::of(ffmpeg, limit).await?),
                };
                tones.filters(technical.light)
            };
            let duration = technical.duration.unwrap_or_default();
            frame(ffmpeg, &item.path, duration, &filters, limit).await?
        }
    };
    if !library.remembers(&item.id) {
        // It was deleted meanwhile, and its other pictures with it.
        return Ok(());
    }
    let (artwork, key, version) = (Arc::clone(metadata.artwork()), key.clone(), item.version);
    let kept = spawn_blocking(move || artwork.keep(&key, Some(&version), &bytes)).await;
    let kept = kept.map_err(io::Error::other)?;
    Ok(kept.map_err(io::Error::other)?)
}
