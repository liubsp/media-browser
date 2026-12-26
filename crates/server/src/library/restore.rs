//! The catalogue a start begins with.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::available_parallelism;
use std::time::SystemTime;

use super::catalogue::{Catalogue, Item, RootState, from_nanos};
use super::identity::{Finished, Gone, Record};
use super::ignored::Rules;
use super::store::links;
use super::store::readings::Readings;
use crate::settings::Root;

/// The catalogue as the store knew it, and what isn't stored that way. The videos of a root that isn't in the settings
/// any more count as gone from now on, so that they are recognised under another root's name.
pub fn restore(
    roots: &[Root],
    stored: &links::Stored,
    read: &Readings,
) -> anyhow::Result<(Catalogue, Finished)> {
    let now = SystemTime::now();
    let state = |root: &Root| {
        let path: PathBuf = root.path.components().collect();
        let path = path.to_string_lossy().into_owned();
        let row = stored.roots.iter().find(|row| row.name == root.name);
        let rules = row.map(|row| row.rules.clone()).unwrap_or_default();
        let row = row.filter(|row| row.path == path);
        RootState {
            name: root.name.clone(),
            path,
            rules: Arc::new(Rules::new(&root.path, rules)),
            is_stored: true,
            available: true,
            folder: row.map(|row| (row.device as u64, row.inode as u64)),
            device: row.map(|row| row.device as u64),
            paths: HashMap::new(),
            looked: None,
            unread: BTreeMap::new(),
            loose: Vec::new(),
            doubtful: HashSet::new(),
            off_since: None,
            missed: None,
            waits: false,
            shut: HashSet::new(),
            cleared: HashMap::new(),
        }
    };
    let mut catalogue = Catalogue {
        is_new: stored.videos.is_empty(),
        roots: roots.iter().map(state).collect(),
        items: HashMap::new(),
        gone: HashMap::new(),
        ignored: HashMap::new(),
        others: HashMap::new(),
        by_size: HashMap::new(),
        ended: HashSet::new(),
        leaving: HashSet::new(),
    };
    let mut touched = Finished::default();

    let mut videos = Vec::new();
    for row in &stored.videos {
        let mut record = row.record()?;
        if row.has_ended() {
            catalogue.ended.insert(record.id);
            continue;
        }
        read.complete(&mut record);
        videos.push((record, row.gone.map(from_nanos)));
    }
    // Two videos can't lie at one place: only the one that came last can be there.
    videos.sort_by_key(|(video, _)| (std::cmp::Reverse(video.appeared), video.id));
    let mut places = HashSet::new();
    let mut present = Vec::new();
    for (record, gone) in videos {
        let root = roots.iter().position(|root| root.name == *record.root);
        match (root, gone) {
            (Some(index), None) if places.insert((index, record.inside.clone())) => {
                present.push((index, record));
            }
            (_, gone) => {
                if gone.is_none() {
                    touched.touched.insert(record.id);
                }
                catalogue.index(&record);
                let gone = Gone {
                    since: gone.unwrap_or(now),
                    seen: None,
                    record,
                };
                catalogue.gone.insert(gone.record.id, gone);
            }
        }
    }
    // Names are read again at every start, so that a better recogniser takes effect. It is the slow part.
    let threads = available_parallelism().map_or(1, usize::from);
    let share = present.len().div_ceil(threads).max(1);
    let restore =
        |(index, record): &(usize, Record)| Item::new((*index, &roots[*index]), record.clone());
    let items: Vec<Item> = std::thread::scope(|scope| {
        let parts: Vec<_> = present
            .chunks(share)
            .map(|part| scope.spawn(move || part.iter().map(restore).collect::<Vec<_>>()))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap_or_default())
            .collect()
    });
    let mut unchanged = Finished::default();
    for item in items {
        catalogue.insert(item, &mut unchanged);
    }
    for root in 0..roots.len() {
        catalogue.hide(root, &mut unchanged);
    }
    Ok((catalogue, touched))
}
