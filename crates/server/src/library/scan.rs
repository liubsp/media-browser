//! Looks through a root for videos, and tells which of them are complete.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::Notify;

use super::catalogue::{FolderId, Item, Node, ROOTS_OWN, Version, file_name, from_nanos, to_nanos};
use super::identity::{File, Record, Sight};
use super::ignored::{Rules, RulesFile};
use super::walk::{self, Met};
use super::watch::{About, Watch};
use super::{Inner, Options};
use crate::link::MediaId;
use crate::settings::Root;

/// New files are shown at least this often during a long scan.
const SHOW_EVERY: Duration = Duration::from_millis(200);

/// How often a scan starts over because files were removed under it.
const WALKS: usize = 3;

/// Scans one root. Everything here waits for the disk, so it runs on a thread of its own.
pub struct Scanner {
    pub inner: Arc<Inner>,
    pub options: Arc<Options>,
    pub index: usize,
    pub root: Root,
    /// Counts up while the disk answers.
    pub progress: Arc<AtomicU64>,
    pub changed: Arc<Notify>,
    watch: Option<Watch>,
    rules: RulesFile,
    /// When to look at the rules again.
    rules_due: Instant,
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
    /// The number of the root's disk.
    device: u64,
    /// When the scan began.
    now: SystemTime,
    /// When what it finds appeared.
    appeared: SystemTime,
    /// Whether the root was never scanned before.
    is_first: bool,
    /// Whether new files are certain to lie on the root's disk.
    is_mounted: bool,
    /// Where videos that are gone were, in this root.
    places: HashSet<PathBuf>,
}

#[derive(Clone, Copy)]
struct Pending {
    version: Version,
    /// When the system noted the last change, which a program can't set back as it can the file's time.
    changed: (i64, i64),
    since: Instant,
    appeared: SystemTime,
    /// Whether the first scan of the root found it.
    is_first: bool,
    /// Whether it still has to be looked at again.
    is_open: bool,
}

