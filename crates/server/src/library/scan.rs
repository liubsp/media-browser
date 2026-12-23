//! Looks through a root for videos, and decides which of them are complete.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::Notify;
use walkdir::{DirEntry, WalkDir};

use super::catalogue::{Item, Version, file_name, from_nanos, to_nanos};
use super::identity::{Record, Sight};
use super::watch::Watch;
use super::{Inner, Options};
use crate::link::MediaId;
use crate::settings::Root;
use crate::stream::film_type;

/// New files are shown at least this often during a long scan.
const SHOW_EVERY: Duration = Duration::from_millis(200);

/// Where Windows and network storage keep deleted files.
const TRASH: [&str; 2] = ["$RECYCLE.BIN", "#recycle"];

/// How often a scan starts over because files were removed under it.
const WALKS: usize = 3;

/// The device and inode of a folder. A mount point has others with its disk than without.
pub type FolderId = (u64, u64);

/// Scans one root. Everything here waits for the disk, so it runs on a blocking thread.
pub struct Scanner {
    pub inner: Arc<Inner>,
    pub options: Arc<Options>,
    pub index: usize,
    pub root: Root,
    /// Counts up while the disk answers.
    pub progress: Arc<AtomicU64>,
    pub changed: Arc<Notify>,
    watch: Option<Watch>,
    /// Files that may still be written to.
    unsettled: HashMap<PathBuf, Unsettled>,
    /// The last scan's problems, so that each is logged once.
    reported: HashSet<String>,
}

#[derive(Default)]
struct Walk {
    sight: Sight,
    /// The root, if it was the same folder before and after.
    folder: Option<FolderId>,
    /// Whether something was gone between being listed and being looked at.
    met_removal: bool,
    problems: HashSet<String>,
}

/// What decides about the files of a scan, as it was when the scan began.
struct Known {
    is_first: bool,
    /// Of all films, those that are gone included.
    versions: HashSet<Version>,
    /// Where films that are gone were, in this root.
    places: HashSet<PathBuf>,
}

enum Verdict {
    /// It is known, or still has to settle.
    Nothing,
    New(Item),
    /// At a new place, but perhaps a film we know.
    Arrival(Item),
    /// Another file at a known place, or the same one edited.
    Changed(Item),
}

#[derive(Clone, Copy)]
struct Unsettled {
    version: Version,
    since: Instant,
}

impl Scanner {
    pub fn new(inner: Arc<Inner>, options: Arc<Options>, index: usize, root: Root) -> Self {
        Self {
            inner,
            options,
            index,
            root,
            progress: Arc::default(),
            changed: Arc::default(),
            watch: None,
            unsettled: HashMap::new(),
            reported: HashSet::new(),
        }
    }

    /// Looks at everything in the root.
    pub fn scan(&mut self) {
        let started = Instant::now();
        let mut walk = Walk::default();
        for _ in 0..WALKS {
            let folder = match self.look_at_root() {
                Ok(folder) => folder,
                Err(error) => return self.inner.root_gone(self.index, &error.to_string()),
            };
            walk = self.walk();
            // A disk that goes in the middle takes its files with it one by one.
            let is_same = self.look_at_root().is_ok_and(|now| now == folder);
            walk.folder = Some(folder).filter(|_| is_same);
            if is_same && !walk.met_removal {
                break;
            }
        }
        for problem in walk.problems.difference(&self.reported) {
            tracing::warn!("the root {:?}: {problem}", self.root.name);
        }
        self.reported = walk.problems;
        let Some(folder) = walk.folder else {
            return self.inner.root_gone(self.index, "its disk changes");
        };

        let mut sight = walk.sight;
        self.unsettled
            .retain(|path, _| sight.seen.contains_key(path));
        if sight.seen.is_empty() && !self.inner.may_be_emptied(self.index, folder) {
            let reason = "it is empty and not the folder it was, as if its disk weren't mounted";
            return self.inner.root_gone(self.index, reason);
        }
        self.look_at_twins(&mut sight);
        let videos = sight.seen.len();
        let remember = self.options.remember;
        self.inner.scanned(self.index, folder, sight, remember);
        let took = started.elapsed();
        tracing::debug!("the root {:?}: {videos} videos in {took:?}", self.root.name);
    }

