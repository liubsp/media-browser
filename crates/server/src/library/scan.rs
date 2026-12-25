//! Looks through a root for videos, and tells which of them are complete.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::Notify;
use walkdir::{DirEntry, WalkDir};

use super::catalogue::{FolderId, Item, Node, Version, file_name, from_nanos, to_nanos};
use super::identity::{File, Record, Sight};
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
    /// Files that aren't listed the way they are.
    pending: HashMap<PathBuf, Pending>,
    /// The last scan's problems, so that each is logged once.
    reported: HashSet<String>,
}

struct Walk {
    sight: Sight,
    /// Whether something was gone between being listed and being looked at.
    met_removal: bool,
    problems: HashSet<String>,
}

/// What decides about showing files during a scan, as it was when the scan began.
struct Known {
    /// When the scan began.
    now: SystemTime,
    /// When what it finds appeared.
    appeared: SystemTime,
    /// Whether the root was never scanned before.
    is_first: bool,
    /// Whether new files are certain to lie on the root's disk.
    is_mounted: bool,
    /// Where films that are gone were, in this root.
    places: HashSet<PathBuf>,
}

#[derive(Clone, Copy)]
struct Pending {
    version: Version,
    /// When the system noted the last change, which a program can't set back as it can the file's time.
    changed: (i64, i64),
    since: Instant,
    /// Whether it still has to be looked at again.
    is_open: bool,
}

impl Pending {
    fn new(metadata: &Metadata) -> Self {
        Self {
            version: version(metadata),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            since: Instant::now(),
            is_open: true,
        }
    }

