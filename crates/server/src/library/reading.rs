//! Which videos are read by ffprobe, and when one is tried again that can't be read yet, such as an unfinished download.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::watch;
use tokio::time::sleep_until;

use super::catalogue::{Item, Version};
use super::probe::{Outcome, probe};
use super::{Inner, Options};
use crate::link::MediaId;

/// How many videos are read at once.
pub const AT_ONCE: usize = 2;

/// How many minutes pass until the next try, by how many it has been failing.
const SCHEDULE: [(u32, u32); 6] = [
    (1, 1),
    (3, 2),
    (8, 5),
    (18, 10),
    (48, 30),
    (7 * 24 * 60, 60),
];

/// Later on.
const LAST: u32 = 24 * 60;

/// How long to wait for the next try of what has been failing for a time.
fn wait(failing: Duration, minute: Duration) -> Duration {
    let step = SCHEDULE.iter().find(|(until, _)| failing < *until * minute);
    step.map_or(LAST, |(_, wait)| *wait) * minute
}

/// When the videos that can't be read are due, and which are being read.
#[derive(Default)]
pub struct Queue(Mutex<Held>);

#[derive(Default)]
struct Held {
    running: HashMap<MediaId, Run>,
    /// When these versions are tried again, or that they never are. One that isn't here is due.
    due: HashMap<MediaId, (Version, Option<Instant>)>,
    /// Roots whose disk stopped answering, or for which ffprobe is missing. The next scan clears this.
    paused: HashSet<usize>,
    /// What was logged already: by root, and by file.
    reported: HashSet<(usize, ErrorKind)>,
    unreadable: HashSet<MediaId>,
    no_ffprobe: bool,
    is_missing_told: bool,
}

#[derive(Default)]
struct Run {
    /// Whether it failed before.
    is_retry: bool,
    /// Whether someone asked for it since it began.
    is_wanted_again: bool,
}

impl Queue {
    pub fn new(ffprobe: &Path) -> Self {
        let is_there = |path: &Path| path.is_file();
        let is_found = if ffprobe.components().count() > 1 {
            is_there(ffprobe)
        } else {
            let path = std::env::var_os("PATH").unwrap_or_default();
            std::env::split_paths(&path).any(|folder| is_there(&folder.join(ffprobe)))
        };
        let held = Held {
            no_ffprobe: !is_found,
            ..Held::default()
        };
        Self(Mutex::new(held))
    }

    /// Whether ffprobe tells nothing of any video, so that none can be told from a broken one.
    pub fn is_without_ffprobe(&self) -> bool {
        self.held().no_ffprobe
    }

    pub fn scanned(&self, root: usize) {
        self.held().paused.remove(&root);
    }