    /// Goes through all folders. New films are shown on the way.
    fn walk(&mut self) -> Walk {
        let known = self.known();
        let mut walk = Walk::default();
        let sight = &mut walk.sight;
        let mut new = Vec::new();
        let mut shown: Option<Instant> = None;
        let entries = WalkDir::new(&self.root.path).follow_links(true).into_iter();
        for entry in entries.filter_entry(|entry| !is_left_out(entry)) {
            self.progress.fetch_add(1, Ordering::Relaxed);
            let looked = entry.and_then(|entry| {
                if entry.file_type().is_dir() {
                    (self.options.on_folder)(entry.path());
                }
                let metadata = is_film(&entry).then(|| entry.metadata()).transpose()?;
                Ok((entry, metadata))
            });
            match looked {
                Ok((entry, Some(metadata))) => {
                    let Ok(inside) = entry.path().strip_prefix(&self.root.path) else {
                        continue;
                    };
                    let version = version(metadata.len(), metadata.modified());
                    sight.seen.insert(inside.to_owned(), version);
                    match self.judge(inside, version, &known) {
                        Verdict::Nothing => {}
                        Verdict::New(item) => new.push(item),
                        Verdict::Arrival(item) => sight.arrivals.push(item),
                        Verdict::Changed(item) => sight.changed.push(item),
                    }
                }
                Ok((_, None)) => {}
                Err(error) if was_removed(&error) => walk.met_removal = true,
                Err(error) => {
                    // Without a path it could be anywhere.
                    let inside = error
                        .path()
                        .and_then(|p| p.strip_prefix(&self.root.path).ok());
                    let inside = inside.unwrap_or(Path::new(""));
                    sight.unreadable.push(inside.to_owned());
                    walk.problems.insert(error.to_string());
                }
            }
            if !new.is_empty() && shown.is_none_or(|shown| shown.elapsed() > SHOW_EVERY) {
                self.inner.add(std::mem::take(&mut new));
                shown = Some(Instant::now());
            }
        }
        self.inner.add(new);
        walk
    }

    /// The scan may have met files that were moved or removed since. Where it matters for telling which film an arrival
    /// is, this looks once more.
    fn look_at_twins(&self, sight: &mut Sight) {
        sight.arrivals.retain(|item| item.path.exists());
        let twins: Vec<(PathBuf, PathBuf)> = {
            let catalogue = self.inner.read();
            let elsewhere = catalogue.arrivals.iter().map(|arrival| &arrival.item);
            let wanted: HashSet<Version> = sight
                .arrivals
                .iter()
                .chain(elsewhere)
                .map(|item| item.version)
                .collect();
            let twins = catalogue
                .in_root(self.index)
                .filter(|item| wanted.contains(&item.version));
            twins
                .map(|item| (item.inside.clone(), item.path.clone()))
                .collect()
        };
        for (inside, path) in twins {
            self.progress.fetch_add(1, Ordering::Relaxed);
            match std::fs::metadata(path) {
                Ok(metadata) => {
                    sight.seen.insert(inside, version_of(&metadata));
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    sight.seen.remove(&inside);
                }
                Err(_) => {}
            }
        }
    }

    /// Looks again at the files that may have settled by now.
    pub fn look_again(&mut self) {
        let settle = self.options.settle;
        let due = self
            .unsettled
            .iter()
            .filter(|(_, u)| u.since.elapsed() >= settle);
        let due: Vec<PathBuf> = due.map(|(inside, _)| inside.clone()).collect();
        let known = self.known();
        let mut new = Vec::new();
        let mut needs_scan = false;
        for inside in due {
            self.progress.fetch_add(1, Ordering::Relaxed);
            let Ok(metadata) = std::fs::metadata(self.root.path.join(&inside)) else {
                // The next scan finds it, if it is still there.
                self.unsettled.remove(&inside);
                continue;
            };
            let settled = self.unsettled.get(&inside).copied();
            match self.judge(&inside, version_of(&metadata), &known) {
                Verdict::Nothing => {}
                Verdict::New(item) => new.push(item),
                // Which film it is shows only beside all others. The scan has to find it settled too.
                Verdict::Arrival(_) | Verdict::Changed(_) => {
                    needs_scan = true;
                    self.unsettled
                        .extend(settled.map(|settled| (inside, settled)));
                }
            }
        }
        self.inner.add(new);
        if needs_scan {
            self.scan();
        }
    }

