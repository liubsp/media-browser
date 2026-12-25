//! Keeps a video's link. Players remember where a video stopped by its whole link, so once a video was listed, its id
//! and the name in its link stay for as long as the video exists, wherever it is moved and whatever it is called.
//!
//! After every scan of a root, the videos without a file and the files without a video are put together, by the best
//! evidence there is:
//!
//! 1. the same inode, size and time: the same file, whatever its name;
//! 2. the same place, size and time;
//! 3. the same size, and the same time or one as near as disks with coarse times leave it.
//!
//! Then a video that is left hands its links to a copy that was made shortly before; else a new file at its place
//! replaces it, if the video can't be anywhere else. A link never goes to a file that may be another video: where the
//! evidence fits several videos, the files get links of their own.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::catalogue::{Catalogue, FolderId, Item, Node, ROOTS_OWN, Version, set_available};
use super::probe::Technical;
use crate::link::MediaId;

/// A copy takes over the links of its original if it isn't older than this when the original goes. The links of older
/// duplicates may be the ones in use.
const FRESH_COPY: Duration = Duration::from_secs(24 * 60 * 60);

/// 2026: a clock that says less wasn't set yet, as in small computers that just started.
const CLOCK_IS_SET: Duration = Duration::from_secs(1_767_225_600);

/// What is kept of a file, on the disk too.
#[derive(Clone, Debug)]
pub struct Record {
    pub id: MediaId,
    pub link_name: String,
    /// Links it was given as a copy, before it took over those of its original.
    pub other_links: Vec<(MediaId, String)>,
    pub root: Arc<str>,
    /// Empty for a video that is gone and whose place another has taken since.
    pub inside: PathBuf,
    pub version: Version,
    pub node: Option<Node>,
    pub added: SystemTime,
    /// When it was first seen; 1970 for what a new library began with, where nothing tells which of several copies came
    /// first.
    pub listed: SystemTime,
    /// When it last came from elsewhere, or came back.
    pub appeared: SystemTime,
    /// Whether it lies where the root's disk should be mounted, and not on that disk.
    pub stray: bool,
    pub technical: Option<Arc<Technical>>,
    pub probed: bool,
}

pub struct Gone {
    pub record: Record,
    pub since: SystemTime,
    /// The begin of the last scan that saw it, if that was since the start.
    pub seen: Option<Instant>,
}

/// What a whole scan of a root saw.
pub struct Sight {
    pub began: Instant,
    pub folder: FolderId,
    pub files: HashMap<PathBuf, File>,
    /// Folders and files that couldn't be read.
    pub unreadable: HashSet<PathBuf>,
}

pub struct File {
    pub version: Version,
    pub node: Option<Node>,
    /// Since when it has been the way it is.
    pub since: Instant,
    /// Whether that is long enough to believe that nobody writes to it any more.
    pub is_settled: bool,
    /// It as a new video, unless it is the one known at its place.
    pub item: Option<Item>,
}

/// What came of a scan.
#[derive(Default)]
pub struct Finished {
    /// Videos to write down again, or to forget if they are none any more.
    pub touched: BTreeSet<MediaId>,
    /// Whether anything visible changed.
    pub changed: bool,
    /// Roots to scan now, since they decide about videos of others.
    pub ask: BTreeSet<usize>,
}

/// A video that may be one of the files.
struct Candidate {
    id: MediaId,
    version: Version,
    node: Option<Node>,
    /// Where it was, if that was in the scanned root.
    place: Option<PathBuf>,
    /// None for one that only this scan misses.
    gone: Option<SystemTime>,
    /// Its place can't be read, so it may well be there still.
    hidden: bool,
}

impl Candidate {
    /// Orders by when it was seen last.
    fn last_seen(&self) -> (bool, Option<SystemTime>) {
        (self.gone.is_none(), self.gone)
    }
}

/// Whether a video may be the file at a place, and whether that needs to hold for one video alone.
type Evidence = (fn(&Candidate, &Path, &File) -> bool, bool);

