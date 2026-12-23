//! Keeps a film's link. Players remember where a film stopped by its whole link, so once a film was listed, its id and
//! the name in its link stay for as long as the film exists, wherever it is moved and whatever it is called.
//!
//! A film that vanished at one place and appeared at another is recognised by its size and time of change, and only if
//! no other file could be meant.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::catalogue::{Catalogue, Item, Version, set_available};
use super::probe::Technical;
use super::store::FileRow;
use crate::link::MediaId;

/// How long a film that is gone keeps its link, in case it turns up again.
const REMEMBERED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What is kept of a file, on the disk too.
#[derive(Clone, Debug)]
pub struct Record {
    pub id: MediaId,
    pub root: Arc<str>,
    pub inside: PathBuf,
    pub link_name: String,
    pub version: Version,
    pub added: SystemTime,
    pub technical: Option<Arc<Technical>>,
    pub probed: bool,
}

pub struct Gone {
    pub record: Record,
    pub since: SystemTime,
}

/// A file at a new place that may be a known film.
pub struct Arrival {
    pub item: Item,
    /// Roots that hold a film just like it. Their next scans tell whether it is still there.
    unsure: HashSet<usize>,
}

/// What a whole scan of a root saw.
#[derive(Default)]
pub struct Sight {
    pub seen: HashMap<PathBuf, Version>,
    /// Folders and files that couldn't be read.
    pub unreadable: Vec<PathBuf>,
    /// Files at new places that may be known films.
    pub arrivals: Vec<Item>,
    /// Files that changed at their old places.
    pub changed: Vec<Item>,
}

/// What became of it.
#[derive(Default)]
pub struct Finished {
    pub rows: Vec<FileRow>,
    pub forgotten: Vec<MediaId>,
    /// Whether anything visible changed.
    pub changed: bool,
    /// Roots to scan now, since an arrival waits for them.
    pub ask: Vec<usize>,
}

impl Catalogue {
    /// What a scan didn't see is gone, unless it couldn't be read.
    pub fn finish_scan(&mut self, root: usize, sight: Sight, now: SystemTime) -> Finished {
        let mut done = Finished {
            changed: !std::mem::replace(&mut self.roots[root].available, true),
            ..Finished::default()
        };
        // Films whose place another file has taken.
        let mut displaced = Vec::new();
        for id in self.ids_in(root) {
            let Some(item) = self.items.get_mut(&id) else {
                continue;
            };
            let is_below = |folder: &PathBuf| item.inside.starts_with(folder);
            match sight.seen.get(&item.inside) {
                Some(version) => {
                    if *version != item.version {
                        displaced.push(id);
                    }
                    done.changed |= set_available(item, true);
                }
                None if sight.unreadable.iter().any(is_below) => {
                    done.changed |= set_available(item, false);
                }
                None => self.lose(id, now, &mut done),
            }
        }

        self.arrivals
            .retain(|arrival| arrival.item.root_index != root);
        for item in sight.arrivals {
            let arrival = self.arrival(item);
            self.arrivals.push(arrival);
        }
        self.decide(root, displaced, sight.changed, &mut done);

        let expired = |gone: &Gone| {
            let age = now.duration_since(gone.since);
            age.is_ok_and(|age| age > REMEMBERED)
        };
        for (id, _) in self.gone.extract_if(|_, gone| expired(gone)) {
            done.forgotten.push(id);
        }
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
        done.changed = std::mem::replace(&mut self.roots[root].available, false);
        self.decide(root, Vec::new(), Vec::new(), &mut done);
        done
    }

    /// A file that is no known film.
    pub fn add(&mut self, mut item: Item, done: &mut Finished) {
        let free = |id: &MediaId| !self.items.contains_key(id) && !self.gone.contains_key(id);
        // The id of its path may belong to a film that was there before and has moved.
        let ids = (0..).map(|n| MediaId::nth(&item.root, &item.inside, n));
        if let Some(id) = ids.into_iter().find(free) {
            item.id = id;
            item.link_name.clone_from(&item.file_name);
            self.insert(item, done);
        }
    }