    /// When to call `look_again`.
    pub fn next_look(&self) -> Option<Instant> {
        let since = self.unsettled.values().map(|unsettled| unsettled.since);
        Some(since.min()? + self.options.settle)
    }

    /// Which folder the root is now, watched from here on.
    fn look_at_root(&mut self) -> io::Result<FolderId> {
        let metadata = self.root.path.metadata()?;
        if !metadata.is_dir() {
            return Err(io::Error::other("it is not a folder"));
        }
        let folder = (metadata.dev(), metadata.ino());
        if self
            .watch
            .as_ref()
            .is_none_or(|watch| watch.folder != folder)
        {
            let changed = Arc::clone(&self.changed);
            let (name, path) = (&self.root.name, &self.root.path);
            self.watch = Some(Watch::new(name, path, folder, changed));
        }
        Ok(folder)
    }

    fn known(&self) -> Known {
        let catalogue = self.inner.read();
        let gone = || catalogue.gone.values().map(|gone| &gone.record);
        let here = catalogue.items.values().map(|item| item.version);
        Known {
            is_first: catalogue.roots[self.index].folder.is_none(),
            versions: here.chain(gone().map(|record| record.version)).collect(),
            places: gone()
                .filter(|record| *record.root == self.root.name)
                .map(|record| record.inside.clone())
                .collect(),
        }
    }

    /// What to do with a file. A new or changed one has to stay the same for long enough first. In a library seen for the
    /// first time the time of its last change is believed instead, so that thousands of old files don't wait.
    fn judge(&mut self, inside: &Path, version: Version, known: &Known) -> Verdict {
        let here = self
            .inner
            .read()
            .at(self.index, inside)
            .map(|item| item.version);
        if here == Some(version) {
            self.unsettled.remove(inside);
            return Verdict::Nothing;
        }
        let settle = self.options.settle;
        let now = SystemTime::now();
        let modified = from_nanos(version.modified);
        let is_old = || now.duration_since(modified).is_ok_and(|age| age >= settle);
        // Just like a film we know, down to the time: it is complete, and may be that film.
        let is_twin = known.versions.contains(&version);
        if !is_twin && !(known.is_first && here.is_none() && is_old()) {
            let fresh = || Unsettled {
                version,
                since: Instant::now(),
            };
            let unsettled = self
                .unsettled
                .entry(inside.to_owned())
                .or_insert_with(fresh);
            if unsettled.version != version {
                *unsettled = fresh();
            }
            if unsettled.since.elapsed() < settle {
                return Verdict::Nothing;
            }
        }

        let record = Record {
            id: MediaId::new(&self.root.name, inside),
            root: self.root.name.as_str().into(),
            link_name: file_name(inside),
            inside: inside.to_owned(),
            version,
            // A new or lost database would otherwise call the whole library new.
            added: if known.is_first {
                modified.min(now)
            } else {
                now
            },
            technical: None,
            probed: false,
        };
        self.unsettled.remove(inside);
        let item = Item::new((self.index, &self.root), record);
        if here.is_some() {
            Verdict::Changed(item)
        } else if is_twin || known.places.contains(inside) {
            Verdict::Arrival(item)
        } else {
            Verdict::New(item)
        }
    }
}

pub fn version(size: u64, modified: io::Result<SystemTime>) -> Version {
    Version {
        size,
        modified: modified.map_or(0, to_nanos),
    }
}

pub fn version_of(metadata: &Metadata) -> Version {
    version(metadata.len(), metadata.modified())
}

/// Whether other programs removed what a folder just listed. A link to nothing is still there.
fn was_removed(error: &walkdir::Error) -> bool {
    let is_missing = |error: &io::Error| error.kind() == ErrorKind::NotFound;
    error.io_error().is_some_and(is_missing)
        && error.path().is_some_and(|path| {
            let there = std::fs::symlink_metadata(path);
            there.is_err_and(|error| is_missing(&error))
        })
}

/// The root itself may be hidden, nothing in it.
fn is_left_out(entry: &DirEntry) -> bool {
    let name = entry.file_name();
    entry.depth() > 0
        && (name.as_encoded_bytes().starts_with(b".") || TRASH.iter().any(|trash| name == *trash))
}

fn is_film(entry: &DirEntry) -> bool {
    entry.file_type().is_file() && film_type(&entry.file_name().to_string_lossy()).is_some()
}