const EVIDENCE: [Evidence; 3] = [
    (
        |video, _, file| {
            video.node.is_some() && video.node == file.node && video.version == file.version
        },
        false,
    ),
    (
        |video, path, file| {
            video.place.as_deref() == Some(path) && video.version.is_like(&file.version)
        },
        false,
    ),
    (
        |video, _, file| {
            let is_like = file.is_settled && video.version.is_like(&file.version);
            !video.hidden && (video.version == file.version || is_like)
        },
        true,
    ),
];

impl Catalogue {
    /// Decides which videos the files of a whole scan are.
    pub fn finish_scan(&mut self, root: usize, sight: Sight, remember: Duration) -> Finished {
        let now = SystemTime::now();
        let mut done = Finished::default();
        self.roots[root].device = Some(sight.folder.0);
        let mut files = sight.files;
        let (mut present, mut lost, mut hidden) = (Vec::new(), Vec::new(), HashSet::new());
        for id in self.ids_in(root) {
            let item = &self.items[&id];
            let is_here = |file: &File| file.version == item.version && file.node == item.node;
            if files.get(&item.inside).is_some_and(is_here) {
                files.remove(&item.inside);
                present.push(id);
                continue;
            }
            let mut folders = item.inside.ancestors();
            if !sight.unreadable.is_empty() && folders.any(|f| sight.unreadable.contains(f)) {
                hidden.insert(id);
            }
            lost.push(id);
        }
        let mut files: BTreeMap<PathBuf, File> = files
            .into_iter()
            .filter(|(_, file)| file.item.is_some())
            .collect();
        let mut pairs = self.recognise(root, &lost, &hidden, &files);

        let is_disks = |id: &MediaId| {
            let item = self.items.get(id);
            item.is_some_and(|item| item.root_index == root && !item.stray)
        };
        let is_other_folder = self.roots[root]
            .folder
            .is_some_and(|known| known != sight.folder);
        let mut seen = present.iter().chain(pairs.iter().map(|(id, _)| id));
        // Some disks get another number at every start, but then their videos are there.
        let is_mounted =
            !is_other_folder || seen.any(is_disks) || !self.ids_in(root).iter().any(is_disks);
        if !is_mounted {
            // Everything the disk holds stays as it is, and keeps its place.
            files.retain(|path, _| self.at(root, path).is_none_or(|item| item.stray));
            pairs.retain(|(_, path)| files.contains_key(path));
        }

        for id in present {
            self.found(id, !is_mounted, &mut done);
        }
        let recognised: HashSet<MediaId> = pairs.iter().map(|(id, _)| *id).collect();
        lost.retain(|id| !recognised.contains(id));
        // All leave their old places before any takes its new one.
        let moved: Vec<(Item, Record, bool)> = pairs
            .into_iter()
            .filter_map(|(id, path)| {
                let item = files.remove(&path)?.item?;
                let was_gone = self.gone.contains_key(&id);
                Some((item, self.take(id)?, was_gone))
            })
            .collect();
        for (mut item, video, was_gone) in moved {
            if !was_gone {
                item.appeared = video.appeared;
            }
            item.stray = !is_mounted;
            item.take_over(video);
            self.insert(item, &mut done);
        }

        for id in &lost {
            let is_kept = hidden.contains(id) || !is_mounted && !self.items[id].stray;
            if is_kept && let Some(item) = self.items.get_mut(id) {
                done.changed |= set_available(item, false);
            }
        }
        lost.retain(|id| !hidden.contains(id) && (is_mounted || self.items[id].stray));
        if is_mounted {
            self.hand_over(&mut lost, now, &mut done);
        }
        self.settle_places(root, &mut files, &mut lost, is_mounted, &mut done);
        for id in lost {
            self.lose(id, now, &mut done);
        }
        for (_, file) in files {
            if let Some(mut item) = file.item {
                item.stray = !is_mounted;
                self.add(item, &mut done);
            }
        }

        self.release_places(root, &mut done);
        self.forget(now, remember, &mut done);
        if is_mounted {
            let state = &mut self.roots[root];
            done.changed |= !std::mem::replace(&mut state.available, true);
            (state.looked, state.off_since) = (Some(sight.began), None);
        } else {
            self.switch_off(root, &mut done);
        }
        self.wake_waiting(root, &mut done);
        done
    }