    /// Everything that can't be read is due, but for what would only be read in vain again, and much of it.
    pub fn wish(&self) {
        let mut held = self.held();
        held.due.retain(|_, (_, due)| due.is_none());
        for run in held.running.values_mut() {
            run.is_wanted_again = true;
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The newest video that is due, which counts as running from here, and whether it failed before, else when the next
    /// one will be. Those that never failed come first, and only one that did is tried at a time: however many of them
    /// there are, and however long each takes, a new one finds a place.
    fn next(&self, inner: &Inner) -> Result<(Arc<Item>, bool), Option<Instant>> {
        let mut held = self.held();
        let now = Instant::now();
        let mut later: Option<Instant> = None;
        let next = {
            let catalogue = inner.read();
            let is_retrying = held.running.values().any(|run| run.is_retry);
            let waiting = catalogue.items.values().filter_map(|item| {
                let is_done = item.probed && item.failing.is_none();
                if is_done
                    || !item.available
                    || held.paused.contains(&item.root_index)
                    || held.running.contains_key(&item.id)
                {
                    return None;
                }
                let due = held.due.get(&item.id);
                let has_changed = due.is_some_and(|(version, _)| *version != item.version);
                let is_retry = item.failing.is_some() && !has_changed;
                match due.filter(|_| !has_changed) {
                    Some((_, None)) => return None,
                    Some((_, Some(due))) if *due > now => {
                        later = Some(later.map_or(*due, |later| later.min(*due)));
                        return None;
                    }
                    _ => {}
                }
                (!is_retry || !is_retrying).then_some((is_retry, item))
            });
            let next = waiting.max_by_key(|(is_retry, item)| (!is_retry, item.added, item.id));
            next.map(|(is_retry, item)| (is_retry, Arc::clone(item)))
        };
        let (is_retry, item) = next.ok_or(later)?;
        let run = Run {
            is_retry,
            is_wanted_again: false,
        };
        held.running.insert(item.id, run);
        Ok((item, is_retry))
    }
}

/// Reads one video after the other. `work` tells when there may be more of them.
pub(super) async fn keep_reading(
    inner: Arc<Inner>,
    options: Arc<Options>,
    mut work: watch::Receiver<()>,
) {
    // What is read of a broken catalogue's videos can't be noted, and they would be read again and again.
    while !inner.is_broken() {
        work.borrow_and_update();
        let due = match inner.queue.next(&inner) {
            Ok((item, is_retry)) => {
                let limit = if is_retry {
                    options.probe_limit
                } else {
                    options.first_probe_limit
                };
                let disk = &inner.disks[item.root_index];
                let outcome = probe(&options, disk, &item, limit).await;
                settle(&inner, &item, outcome, options.minute);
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
            changed = work.changed() => if changed.is_err() {
                return;
            },
            () = due => {}
        }
    }
}

fn settle(inner: &Inner, item: &Item, outcome: Outcome, minute: Duration) {
    let path = item.path.display();
    let now = SystemTime::now();
    let mut held = inner.queue.held();
    let run = held.running.remove(&item.id).unwrap_or_default();
    let is_started = !matches!(
        outcome,
        Outcome::NoFfprobe(_) | Outcome::NotNow(_) | Outcome::NoAnswer
    );
    let was_missing = is_started && std::mem::replace(&mut held.no_ffprobe, false);
    held.is_missing_told &= !is_started;

    let mut failing = None;
    let mut technical = None;
    match outcome {
        Outcome::Read(read) => {
            if held.unreadable.remove(&item.id) {
                tracing::info!("{path} can be read now");
            }
            if read.duration.is_none() {
                failing = Some(item.failing.unwrap_or(now));
            }
            technical = Some(read);
        }
        Outcome::Unreadable(reason) => {
            if held.unreadable.insert(item.id) {
                tracing::warn!(
                    "{path} can't be read yet, and is tried again until it can: {reason}"
                );
            }
            failing = Some(item.failing.unwrap_or(now));
        }
        Outcome::TooFar => {
            tracing::warn!(
                "{path} can't be read without reading too much of it, and is tried again once it changes"
            );
            held.unreadable.insert(item.id);
            held.due.insert(item.id, (item.version, None));
            drop(held);
            inner.read_by_ffprobe(item, None, Some(item.failing.unwrap_or(now)));
            return;
        }
        // One that vanished or changed is the next scan's business.
        Outcome::NotNow(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::Other) =>
        {
            held.due
                .insert(item.id, (item.version, Some(Instant::now() + minute)));
            return;
        }
        Outcome::NotNow(error) => {
            if held.reported.insert((item.root_index, error.kind())) {
                tracing::warn!("cannot open {path}, and maybe others: {error}");
            }
            failing = Some(item.failing.unwrap_or(now));
        }
        Outcome::NoAnswer => {
            tracing::warn!("the root {:?} doesn't answer", item.root);
            held.paused.insert(item.root_index);
            return;
        }
        Outcome::NoFfprobe(error) => {
            held.paused.insert(item.root_index);
            // A machine short of memory or files can't start it either, for a while.
            let is_missing = matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::PermissionDenied
            );
            let is_new = is_missing && !std::mem::replace(&mut held.no_ffprobe, true);
            if !std::mem::replace(&mut held.is_missing_told, true) {
                tracing::error!(
                    "cannot run ffprobe, so videos show no duration, resolution or languages: {error}. \
                     Install ffmpeg, which brings it, where the server's PATH finds it"
                );
            }
            drop(held);
            if is_new {
                inner.announce();
            }
            return;
        }
    }
    match failing {
        Some(since) if !run.is_wanted_again => {
            let failing = now.duration_since(since).unwrap_or_default();
            let due = Instant::now() + wait(failing, minute);
            held.due.insert(item.id, (item.version, Some(due)));
        }
        _ => {
            held.due.remove(&item.id);
        }
    }
    drop(held);
    inner.read_by_ffprobe(item, technical, failing);
    if was_missing {
        inner.announce();
    }
}