    fn is_same(&self, other: &Self) -> bool {
        self.version == other.version && self.changed == other.changed
    }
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
            pending: HashMap::new(),
            reported: HashSet::new(),
        }
    }

    /// Looks at everything in the root.
    pub fn scan(&mut self) {
        let started = Instant::now();
        let mut walks = 0;
        let walk = loop {
            let folder = match self.look_at_root() {
                Ok(folder) => folder,
                Err(error) => return self.inner.root_gone(self.index, &error.to_string()),
            };
            let walk = self.walk(folder);
            walks += 1;
            // A disk that goes in the middle takes its files with it one by one.
            let is_same = self.look_at_root().is_ok_and(|now| now == folder);
            if is_same && (!walk.met_removal || walks == WALKS) {
                break walk;
            }
            if walks == WALKS {
                return self.inner.root_gone(self.index, "its disk changes");
            }
        };
        for problem in walk.problems.difference(&self.reported) {
            tracing::warn!("the root {:?}: {problem}", self.root.name);
        }
        self.reported = walk.problems;
        let files = &walk.sight.files;
        self.pending.retain(|path, _| files.contains_key(path));
        let videos = files.len();
        self.inner
            .scanned(self.index, walk.sight, self.options.remember);
        let took = started.elapsed();
        tracing::debug!("the root {:?}: {videos} videos in {took:?}", self.root.name);
    }

    /// Goes through all folders. Files that are certain to be new films are shown on the way.
    fn walk(&mut self, folder: FolderId) -> Walk {
        let known = self.known(folder);
        let mut walk = Walk {
            sight: Sight {
                began: Instant::now(),
                folder,
                files: HashMap::new(),
                unreadable: HashSet::new(),
            },
            met_removal: false,
            problems: HashSet::new(),
        };
        let mut new = Vec::new();
        let mut shown: Option<Instant> = None;
        let entries = WalkDir::new(&self.root.path).follow_links(true).into_iter();
        for entry in entries.filter_entry(|entry| !is_left_out(entry)) {
            self.progress.fetch_add(1, Ordering::Relaxed);
            let (path, metadata) = match entry {
                Ok(entry) => {
                    if entry.file_type().is_dir() {
                        (self.options.on_folder)(entry.path());
                    }
                    if !is_film(&entry) {
                        continue;
                    }
                    let metadata = std::fs::metadata(entry.path());
                    let path = entry.into_path();
                    let metadata = metadata.map_err(|error| {
                        let said = format!("{}: {error}", path.display());
                        (error.kind(), said)
                    });
                    (Some(path), metadata)
                }
                Err(error) => {
                    let kind = error.io_error().map_or(ErrorKind::Other, io::Error::kind);
                    let path = error.path().map(Path::to_owned);
                    (path, Err((kind, error.to_string())))
                }
            };
            // Without a path it could be anywhere.
            let inside = path
                .as_deref()
                .and_then(|path| path.strip_prefix(&self.root.path).ok());
            let inside = inside.unwrap_or(Path::new("")).to_owned();
            match metadata {
                Ok(metadata) => {
                    let mut file = self.look_at(&inside, &metadata, &known);
                    if self.is_surely_new(&inside, &file, &known) {
                        new.extend(file.item.take());
                    }
                    walk.sight.files.insert(inside, file);
                }
                Err((ErrorKind::NotFound, _)) if path.as_deref().is_some_and(is_gone) => {
                    walk.met_removal = true;
                }
                Err((_, problem)) => {
                    walk.sight.unreadable.insert(inside);
                    walk.problems.insert(problem);
                }
            }
            if !new.is_empty() && shown.is_none_or(|shown| shown.elapsed() > SHOW_EVERY) {
                self.show(std::mem::take(&mut new), folder);
                shown = Some(Instant::now());
            }
        }
        self.show(new, folder);
        walk
    }

    /// Unless the disk went meanwhile: then they may lie where it was mounted.
    fn show(&mut self, new: Vec<Item>, folder: FolderId) {
        if !new.is_empty() && self.look_at_root().is_ok_and(|now| now == folder) {
            self.inner.add(new);
        }
    }

    fn known(&self, folder: FolderId) -> Known {
        let catalogue = self.inner.read();
        let gone = catalogue.gone.values().map(|gone| &gone.record);
        let gone_here = gone.filter(|record| *record.root == self.root.name);
        let state = &catalogue.roots[self.index];
        let is_first = state.folder.is_none();
        let now = SystemTime::now();
        Known {
            now,
            appeared: if catalogue.is_new && state.looked.is_none() {
                UNIX_EPOCH
            } else {
                now
            },
            is_first,
            is_mounted: state.folder.is_none_or(|known| known == folder),
            places: gone_here.map(|record| record.inside.clone()).collect(),
        }
    }

    /// A new or changed file has to stay the same for long enough before it counts as complete. In a library seen for the
    /// first time the time of its last change is believed instead, so that thousands of old files don't wait.
    fn look_at(&mut self, inside: &Path, metadata: &Metadata, known: &Known) -> File {
        let version = version(metadata);
        let node = self.options.inodes.then(|| node(metadata));
        let here = self
            .inner
            .read()
            .at(self.index, inside)
            .map(|item| (item.version, item.node));
        if here == Some((version, node)) {
            self.pending.remove(inside);
            return File {
                version,
                node,
                since: Instant::now(),
                is_settled: true,
                item: None,
            };
        }

        let settle = self.options.settle;
        let now = known.now;
        let modified = from_nanos(version.modified);
        let is_old = now.duration_since(modified).is_ok_and(|age| age >= settle);
        let fresh = Pending::new(metadata);
        let pending = self.pending.entry(inside.to_owned()).or_insert(fresh);
        if !pending.is_same(&fresh) {
            *pending = fresh;
        }
        let is_settled =
            pending.since.elapsed() >= settle || known.is_first && here.is_none() && is_old;
        pending.is_open = !is_settled;

        let record = Record {
            id: MediaId::new(&self.root.name, inside),
            link_name: file_name(inside),
            other_links: Vec::new(),
            root: self.root.name.as_str().into(),
            inside: inside.to_owned(),
            version,
            node,
            // A new or lost database would otherwise call the whole library new.
            added: if known.is_first {
                modified.min(now)
            } else {
                now
            },
            listed: known.appeared,
            appeared: known.appeared,
            stray: false,
            technical: None,
            probed: false,
        };
        File {
            version,
            node,
            since: pending.since,
            is_settled,
            item: Some(Item::new((self.index, &self.root), record)),
        }
    }

    /// Everything else is decided once the whole root was seen.
    fn is_surely_new(&self, inside: &Path, file: &File, known: &Known) -> bool {
        let catalogue = self.inner.read();
        known.is_mounted
            && file.is_settled
            && !known.places.contains(inside)
            && catalogue.at(self.index, inside).is_none()
            && catalogue.alike(&file.version).next().is_none()
    }

    /// Looks again at the files that may have settled by now. What they are shows only beside all others.
    pub fn look_again(&mut self) {
        let settle = self.options.settle;
        let mut has_settled = false;
        self.pending.retain(|inside, pending| {
            if !pending.is_open || pending.since.elapsed() < settle {
                return true;
            }
            self.progress.fetch_add(1, Ordering::Relaxed);
            // One that is gone is the next scan's business.
            let Ok(metadata) = std::fs::metadata(self.root.path.join(inside)) else {
                return false;
            };
            let now = Pending::new(&metadata);
            if pending.is_same(&now) {
                has_settled = true;
            } else {
                *pending = now;
            }
            true
        });
        if has_settled {
            self.scan();
        }
    }

    /// When to call `look_again`.
    pub fn next_look(&self) -> Option<Instant> {
        let open = self.pending.values().filter(|pending| pending.is_open);
        Some(open.map(|pending| pending.since).min()? + self.options.settle)
    }

    /// Which folder the root is now, watched from here on.
    fn look_at_root(&mut self) -> io::Result<FolderId> {
        let metadata = self.root.path.metadata()?;
        if !metadata.is_dir() {
            return Err(io::Error::other("it is not a folder"));
        }
        let folder = node(&metadata);
        if self
            .watch
            .as_ref()
            .is_none_or(|watch| watch.folder != folder)
        {
            let (name, path) = (&self.root.name, &self.root.path);
            self.watch = Some(Watch::new(name, path, folder, &self.changed));
        }
        Ok(folder)
    }
}

pub fn version(metadata: &Metadata) -> Version {
    Version {
        size: metadata.len(),
        modified: metadata.modified().map_or(0, to_nanos),
    }
}

fn node(metadata: &Metadata) -> Node {
    (metadata.dev(), metadata.ino())
}

/// Whether other programs removed what a folder just listed. A link to nothing is still there.
fn is_gone(path: &Path) -> bool {
    let there = std::fs::symlink_metadata(path);
    there.is_err_and(|error| error.kind() == ErrorKind::NotFound)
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