    /// The root's entries stay, marked unavailable.
    pub fn root_gone(&mut self, root: usize) -> Finished {
        let mut done = Finished::default();
        for id in self.ids_in(root) {
            if let Some(item) = self.items.get_mut(&id) {
                set_available(item, false);
            }
        }
        self.switch_off(root, &mut done);
        self.wake_waiting(root, &mut done);
        done
    }

    fn switch_off(&mut self, root: usize, done: &mut Finished) {
        let state = &mut self.roots[root];
        done.changed |= std::mem::replace(&mut state.available, false);
        state.off_since.get_or_insert_with(Instant::now);
        state.waits = false;
    }

    /// Others may have waited for what is known of this root now.
    fn wake_waiting(&self, root: usize, done: &mut Finished) {
        let roots = self.roots.iter().enumerate();
        let waiting = roots.filter(|(index, state)| *index != root && state.waits);
        done.ask.extend(waiting.map(|(index, _)| index));
    }

    /// A file that is no known video.
    pub fn add(&mut self, mut item: Item, done: &mut Finished) {
        let is_free = |id: &MediaId| {
            !self.items.contains_key(id)
                && !self.gone.contains_key(id)
                && !self.others.contains_key(id)
        };
        // The id of its path may belong to a video that was there before and has moved.
        let mut ids = (0..).map(|n| MediaId::nth(&item.root, &item.inside, n));
        if let Some(id) = ids.find(is_free) {
            item.id = id;
            item.link_name.clone_from(&item.file_name);
            self.insert(item, done);
        }
    }

    /// Puts together the lost and gone videos and the files, by the best evidence first.
    fn recognise(
        &self,
        root: usize,
        lost: &[MediaId],
        hidden: &HashSet<MediaId>,
        files: &BTreeMap<PathBuf, File>,
    ) -> Vec<(MediaId, PathBuf)> {
        if files.is_empty() {
            return Vec::new();
        }
        let sizes: HashSet<u64> = files.values().map(|file| file.version.size).collect();
        let mut videos: HashMap<u64, Vec<Candidate>> = HashMap::new();
        let missing = lost.iter().map(|id| {
            let item = &self.items[id];
            Candidate {
                id: *id,
                version: item.version,
                node: item.node,
                place: Some(item.inside.clone()),
                gone: None,
                hidden: hidden.contains(id),
            }
        });
        let gone = self
            .gone
            .values()
            .map(|Gone { record, since, .. }| Candidate {
                id: record.id,
                version: record.version,
                node: self.node_in(root, self.root_named(&record.root), record.node),
                place: (*record.root == self.roots[root].name).then(|| record.inside.clone()),
                gone: Some(*since),
                hidden: false,
            });
        for video in missing.chain(gone) {
            if sizes.contains(&video.version.size) {
                videos.entry(video.version.size).or_default().push(video);
            }
        }
        for alike in videos.values_mut() {
            alike.sort_by_key(|video| video.id);
        }

        let mut pairs = Vec::new();
        let mut open: Vec<(&PathBuf, &File)> = files.iter().collect();
        for (fits, only_one) in EVIDENCE {
            open.retain(|(path, file)| {
                let Some(alike) = videos.get_mut(&file.version.size) else {
                    return true;
                };
                // The video that was there last comes before a duplicate of it that went long ago.
                let fitting = alike.iter().enumerate();
                let fitting: Vec<_> = fitting
                    .filter(|(_, video)| fits(video, path, file))
                    .map(|(at, video)| ((video.last_seen(), video.version == file.version), at))
                    .collect();
                let Some(newest) = fitting.iter().map(|(seen, _)| *seen).max() else {
                    return true;
                };
                let mut newest = fitting.iter().filter(|(seen, _)| *seen == newest);
                let first = newest.next();
                if only_one && newest.next().is_some() {
                    return true;
                }
                if let Some((_, at)) = first {
                    pairs.push((alike.remove(*at).id, (*path).clone()));
                }
                false
            });
        }
        pairs
    }

