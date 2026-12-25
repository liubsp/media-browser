//! Keeps the tables of the catalogue in step: what is there, what is gone, and by what each is found.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::catalogue::{Catalogue, Item, Version, set_available};
use super::identity::{Finished, Gone, Record};
use crate::link::MediaId;

/// 2026: a clock that says less wasn't set yet, as in small computers that just started.
const CLOCK_IS_SET: Duration = Duration::from_secs(1_767_225_600);

impl Catalogue {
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

    pub fn at(&self, root: usize, inside: &Path) -> Option<&Arc<Item>> {
        self.items.get(self.roots[root].paths.get(inside)?)
    }

    pub fn ids_in(&self, root: usize) -> Vec<MediaId> {
        self.roots[root].paths.values().copied().collect()
    }

    /// It is where it was.
    pub fn found(&mut self, id: MediaId, stray: Option<u64>, done: &mut Finished) {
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

    pub fn lose(&mut self, id: MediaId, now: SystemTime, done: &mut Finished) {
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
    pub fn take(&mut self, id: MediaId) -> Option<Record> {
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
    pub fn release_places(&mut self, root: usize, done: &mut Finished) {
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

    /// The root is another folder than before: nothing there is a new version of what was at the same place.
    pub fn vacate(&mut self, root: usize, done: &mut Finished) {
        for (id, gone) in &mut self.gone {
            let record = &mut gone.record;
            if *record.root == self.roots[root].name && !record.inside.as_os_str().is_empty() {
                record.inside = PathBuf::new();
                done.touched.insert(*id);
            }
        }
    }

    /// A copy of a video that is gone, which answers for its links.
    pub fn copy_of(&self, id: MediaId) -> Option<&Arc<Item>> {
        let alike = self.alike(&self.gone.get(&id)?.record.version);
        let copies = alike.filter_map(|(id, _)| self.items.get(&id));
        copies.max_by_key(|item| (item.available, item.appeared, item.id))
    }

    pub fn forget(&mut self, now: SystemTime, remember: Duration, done: &mut Finished) {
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
            let copy = self.copy_of(id).map(|copy| copy.id);
            let gone = self.take(id);
            done.touched.insert(id);
            // Its links go on for as long as the copy is there.
            if let (Some(copy), Some(gone)) = (copy, gone)
                && let Some(item) = self.items.get_mut(&copy)
            {
                let item = Arc::make_mut(item);
                item.other_links.push((gone.id, gone.link_name));
                item.other_links.extend(gone.other_links);
                let record = item.record();
                self.index(&record);
                done.touched.insert(copy);
            }
        }
    }
}