    /// Decides which arrivals are known films, now that `root` was looked at.
    fn decide(
        &mut self,
        root: usize,
        displaced: Vec<MediaId>,
        mut changed: Vec<Item>,
        done: &mut Finished,
    ) {
        let mut arrivals: HashMap<Version, Vec<Arrival>> = HashMap::new();
        for mut arrival in std::mem::take(&mut self.arrivals) {
            arrival.unsure.remove(&root);
            let alike = arrivals.entry(arrival.item.version).or_default();
            alike.push(arrival);
        }
        let mut homeless: HashMap<Version, Vec<MediaId>> = HashMap::new();
        if !arrivals.is_empty() {
            for (id, gone) in &self.gone {
                homeless.entry(gone.record.version).or_default().push(*id);
            }
            for id in displaced {
                homeless
                    .entry(self.items[&id].version)
                    .or_default()
                    .push(id);
            }
        }

        let mut unknown = Vec::new();
        let mut open: Vec<Version> = arrivals.keys().copied().collect();
        while let Some(version) = open.pop() {
            let mut alike = arrivals.remove(&version).unwrap_or_default();
            if alike.iter().any(|arrival| !arrival.unsure.is_empty()) {
                done.ask.extend(alike.iter().flat_map(|a| &a.unsure));
                self.arrivals.extend(alike);
                continue;
            }
            let films = homeless.entry(version).or_default();
            let mut pairs = Vec::new();
            // Back where it was: that one is certain, whatever else is like it.
            alike.retain_mut(|arrival| {
                let at_home = |id: &MediaId| {
                    let gone = self.gone.get(id).map(|gone| &gone.record);
                    gone.is_some_and(|g| {
                        g.root == arrival.item.root && g.inside == arrival.item.inside
                    })
                };
                let Some(at) = films.iter().position(at_home) else {
                    return true;
                };
                pairs.push((arrival.item.clone(), films.swap_remove(at)));
                false
            });
            if alike.len() == 1 && films.len() == 1 {
                pairs.extend(alike.pop().map(|a| a.item).zip(films.pop()));
            }
            unknown.extend(alike);

            for (mut item, id) in pairs {
                let Some(film) = self.take(id) else { continue };
                // Whatever lies at its old place now is a file of its own.
                if let Some(at) = changed
                    .iter()
                    .position(|c| c.root == film.root && c.inside == film.inside)
                {
                    let arrival = self.arrival(changed.swap_remove(at));
                    let version = arrival.item.version;
                    arrivals.entry(version).or_default().push(arrival);
                    open.push(version);
                }
                item.id = film.id;
                item.link_name = film.link_name;
                item.added = film.added;
                item.technical = film.technical;
                item.probed = film.probed;
                self.insert(item, done);
            }
        }

        self.add_unknown(unknown, done);
        for mut item in changed {
            let known = self.at(item.root_index, &item.inside).cloned();
            let Some(known) = known else {
                self.add(item, done);
                continue;
            };
            item.id = known.id;
            item.link_name.clone_from(&known.link_name);
            item.added = known.added;
            // What was read of the version before is shown until the new one is read.
            item.technical.clone_from(&known.technical);
            self.insert(item, done);
        }
        done.ask.sort_unstable();
        done.ask.dedup();
    }

    /// Arrivals that are no film we know. One at the place of a film that is gone replaces it, and takes over its link.
    fn add_unknown(&mut self, unknown: Vec<Arrival>, done: &mut Finished) {
        if unknown.is_empty() {
            return;
        }
        let places = self.gone.values().map(|gone| {
            let record = &gone.record;
            ((Arc::clone(&record.root), record.inside.clone()), record.id)
        });
        let places: HashMap<(Arc<str>, PathBuf), MediaId> = places.collect();
        for Arrival { mut item, unsure } in unknown {
            let place = (Arc::clone(&item.root), item.inside.clone());
            let Some(&id) = places.get(&place) else {
                self.add(item, done);
                continue;
            };
            let version = self.gone[&id].record.version;
            if self.arrivals.iter().any(|a| a.item.version == version) {
                // The film itself may be the one that still waits.
                self.arrivals.push(Arrival { item, unsure });
            } else if let Some(film) = self.take(id) {
                item.id = film.id;
                item.link_name = film.link_name;
                self.insert(item, done);
            }
        }
    }

    fn arrival(&self, item: Item) -> Arrival {
        let alike = self.items.values().filter(|known| {
            known.version == item.version
                && known.root_index != item.root_index
                && self.roots[known.root_index].available
        });
        let unsure = alike.map(|known| known.root_index).collect();
        Arrival { item, unsure }
    }

    pub fn at(&self, root: usize, inside: &Path) -> Option<&Arc<Item>> {
        self.items.get(self.roots[root].paths.get(inside)?)
    }

    fn ids_in(&self, root: usize) -> Vec<MediaId> {
        self.roots[root].paths.values().copied().collect()
    }

    fn insert(&mut self, item: Item, done: &mut Finished) {
        done.changed = true;
        done.rows.push(FileRow::new(&item.record(), None));
        let paths = &mut self.roots[item.root_index].paths;
        paths.insert(item.inside.clone(), item.id);
        self.items.insert(item.id, Arc::new(item));
    }

    fn lose(&mut self, id: MediaId, now: SystemTime, done: &mut Finished) {
        if let Some(record) = self.take(id) {
            done.changed = true;
            done.rows.push(FileRow::new(&record, Some(now)));
            self.gone.insert(id, Gone { record, since: now });
        }
    }

    /// Takes a film out, whether it is there or gone.
    fn take(&mut self, id: MediaId) -> Option<Record> {
        if let Some(gone) = self.gone.remove(&id) {
            return Some(gone.record);
        }
        let item = self.items.remove(&id)?;
        self.roots[item.root_index].paths.remove(&item.inside);
        Some(item.record())
    }
}