    fn root_named(&self, name: &str) -> Option<usize> {
        self.roots.iter().position(|root| root.name == name)
    }

    /// The node of a video in the root `of`, as a file in `root` would have it.
    fn node_in(&self, root: usize, of: Option<usize>, node: Option<Node>) -> Option<Node> {
        let (device, inode) = node?;
        if of == Some(root) {
            return node;
        }
        let device = match device {
            ROOTS_OWN => self.roots[of?].device?,
            device => device,
        };
        let is_own = self.roots[root].device == Some(device);
        Some((if is_own { ROOTS_OWN } else { device }, inode))
    }

    /// Moving a folder between disks copies all of it before it deletes anything, so a scan in between lists the copy
    /// as a video of its own. Once the original goes, the copy is that video. Its own link goes on answering.
    fn hand_over(&mut self, lost: &mut Vec<MediaId>, now: SystemTime, done: &mut Finished) {
        let mut pairs = Vec::new();
        for video in lost.iter().filter_map(|id| self.items.get(id)) {
            let alike = self.alike(&video.version).map(|(id, _)| id);
            let alike: Vec<&Arc<Item>> = alike.filter_map(|id| self.items.get(&id)).collect();
            let is_lost = |item: &Item| lost.contains(&item.id);
            let is_fresh = |item: &Item| {
                // A clock that was set back makes nothing old.
                let age = now.duration_since(item.appeared).unwrap_or_default();
                item.appeared >= video.listed && age < FRESH_COPY
            };
            let is_itself = |item: &Item| {
                let node = self.node_in(video.root_index, Some(item.root_index), item.node);
                node.is_some() && node == video.node && item.version == video.version
            };
            // Which of several lost videos something is a copy of shows only by its inode.
            let is_only = alike.iter().filter(|item| is_lost(item)).count() == 1;
            let copies = alike
                .into_iter()
                .filter(|item| !is_lost(item) && is_fresh(item) && (is_only || is_itself(item)));
            // The newest is the one it was moved to. One on a disk that is away will be back.
            let copy = copies.min_by_key(|item| {
                let is_other_time = item.version != video.version;
                let evidence = (!is_itself(item), is_other_time, !item.available);
                (evidence, Reverse(item.appeared), item.id)
            });
            pairs.extend(copy.map(|copy| (video.id, copy.id)));
        }
        for (id, copy) in pairs {
            // Another lost video, as near to it in time, may have taken it.
            let Some(mut item) = self.items.get(&copy).map(|item| Item::clone(item)) else {
                continue;
            };
            let (Some(video), Some(own)) = (self.take(id), self.take(copy)) else {
                continue;
            };
            lost.retain(|lost| *lost != id);
            let read = own.probed.then_some(own.technical);
            item.take_over(video);
            item.other_links.push((own.id, own.link_name));
            item.other_links.extend(own.other_links);
            if let Some(technical) = read {
                (item.technical, item.probed) = (technical, true);
            }
            done.touched.insert(copy);
            self.insert(item, done);
        }
    }