impl Pending {
    fn new(metadata: &Metadata, appeared: SystemTime, is_first: bool) -> Self {
        Self {
            version: version(metadata),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            since: Instant::now(),
            appeared,
            is_first,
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
            rules: RulesFile::new(&root.path),
            rules_due: Instant::now() + options.between_rules,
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
        let (is_first, was_looked_at) = {
            let state = &self.inner.read().roots[self.index];
            (state.folder.is_none(), state.looked.is_some())
        };
        if is_first && !was_looked_at {
            tracing::info!(
                "looking through the root {:?} for the first time",
                self.root.name
            );
        }
        let mut walks = 0;
        let walk = loop {
            let folder = match self.look_at_root() {
                Ok(folder) => folder,
                Err(error) => return self.inner.root_gone(self.index, &error.to_string()),
            };
            self.look_at_rules(folder);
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
        if is_first && self.last_look().is_some() {
            tracing::info!(
                "the root {:?}: {videos} videos found, which show once they stayed the same for {:?}",
                self.root.name,
                self.options.settle
            );
        }
        let took = started.elapsed();
        tracing::debug!("the root {:?}: {videos} videos in {took:?}", self.root.name);
    }

    /// Goes through all folders. Files that are certain to be new videos are shown on the way.
    fn walk(&mut self, folder: FolderId) -> Walk {
        let known = self.known(folder);
        let mut seen = Walk {
            sight: Sight {
                began: Instant::now(),
                folder,
                files: HashMap::new(),
                unreadable: HashMap::new(),
                shut: HashSet::new(),
            },
            met_removal: false,
            problems: HashSet::new(),
        };
        let mut new = Vec::new();
        let mut shown: Option<Instant> = None;
        let (root, options) = (self.root.path.clone(), Arc::clone(&self.options));
        let progress = Arc::clone(&self.progress);
        let rules = self.known_rules();
        walk::walk(&root, &rules, &options, &progress, |met| {
            match met {
                Met::Video(inside, metadata) => {
                    let mut file = self.look_at(&inside, &metadata, &known);
                    if self.is_surely_new(&inside, &file, &known) {
                        new.extend(file.item.take());
                    }
                    seen.sight.files.insert(inside, file);
                }
                Met::Removal => seen.met_removal = true,
                Met::Shut(folder) => {
                    seen.sight.shut.insert(folder);
                }
                Met::Unreadable(inside, error, is_link) => {
                    let path = root.join(&inside);
                    seen.problems.insert(format!("{}: {error}", path.display()));
                    seen.sight.unreadable.insert(inside, !is_link);
                }
            }
            if !new.is_empty() && shown.is_none_or(|shown| shown.elapsed() > SHOW_EVERY) {
                self.show(std::mem::take(&mut new), folder);
                shown = Some(Instant::now());
            }
        });
        self.show(new, folder);
        seen
    }

    /// Unless the disk went meanwhile: then they may lie where it was mounted.
    fn show(&mut self, new: Vec<Item>, folder: FolderId) {
        if !new.is_empty() && self.look_at_root().is_ok_and(|now| now == folder) {
            self.inner.add(new);
        }
    }

    fn known_rules(&self) -> Arc<Rules> {
        Arc::clone(&self.inner.read().roots[self.index].rules)
    }

    /// Lets the root's rules count if they changed, and says whether they did.
    fn look_at_rules(&mut self, folder: FolderId) -> bool {
        self.rules_due = Instant::now() + self.options.between_rules;
        let is_own = {
            let state = &self.inner.read().roots[self.index];
            state.folder.is_none_or(|known| known.1 == folder.1)
        };
        // The folder below a disk that isn't mounted, or another disk, says nothing about this one's rules.
        if !is_own {
            self.rules.read_again();
            return false;
        }
        let known = self.known_rules();
        let Some(text) = self.rules.new_text(&known.text, &self.options) else {
            return false;
        };
        if self.look_at_root().ok() != Some(folder) {
            self.rules.read_again();
            return false;
        }
        self.inner
            .set_rules(self.index, Rules::new(&self.root.path, text));
        true
    }

    fn known(&self, folder: FolderId) -> Known {
        let catalogue = self.inner.read();
        let gone = catalogue.gone.values().map(|gone| &gone.record);
        let gone_here = gone.filter(|record| *record.root == self.root.name);
        let state = &catalogue.roots[self.index];
        let is_first = state.folder.is_none();
        let now = SystemTime::now();
        Known {
            device: folder.0,
            now,
            appeared: if catalogue.is_new && state.looked.is_none() {
                UNIX_EPOCH
            } else {
                now
            },
            is_first,
            is_mounted: state.folder.is_none_or(|known| known.1 == folder.1),
            places: gone_here.map(|record| record.inside.clone()).collect(),
        }
    }

    /// A new or changed file has to stay the same for long enough before it counts as complete. Its time says nothing:
    /// the clock of a network disk may be minutes behind ours.
    fn look_at(&mut self, inside: &Path, metadata: &Metadata, known: &Known) -> File {
        let version = version(metadata);
        let node = (self.options.node)(metadata).map(|(device, inode)| {
            let is_own = device == known.device;
            (if is_own { ROOTS_OWN } else { device }, inode)
        });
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
        let fresh = Pending::new(metadata, known.appeared, known.is_first);
        let pending = self.pending.entry(inside.to_owned()).or_insert(fresh);
        if !pending.is_same(&fresh) {
            *pending = fresh;
        }
        let is_settled = pending.since.elapsed() >= settle;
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
            added: if pending.is_first {
                modified.min(now)
            } else {
                now
            },
            listed: pending.appeared,
            appeared: pending.appeared,
            stray: None,
            technical: None,
            probed: false,
            failing: None,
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
            && !catalogue.roots[self.index].cleared.contains_key(inside)
    }

    /// Looks at the rules, and again at the files that may have settled by now. What they are shows only beside all
    /// others.
    pub fn look_again(&mut self) {
        if Instant::now() >= self.rules_due {
            self.rules_due = Instant::now() + self.options.between_rules;
            let is_available = self.inner.read().roots[self.index].available;
            self.progress.fetch_add(1, Ordering::Relaxed);
            if is_available
                && let Ok(folder) = self.look_at_root()
                && self.look_at_rules(folder)
            {
                self.scan();
            }
        }
        let settle = self.options.settle;
        let mut has_settled = false;
        self.pending.retain(|inside, pending| {
            if !pending.is_open || pending.since.elapsed() < settle {
                return true;
            }
            self.progress.fetch_add(1, Ordering::Relaxed);
            let path = self.root.path.join(inside);
            // One that is gone is the next scan's business.
            let looked = (self.options.on_disk)(&path).and_then(|()| std::fs::metadata(&path));
            let Ok(metadata) = looked else {
                return false;
            };
            let now = Pending::new(&metadata, pending.appeared, pending.is_first);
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
    pub fn next_look(&self) -> Instant {
        let open = self.pending.values().filter(|pending| pending.is_open);
        let settled = open.map(|pending| pending.since + self.options.settle);
        settled.min().unwrap_or(self.rules_due).min(self.rules_due)
    }

    /// When every file that waits now will have been looked at again.
    pub fn last_look(&self) -> Option<Instant> {
        let open = self.pending.values().filter(|pending| pending.is_open);
        Some(open.map(|pending| pending.since).max()? + self.options.settle)
    }

    /// Which folder the root is now, watched from here on.
    fn look_at_root(&mut self) -> io::Result<FolderId> {
        let metadata = self.root.path.metadata()?;
        if !metadata.is_dir() {
            return Err(io::Error::other("it is not a folder"));
        }
        let folder = (self.options.node)(&metadata).unwrap_or_else(|| node(&metadata));
        if self
            .watch
            .as_ref()
            .is_none_or(|watch| watch.folder != folder)
        {
            let (name, path) = (&self.root.name, &self.root.path);
            let (inner, index) = (Arc::clone(&self.inner), self.index);
            let about = move |inside: &Path| {
                let catalogue = inner.read();
                let state = &catalogue.roots[index];
                About {
                    // Nobody says whether it is a video or a folder.
                    is_left_out: state.rules.hide(inside) && state.rules.hide_folder(inside),
                    holds_videos: state.paths.keys().any(|video| video.starts_with(inside)),
                }
            };
            self.watch = Some(Watch::new(name, path, folder, &self.changed, about));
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

pub fn node(metadata: &Metadata) -> Node {
    (metadata.dev(), metadata.ino())
}
