//! A new file at a video's place: another version of it, which keeps its link.

use std::collections::{BTreeSet, HashMap};
use std::fs::{File, Metadata};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::{Arc, Mutex};

use media_browser_server::library::Options;

use crate::shelf::{Shelf, quick};

const FILM: &str = "Media/Brazil.1985.mkv";
const MIB: u64 = 1 << 20;

/// Gives a freed inode to the next new file, as the usual disks of Linux do and those of a Mac don't.
#[derive(Clone, Default)]
pub struct Inodes(Arc<Mutex<Table>>);

#[derive(Default)]
struct Table {
    /// By the real one.
    given: HashMap<u64, u64>,
    free: BTreeSet<u64>,
}

impl Inodes {
    pub fn of(&self, file: &Metadata) -> u64 {
        let real = file.ino();
        *self.0.lock().unwrap().given.get(&real).unwrap_or(&real)
    }

    /// The new file gets the lowest free one.
    pub fn give(&self, path: &Path) {
        let real = path.metadata().unwrap().ino();
        let mut table = self.0.lock().unwrap();
        let next = table.given.len() as u64 + 1;
        let lowest = table.free.pop_first().unwrap_or(next);
        table.given.insert(real, lowest);
    }

    /// Of a file that is no more.
    pub fn free(&self, file: &Metadata) {
        let inode = self.of(file);
        self.0.lock().unwrap().free.insert(inode);
    }

    fn options(&self) -> Options {
        let inodes = self.clone();
        Options {
            node: Box::new(move |file| Some((file.dev(), inodes.of(file)))),
            ..quick()
        }
    }
}

/// A season and a film, on a disk that gives freed inodes again.
struct Disk {
    shelf: Shelf,
    inodes: Inodes,
}

impl Disk {
    fn new() -> Self {
        let disk = Self {
            shelf: Shelf::new(&["Media"]),
            inodes: Inodes::default(),
        };
        disk.put(FILM, 90 * MIB);
        for n in 1..=8 {
            disk.put(&episode(n), (100 + 3 * n) * MIB);
        }
        disk
    }

    /// As programs do that copy: under another name first.
    fn put(&self, path: &str, size: u64) {
        let path = self.shelf.path(path);
        let unfinished = self.shelf.path("Media/.unfinished");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(&unfinished).unwrap().set_len(size).unwrap();
        self.inodes.give(&unfinished);
        let old = path.metadata();
        std::fs::rename(unfinished, path).unwrap();
        if let Ok(old) = old {
            self.inodes.free(&old);
        }
    }

    fn remove(&self, path: &str) {
        self.inodes.free(&self.shelf.path(path).metadata().unwrap());
        self.shelf.remove(path);
    }
}

fn episode(n: u64) -> String {
    format!("Media/Dark/Season 1/Dark S01E0{n}.mkv")
}

fn better(n: u64) -> u64 {
    (400 + 20 * n) * MIB
}

#[tokio::test]
async fn a_season_replaced_by_better_versions_keeps_its_links() {
    for are_deleted_first in [false, true] {
        let disk = Disk::new();
        let library = disk.shelf.open_with(disk.inodes.options()).await;
        let links = || (1..=8).map(|n| disk.shelf.link(&library, &episode(n)));
        let before: Vec<String> = links().collect();
        if are_deleted_first {
            (1..=8).for_each(|n| disk.remove(&episode(n)));
        }
        for n in [3, 1, 2, 4, 5, 6, 7, 8] {
            disk.put(&episode(n), better(n));
        }
        library.rescan().await;
        library.rescan().await;
        assert_eq!(links().collect::<Vec<_>>(), before, "{are_deleted_first}");
    }
}

#[tokio::test]
async fn a_new_film_with_the_inode_of_a_replaced_one_takes_nothing_from_it() {
    let disk = Disk::new();
    let library = disk.shelf.open_with(disk.inodes.options()).await;
    let before = disk.shelf.link(&library, FILM);
    disk.put(FILM, better(1));
    disk.put("Media/Contact.1997.mkv", better(9));
    library.rescan().await;
    library.rescan().await;
    assert_eq!(disk.shelf.link(&library, FILM), before);
}