    /// Leaves in `files` those that are new videos, and in `lost` the videos that are gone. A new file at a video's
    /// place is that video in another version, if the video can't be anywhere else.
    fn settle_places(
        &mut self,
        root: usize,
        files: &mut BTreeMap<PathBuf, File>,
        lost: &mut Vec<MediaId>,
        is_mounted: bool,
        done: &mut Finished,
    ) {
        self.roots[root].waits = false;
        // While a file is written, what was at its place stays listed.
        lost.retain(|id| {
            let there = files.get(&self.items[id].inside);
            there.is_none_or(|file| self.is_complete(file))
        });
        files.retain(|_, file| self.is_complete(file));
        if files.is_empty() {
            return;
        }

        let mut places: HashMap<PathBuf, &Gone> = HashMap::new();
        for gone in self.gone.values() {
            let record = &gone.record;
            if *record.root == self.roots[root].name && files.contains_key(&record.inside) {
                let latest = places.entry(record.inside.clone()).or_insert(gone);
                if latest.since < gone.since {
                    *latest = gone;
                }
            }
        }
        let mut open: HashMap<u64, Vec<Version>> = HashMap::new();
        for file in files.values() {
            open.entry(file.version.size)
                .or_default()
                .push(file.version);
        }
        let is_open = |version: &Version| {
            let alike = open.get(&version.size).into_iter().flatten();
            alike.into_iter().any(|other| version.is_like(other))
        };
        let last_scan = self.roots[root].looked;
        let mut replaced = Vec::new();
        let mut waiting = Vec::new();
        for (path, file) in &*files {
            let mut is_other_video = false;
            for (id, _) in self.alike(&file.version) {
                is_other_video = true;
                // It may be that video, moved here: then the scan of its root shows that it is missing there.
                let Some(twin) = self.items.get(&id) else {
                    continue;
                };
                let state = &self.roots[twin.root_index];
                let was_looked = state.looked.is_some_and(|looked| looked > file.since);
                if twin.root_index != root && state.available && !was_looked {
                    done.ask.insert(twin.root_index);
                }
            }
            if !is_mounted {
                continue;
            }
            let here = self.at(root, path).filter(|item| lost.contains(&item.id));
            let video = match (here, places.get(path)) {
                (Some(item), _) => (item.id, item.version, last_scan),
                (None, Some(gone)) => (gone.record.id, gone.record.version, gone.seen),
                (None, None) => continue,
            };
            let (id, version, seen) = video;
            if is_other_video || is_open(&version) {
                continue;
            }
            match self.elsewhere(root, seen, file.since) {
                Elsewhere::No => replaced.push((id, path.clone())),
                Elsewhere::Ask(roots) => {
                    done.ask.extend(roots);
                    waiting.push((id, path.clone()));
                }
                Elsewhere::Perhaps => {}
            }
        }

        for (id, path) in waiting {
            self.roots[root].waits = true;
            files.remove(&path);
            lost.retain(|lost| *lost != id);
        }
        for (id, path) in replaced {
            lost.retain(|lost| *lost != id);
            let item = files.remove(&path).and_then(|file| file.item);
            if let Some(mut item) = item
                && let Some(video) = self.take(id)
            {
                item.take_over(video);
                self.insert(item, done);
            }
        }
    }

    /// Just like a video we know, down to the time, it is complete too.
    fn is_complete(&self, file: &File) -> bool {
        file.is_settled
            || self
                .alike(&file.version)
                .any(|(_, version)| version == file.version)
    }

    /// All videos that a file with this version may be, those that are gone included.
    pub fn alike(&self, version: &Version) -> impl Iterator<Item = (MediaId, Version)> {
        let same_size = self.by_size.get(&version.size).into_iter().flatten();
        let versions = same_size.filter_map(|id| {
            let here = self.items.get(id).map(|item| item.version);
            let version = here.or_else(|| Some(self.gone.get(id)?.record.version))?;
            Some((*id, version))
        });
        versions.filter(|(_, other)| version.is_like(other))
    }

    /// Whether a video that isn't where it was in `root` may be in another root. `seen` is the last scan that found it,
    /// `since` when another file was first at its place.
    fn elsewhere(&self, root: usize, seen: Option<Instant>, since: Instant) -> Elsewhere {
        let mut ask = BTreeSet::new();
        for (index, other) in self.roots.iter().enumerate() {
            if index == root {
                continue;
            }
            if other.available {
                if other.looked.is_none_or(|looked| looked <= since) {
                    ask.insert(index);
                }
            } else if seen.is_none() || other.off_since >= seen {
                // It may have gone with that disk.
                return Elsewhere::Perhaps;
            }
        }
        if ask.is_empty() {
            Elsewhere::No
        } else {
            Elsewhere::Ask(ask)
        }
    }

