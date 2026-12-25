//! A new file at a video's place: another version of it, which keeps its link.

use std::collections::{BTreeSet, HashMap};
use std::fs::{File, Metadata};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use media_browser_server::library::Options;

use crate::ignored::log;
use crate::shelf::{Shelf, quick};
use crate::support::serve_library;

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
    fn new(roots: &[&str]) -> Self {
        let disk = Self {
            shelf: Shelf::new(roots),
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
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let unfinished = path.with_file_name(".unfinished");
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
        let disk = Disk::new(&["Media"]);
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
    let disk = Disk::new(&["Media"]);
    let library = disk.shelf.open_with(disk.inodes.options()).await;
    let before = disk.shelf.link(&library, FILM);
    disk.put(FILM, better(1));
    disk.put("Media/Contact.1997.mkv", better(9));
    library.rescan().await;
    library.rescan().await;
    assert_eq!(disk.shelf.link(&library, FILM), before);
}

/// The film was copied to a disk that is away since, and the new one has its place and its inode.
#[tokio::test]
async fn the_inode_of_a_film_that_went_to_another_disk_does_not_pass_on_its_link() {
    let disk = Disk::new(&["Media", "More"]);
    disk.put("More/Dune.2021.mkv", 70 * MIB);
    let library = disk.shelf.open_with(disk.inodes.options()).await;
    let before = disk.shelf.link(&library, FILM);
    disk.put("More/Brazil.1985.mkv", 90 * MIB);
    disk.remove(FILM);
    disk.shelf.rename("More", "away");
    disk.put(FILM, better(1));
    library.rescan().await;
    library.rescan().await;
    assert_ne!(disk.shelf.link(&library, FILM), before);
}

/// In the same root and in another one.
#[tokio::test]
async fn an_edit_in_place_keeps_the_link_whatever_cannot_be_read() {
    let log = log();
    for private in ["Media/private", "More/private"] {
        let shelf = Shelf::new(&["Media", "More"]);
        for path in [FILM, "Media/Dune.2021.mkv", "Media/Gattaca.1997.mkv"] {
            shelf.add(path);
        }
        shelf.add(&format!("{private}/notes.mkv"));
        let allow = |mode| {
            let permissions = PermissionsExt::from_mode(mode);
            std::fs::set_permissions(shelf.path(private), permissions).unwrap();
        };
        allow(0o000);
        if shelf.path(private).read_dir().is_ok() {
            return; // Root may read anything.
        }
        let library = shelf.open().await;
        let link = |path| shelf.link(&library, path);
        let edited = link(FILM);
        std::fs::write(shelf.path(FILM), "with other tags").unwrap();
        library.rescan().await;
        library.rescan().await;
        assert_eq!(link(FILM), edited);
        let folder = shelf.path(private);
        let said = || {
            let mut said = log.lines(folder.to_str().unwrap());
            said.retain(|line| line.contains(".mediaignore"));
            said
        };
        assert_eq!(said(), Vec::<String>::new());

        // These may be somewhere in there.
        let server = serve_library(library.clone(), None).await;
        for path in ["Media/Dune.2021.mkv", "Media/Gattaca.1997.mkv"] {
            let replaced = link(path);
            shelf.write(path, format!("{path} in a better version"));
            library.rescan().await;
            library.rescan().await;
            assert_ne!(link(path), replaced);
            let place = replaced.strip_prefix("https://media.example").unwrap();
            let status = server.get(place, &[]).await.status;
            assert_eq!(status, StatusCode::NOT_FOUND);
        }
        assert_eq!(said().len(), 1, "{:?}", said());
        allow(0o755);
    }
}
