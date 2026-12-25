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
use std::time::{Duration, Instant, SystemTime};

use super::catalogue::{Catalogue, FolderId, Item, Node, ROOTS_OWN, Version, set_available};
use super::probe::Technical;
use crate::link::MediaId;

/// A copy takes over the links of its original if it isn't older than this when the original goes. The links of older
/// duplicates may be the ones in use.
const FRESH_COPY: Duration = Duration::from_secs(24 * 60 * 60);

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
    /// The inode of the folder it was seen in, if that was where the root's disk should be mounted and not that disk.
    pub stray: Option<u64>,
    pub technical: Option<Arc<Technical>>,
    pub probed: bool,
    /// Since when reading it fails, or tells no duration.
    pub failing: Option<SystemTime>,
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
    /// Whether a video may lie where it couldn't look.
    pub is_blind: bool,
}

/// The same beside what was known.
struct Seen {
    folder: FolderId,
    began: Instant,
    /// Where they were, the way they were.
    present: Vec<MediaId>,
    lost: Vec<MediaId>,
    /// Those of the lost whose place can't be read.
    hidden: HashSet<MediaId>,
    /// New or changed ones.
    files: BTreeMap<PathBuf, File>,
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
    /// Its place can't be read or is left out, so it may well be there still.
    hidden: bool,
}

impl Candidate {
    /// Orders by when it was seen last.
    fn last_seen(&self) -> (bool, Option<SystemTime>) {
        (self.gone.is_none(), self.gone)
    }
}

/// A file that isn't explained by a known video, as far as an edit or a copy leaves it.
pub struct Loose {
    path: PathBuf,
    size: u64,
    node: Option<Node>,
}

impl Loose {
    fn new((path, file): (&PathBuf, &File)) -> Self {
        Self {
            path: path.clone(),
            size: file.version.size,
            node: file.node,
        }
    }

    fn is_like(&self, size: u64, node: Option<Node>) -> bool {
        size == self.size || node.is_some() && node == self.node
    }
}

