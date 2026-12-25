//! Whether a new file at a video's place is that video in another version, or there is doubt.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::catalogue::{Catalogue, Node};
use super::identity::{File, Finished, Gone, Seen};
use crate::link::MediaId;

/// Editing a video, such as its tags, changes its size by no more than this, or by a hundredth.
const EDIT: u64 = 1 << 20;

/// A file that isn't explained by a known video, as far as an edit or a copy leaves it.
pub struct Loose {
    path: PathBuf,
    size: u64,
    node: Option<Node>,
}

impl Loose {
    pub fn new((path, file): (&PathBuf, &File)) -> Self {
        Self {
            path: path.clone(),
            size: file.version.size,
            node: file.node,
        }
    }

    /// Whether it may be a file of this size and inode, edited or copied.
    fn is_like(&self, size: u64, node: Option<Node>) -> bool {
        size == self.size || self.is_edit_of(size, node)
    }

    /// The inode alone proves nothing: most disks of Linux give that of a deleted file to the next new one.
    fn is_edit_of(&self, size: u64, node: Option<Node>) -> bool {
        let most = EDIT.max(size.max(self.size) / 100);
        node.is_some() && node == self.node && size.abs_diff(self.size) <= most
    }
}

/// A lost or gone video, as it was at a place where a new file is.
pub(super) struct Former {
    id: MediaId,
    file: Loose,
    /// The start of the last scan that found it.
    seen: Option<Instant>,
}

enum Elsewhere {
    No,
    /// These roots have to be looked at first.
    Ask(BTreeSet<usize>),
    /// On a disk that went away meanwhile.
    Perhaps,
    /// Where the server can't look.
    Unread,
}

impl Catalogue {
    /// The new files that lie where a video of the root was that is lost or gone, and those videos.
    pub(super) fn at_old_places(&self, root: usize, seen: &Seen) -> Vec<Former> {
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
    pub(super) fn doubt(
        &mut self,
        root: usize,
        former: &[Former],
        files: &BTreeMap<PathBuf, File>,
    ) {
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
    pub(super) fn replace(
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
        let mut is_unread = false;
        for old in former {
            let Some(file) = files.get(&old.file.path) else {
                continue;
            };
            if twins.contains(&old.file.path) || self.roots[root].doubtful.contains(&old.file.path)
            {
                continue;
            }
            let elsewhere = self.elsewhere(root, &old, file);
            let (id, path) = (old.id, old.file.path);
            match elsewhere {
                Elsewhere::No => replaced.push((id, path)),
                Elsewhere::Ask(roots) => {
                    done.ask.extend(roots);
                    waiting.push((id, path));
                }
                Elsewhere::Perhaps => {}
                Elsewhere::Unread => is_unread = true,
            }
        }
        if is_unread {
            self.blame(root, done);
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

    /// Notes the folders for which a link in `root` ended, each once.
    fn blame(&mut self, root: usize, done: &mut Finished) {
        for (index, state) in self.roots.iter_mut().enumerate() {
            if index != root && !state.available {
                continue;
            }
            for (folder, is_named) in &mut state.unread {
                if !std::mem::replace(is_named, true) {
                    done.blamed.push((index, folder.clone()));
                }
            }
        }
    }

    /// Whether a video that isn't the file at its place in `root` any more may be somewhere the scans don't see.
    fn elsewhere(&self, root: usize, old: &Former, new: &File) -> Elsewhere {
        // While a video exists on a disk, no other file there gets its inode. So this is the video itself, unless it
        // was moved to another disk.
        let is_itself = old.file.is_edit_of(new.version.size, new.node);
        // It may have been moved or copied to any root, not only within its own.
        let mut roots = self.roots.iter().enumerate();
        let is_unread = roots
            .any(|(index, state)| (index == root || state.available) && !state.unread.is_empty());
        if is_unread && !is_itself {
            return Elsewhere::Unread;
        }
        let (seen, since) = (old.seen, new.since);
        let mut ask = BTreeSet::new();
        for (index, other) in self.roots.iter().enumerate() {
            if index == root {
                continue;
            }
            if !other.available && !is_itself && (seen.is_none() || other.off_since >= seen) {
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