    pub fn at(&self, root: usize, inside: &Path) -> Option<&Arc<Item>> {
        self.items.get(self.roots[root].paths.get(inside)?)
    }

    fn ids_in(&self, root: usize) -> Vec<MediaId> {
        self.roots[root].paths.values().copied().collect()
    }

    /// It is where it was.
    fn found(&mut self, id: MediaId, stray: bool, done: &mut Finished) {
        let Some(item) = self.items.get_mut(&id) else {
            return;
        };
        done.changed |= set_available(item, true);
        if item.stray != stray {
            Arc::make_mut(item).stray = stray;
            done.touched.insert(id);
        }
    }

    pub fn insert(&mut self, item: Item, done: &mut Finished) {
        done.changed = true;
        done.touched.insert(item.id);
        let paths = &mut self.roots[item.root_index].paths;
        paths.insert(item.inside.clone(), item.id);
        self.index(&item.record());
        self.items.insert(item.id, Arc::new(item));
    }

    fn lose(&mut self, id: MediaId, now: SystemTime, done: &mut Finished) {
        let seen = self
            .items
            .get(&id)
            .and_then(|item| self.roots[item.root_index].looked);
        if let Some(record) = self.take(id) {
            done.changed = true;
            done.touched.insert(id);
            self.index(&record);
            let gone = Gone {
                record,
                since: now,
                seen,
            };
            self.gone.insert(id, gone);
        }
    }

    /// Takes a video out, whether it is there or gone.
    fn take(&mut self, id: MediaId) -> Option<Record> {
        let record = if let Some(gone) = self.gone.remove(&id) {
            gone.record
        } else {
            let item = self.items.remove(&id)?;
            let paths = &mut self.roots[item.root_index].paths;
            // Another video may lie there by now.
            if paths.get(&item.inside) == Some(&id) {
                paths.remove(&item.inside);
            }
            item.record()
        };
        let size = record.version.size;
        if let Some(alike) = self.by_size.get_mut(&size) {
            alike.remove(&id);
            if alike.is_empty() {
                self.by_size.remove(&size);
            }
        }
        for (other, _) in &record.other_links {
            self.others.remove(other);
        }
        Some(record)
    }

    /// Finds a video, there or gone, by its size and its other links.
    pub fn index(&mut self, video: &Record) {
        self.by_size
            .entry(video.version.size)
            .or_default()
            .insert(video.id);
        for (other, _) in &video.other_links {
            self.others.insert(*other, video.id);
        }
    }

    /// Where another video came to lie, a video that is gone has no claim any more: what comes there next replaces the
    /// other.
    fn release_places(&mut self, root: usize, done: &mut Finished) {
        let new = done.touched.iter().filter_map(|id| self.items.get(id));
        let new = new.filter(|item| item.root_index == root);
        let places: HashSet<&Path> = new.map(|item| item.inside.as_path()).collect();
        if places.is_empty() {
            return;
        }
        for (id, gone) in &mut self.gone {
            let record = &mut gone.record;
            if *record.root == self.roots[root].name && places.contains(&*record.inside) {
                record.inside = PathBuf::new();
                done.touched.insert(*id);
            }
        }
    }

    fn forget(&mut self, now: SystemTime, remember: Duration, done: &mut Finished) {
        let is_set = |time: SystemTime| time >= UNIX_EPOCH + CLOCK_IS_SET;
        let mut expired = Vec::new();
        for (id, gone) in &mut self.gone {
            if is_set(now) && !is_set(gone.since) {
                gone.since = now;
                done.touched.insert(*id);
            }
            let age = now.duration_since(gone.since);
            if age.is_ok_and(|age| age > remember) {
                expired.push(*id);
            }
        }
        for id in expired {
            self.take(id);
            done.touched.insert(id);
        }
    }
}

enum Elsewhere {
    No,
    /// These roots have to be looked at first.
    Ask(BTreeSet<usize>),
    /// On a disk that went away meanwhile.
    Perhaps,
}