/// A lost or gone video, as it was at a place where a new file is.
struct Former {
    id: MediaId,
    file: Loose,
    /// The start of the last scan that found it.
    seen: Option<Instant>,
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
        let state = &mut self.roots[root];
        (state.device, state.is_blind) = (Some(sight.folder.0), sight.is_blind);
        let seen = self.compare(root, sight);
        self.roots[root].loose = seen.files.iter().map(Loose::new).collect();
        if self.is_disk(root, &seen) {
            self.finish_disk(root, seen, now, &mut done);
        } else {
            self.finish_other_folder(root, seen, now, &mut done);
        }
        self.release_places(root, &mut done);
        self.forget(now, remember, &mut done);
        self.wake_waiting(root, &mut done);
        done
    }

    fn compare(&self, root: usize, sight: Sight) -> Seen {
        let mut files = sight.files;
        let mut seen = Seen {
            folder: sight.folder,
            began: sight.began,
            present: Vec::new(),
            lost: Vec::new(),
            hidden: HashSet::new(),
            files: BTreeMap::new(),
        };
        for id in self.ids_in(root) {
            let item = &self.items[&id];
            let is_here = |file: &File| file.version == item.version && file.node == item.node;
            if files.get(&item.inside).is_some_and(is_here) {
                files.remove(&item.inside);
                seen.present.push(id);
                continue;
            }
            let mut folders = item.inside.ancestors();
            if !sight.unreadable.is_empty() && folders.any(|f| sight.unreadable.contains(f)) {
                seen.hidden.insert(id);
            }
            seen.lost.push(id);
        }
        let files = files.into_iter().filter(|(_, file)| file.item.is_some());
        seen.files = files.collect();
        seen
    }

    /// Whether the root's own disk was looked at, and not the folder it is mounted on or another disk.
    fn is_disk(&self, root: usize, seen: &Seen) -> bool {
        // Some disks get another number at every start.
        let is_same = |known: FolderId| known.1 == seen.folder.1;
        if self.roots[root].folder.is_none_or(is_same) {
            return true;
        }
        let mut disks: HashSet<MediaId> = self.ids_in(root).into_iter().collect();
        disks.retain(|id| self.items[id].stray.is_none());
        // With all of its videos left out nothing tells.
        let mut ignored = self.ignored.values();
        if disks.is_empty() && ignored.any(|item| item.root_index == root) {
            return false;
        }
        let pairs = self.recognise(root, seen);
        let node = |id: &MediaId| self.items.get(id).and_then(|item| item.node);
        let present = seen.present.iter().map(|id| (id, node(id)));
        let moved = pairs.iter().map(|(id, path)| (id, seen.files[path].node));
        let found = present.chain(moved).filter(|(id, _)| disks.contains(id));
        let found: Vec<_> = found.collect();
        // Copies have inodes of their own, so a few of them prove nothing.
        let is_itself =
            |(id, there): &(&MediaId, Option<Node>)| there.is_some() && *there == node(id);
        found.iter().any(is_itself) || found.len() * 2 >= disks.len()
    }

    fn finish_disk(&mut self, root: usize, mut seen: Seen, now: SystemTime, done: &mut Finished) {
        let pairs = self.recognise(root, &seen);
        self.settle_known(pairs, &mut seen, None, done);
        self.hand_over(&mut seen.lost, now, done);
        self.roots[root].waits = false;
        // Without a folder that was the root before, or in another one, nothing is a new version of what was there. The
        // same goes for what was seen in another folder since.
        let is_new = self.roots[root].folder.is_none();
        let items = &self.items;
        let unrelated = |id: &mut MediaId| is_new || items[id].stray.is_some();
        for id in seen.lost.extract_if(.., unrelated).collect::<Vec<_>>() {
            self.lose(id, now, done);
        }
        if is_new {
            self.vacate(root, done);
        }
        let former = self.at_old_places(root, &seen);
        self.doubt(root, &former, &seen.files);
        self.wait_for_unfinished(&mut seen);
        let twins = self.ask_about_twins(root, &seen.files, done);
        if !is_new {
            self.replace(root, &mut seen, former, &twins, done);
        }
        self.settle_rest(seen.lost, seen.files, None, now, done);

        let state = &mut self.roots[root];
        done.changed |= !std::mem::replace(&mut state.available, true);
        (state.looked, state.off_since) = (Some(seen.began), None);
    }

    /// Everything that the disk holds, or that was seen in yet another folder, stays as it is and keeps its place.
    fn finish_other_folder(
        &mut self,
        root: usize,
        mut seen: Seen,
        now: SystemTime,
        done: &mut Finished,
    ) {
        let stray = Some(seen.folder.1);
        let mut kept = HashSet::new();
        for id in self.ids_in(root) {
            if let Some(item) = self.items.get_mut(&id)
                && item.stray != stray
            {
                kept.insert(id);
                done.changed |= set_available(item, false);
            }
        }
        seen.present.retain(|id| !kept.contains(id));
        seen.lost.retain(|id| !kept.contains(id));
        let is_free = |path: &Path| self.at(root, path).is_none_or(|item| item.stray == stray);
        seen.files.retain(|path, _| is_free(path));

        let pairs = self.recognise(root, &seen);
        self.settle_known(pairs, &mut seen, stray, done);
        self.roots[root].waits = false;
        self.wait_for_unfinished(&mut seen);
        self.ask_about_twins(root, &seen.files, done);
        self.settle_rest(seen.lost, seen.files, stray, now, done);
        self.switch_off(root, seen.began, done);
    }

    /// Those that were found, in their places or in new ones, and those whose place can't be read.
    fn settle_known(
        &mut self,
        pairs: Vec<(MediaId, PathBuf)>,
        seen: &mut Seen,
        stray: Option<u64>,
        done: &mut Finished,
    ) {
        for id in &seen.present {
            self.found(*id, stray, done);
        }
        let recognised: HashSet<MediaId> = pairs.iter().map(|(id, _)| *id).collect();
        seen.lost.retain(|id| !recognised.contains(id));
        // All leave their old places before any takes its new one.
        let moved: Vec<(Item, Record, bool)> = pairs
            .into_iter()
            .filter_map(|(id, path)| {
                let item = seen.files.remove(&path)?.item?;
                let was_gone = self.gone.contains_key(&id);
                Some((item, self.take(id)?, was_gone))
            })
            .collect();
        for (mut item, video, was_gone) in moved {
            if !was_gone {
                item.appeared = video.appeared;
            }
            item.stray = stray;
            item.take_over(video);
            self.insert(item, done);
        }
        let hidden = &seen.hidden;
        for id in seen.lost.extract_if(.., |id| hidden.contains(id)) {
            if let Some(item) = self.items.get_mut(&id) {
                done.changed |= set_available(item, false);
            }
        }
    }

    /// What is left is gone, or new.
    fn settle_rest(
        &mut self,
        lost: Vec<MediaId>,
        files: BTreeMap<PathBuf, File>,
        stray: Option<u64>,
        now: SystemTime,
        done: &mut Finished,
    ) {
        for id in lost {
            self.lose(id, now, done);
        }
        for mut item in files.into_values().filter_map(|file| file.item) {
            item.stray = stray;
            self.add(item, done);
        }
    }

    /// The root's entries stay, marked unavailable.
    pub fn root_gone(&mut self, root: usize) -> Finished {
        let mut done = Finished::default();
        for id in self.ids_in(root) {
            if let Some(item) = self.items.get_mut(&id) {
                set_available(item, false);
            }
        }
        self.switch_off(root, Instant::now(), &mut done);
        self.wake_waiting(root, &mut done);
        done
    }

    fn switch_off(&mut self, root: usize, looked: Instant, done: &mut Finished) {
        let state = &mut self.roots[root];
        state.missed = Some(looked);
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

    /// Puts together the lost, gone and left out videos and the files, by the best evidence first.
    fn recognise(&self, root: usize, seen: &Seen) -> Vec<(MediaId, PathBuf)> {
        let files = &seen.files;
        if files.is_empty() {
            return Vec::new();
        }
        let sizes: HashSet<u64> = files.values().map(|file| file.version.size).collect();
        let mut videos: HashMap<u64, Vec<Candidate>> = HashMap::new();
        let missing = seen.lost.iter().map(|id| {
            let item = &self.items[id];
            Candidate {
                id: *id,
                version: item.version,
                node: item.node,
                place: Some(item.inside.clone()),
                gone: None,
                hidden: seen.hidden.contains(id),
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
        let ignored = self.ignored.values().map(|item| Candidate {
            id: item.id,
            version: item.version,
            node: self.node_in(root, Some(item.root_index), item.node),
            place: None,
            gone: None,
            hidden: true,
        });
        for video in missing.chain(gone).chain(ignored) {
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
            let read = own.probed.then_some((own.technical, own.failing));
            item.take_over(video);
            item.other_links.push((own.id, own.link_name));
            item.other_links.extend(own.other_links);
            if let Some((technical, failing)) = read {
                (item.technical, item.probed, item.failing) = (technical, true, failing);
            }
            done.touched.insert(copy);
            self.insert(item, done);
        }
    }

    /// While a file is written, what was at its place stays listed.
    fn wait_for_unfinished(&self, seen: &mut Seen) {
        let files = &mut seen.files;
        seen.lost.retain(|id| {
            let there = files.get(&self.items[id].inside);
            there.is_none_or(|file| self.is_complete(file))
        });
        files.retain(|_, file| self.is_complete(file));
    }

    /// The new files that may be known videos, moved here or copied. The scan of such a video's root shows whether it is
    /// missing there.
    fn ask_about_twins(
        &self,
        root: usize,
        files: &BTreeMap<PathBuf, File>,
        done: &mut Finished,
    ) -> HashSet<PathBuf> {
        let mut twins = HashSet::new();
        for (path, file) in files {
            for (id, _) in self.alike(&file.version) {
                twins.insert(path.clone());
                let Some(twin) = self.items.get(&id) else {
                    continue;
                };
                let state = &self.roots[twin.root_index];
                let was_looked = state.looked.is_some_and(|looked| looked > file.since);
                if twin.root_index != root && state.available && !was_looked {
                    done.ask.insert(twin.root_index);
                }
            }
        }
        twins
    }

    /// The new files that lie where a video of the root was that is lost or gone, and those videos.
    fn at_old_places(&self, root: usize, seen: &Seen) -> Vec<Former> {
        let mut places: HashMap<&Path, &Gone> = HashMap::new();
        for gone in self.gone.values() {
            let record = &gone.record;
            if *record.root == self.roots[root].name && seen.files.contains_key(&record.inside) {
                let latest = places.entry(&record.inside).or_insert(gone);
                if latest.since < gone.since {
                    *latest = gone;
                }
            }
        }
        let former = |path: &PathBuf| {
            let here = self
                .at(root, path)
                .filter(|item| seen.lost.contains(&item.id));
            let (id, size, node, last_seen) = match (here, places.get(path.as_path())) {
                (Some(item), _) => {
                    let last_scan = self.roots[root].looked;
                    (item.id, item.version.size, item.node, last_scan)
                }
                (None, Some(Gone { record, seen, .. })) => {
                    let node = self.node_in(root, Some(root), record.node);
                    (record.id, record.version.size, node, *seen)
                }
                (None, None) => return None,
            };
            let path = path.clone();
            Some(Former {
                id,
                file: Loose { path, size, node },
                seen: last_seen,
            })
        };
        seen.files.keys().filter_map(former).collect()
    }

    /// Notes the places where something hints that the old video is still somewhere, or that the new file is another
    /// known one. The hint lasts until the new file is decided, since a video that is moved again may be missed later.
    fn doubt(&mut self, root: usize, former: &[Former], files: &BTreeMap<PathBuf, File>) {
        let is_doubtful = |old: &&Former| {
            let path = &old.file.path;
            let new = Loose::new((path, &files[path]));
            self.is_known_elsewhere(root, old.id, &old.file)
                || self.is_loose_elsewhere(root, &old.file)
                || self.is_known_elsewhere(root, old.id, &new)
        };
        let doubtful = former.iter().filter(is_doubtful);
        let doubtful: Vec<_> = doubtful.map(|old| old.file.path.clone()).collect();
        let known = &mut self.roots[root].doubtful;
        known.retain(|path| files.contains_key(path));
        known.extend(doubtful);
    }

    /// A new file at a video's place is that video in another version, but only if nothing hints that the video is still
    /// somewhere: a link that ends does less harm than one that plays another video.
    fn replace(
        &mut self,
        root: usize,
        seen: &mut Seen,
        former: Vec<Former>,
        twins: &HashSet<PathBuf>,
        done: &mut Finished,
    ) {
        let (files, lost) = (&mut seen.files, &mut seen.lost);
        let mut replaced = Vec::new();
        let mut waiting = Vec::new();
        for old in former {
            let (id, path) = (old.id, old.file.path);
            let Some(file) = files.get(&path) else {
                continue;
            };
            if twins.contains(&path) || self.roots[root].doubtful.contains(&path) {
                continue;
            }
            match self.elsewhere(root, old.seen, file.since) {
                Elsewhere::No => replaced.push((id, path)),
                Elsewhere::Ask(roots) => {
                    done.ask.extend(roots);
                    waiting.push((id, path));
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

    /// Whether a known video other than `id` may be the same file as this one of `root`, edited or copied with a time of
    /// its own.
    fn is_known_elsewhere(&self, root: usize, id: MediaId, file: &Loose) -> bool {
        let others = self.items.values().chain(self.ignored.values());
        let mut others = others.filter(|item| item.id != id);
        others.any(|item| {
            let node = self.node_in(root, Some(item.root_index), item.node);
            file.is_like(item.version.size, node)
        })
    }

    /// The same of the files that no video explains, wherever they were seen last.
    fn is_loose_elsewhere(&self, root: usize, file: &Loose) -> bool {
        let mut roots = self.roots.iter().enumerate();
        roots.any(|(index, state)| {
            state.loose.iter().any(|other| {
                let node = self.node_in(root, Some(index), other.node);
                (index != root || other.path != file.path) && file.is_like(other.size, node)
            })
        })
    }

    /// Just like a video we know, down to the time, it is complete too.
    fn is_complete(&self, file: &File) -> bool {
        file.is_settled
            || self
                .alike(&file.version)
                .any(|(_, version)| version == file.version)
    }

    /// Whether a video that isn't where it was in `root` may be in another root. `seen` is the last scan that found it,
    /// `since` when another file was first at its place.
    fn elsewhere(&self, root: usize, seen: Option<Instant>, since: Instant) -> Elsewhere {
        if self.roots.iter().any(|root| root.is_blind) {
            return Elsewhere::Perhaps;
        }
        let mut ask = BTreeSet::new();
        for (index, other) in self.roots.iter().enumerate() {
            if index == root {
                continue;
            }
            if !other.available && (seen.is_none() || other.off_since >= seen) {
                // It may have gone with that disk.
                return Elsewhere::Perhaps;
            }
            // A disk that was off may be back, with the video on it.
            let looked = if other.available {
                other.looked
            } else {
                other.missed
            };
            if looked.is_none_or(|looked| looked <= since) {
                ask.insert(index);
            }
        }
        if ask.is_empty() {
            Elsewhere::No
        } else {
            Elsewhere::Ask(ask)
        }
    }
}

enum Elsewhere {
    No,
    /// These roots have to be looked at first.
    Ask(BTreeSet<usize>),
    /// On a disk that went away meanwhile, or where nobody could look.
    Perhaps,
}
