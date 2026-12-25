//! Links under harder conditions: disks that go or ignore case, copies, swaps, a busy database, and requests that come
//! before the library knows of a change.

use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use media_browser_server::library::{Library, Options};

use crate::shelf::{Shelf, at, quick, until};
use crate::support::{Reply, Server, serve_library};

const ALIEN: &str = "Media/alien.1979.mkv";
const BRAZIL: &str = "Media/Brazil.1985.mkv";
const RENAMED: &str = "Media/Alien (1979).mkv";

/// Loose films, a series, and a second root.
fn shelf() -> Shelf {
    let shelf = Shelf::new(&["Media", "More"]);
    for path in [
        ALIEN,
        BRAZIL,
        "Media/severance/season 1/01.mkv",
        "More/Contact.1997.mkv",
    ] {
        shelf.add(path);
    }
    shelf
}

fn listing(library: &Library) -> Vec<(String, bool)> {
    let films = library.films();
    films
        .iter()
        .map(|film| (film.file_name.clone(), film.available))
        .collect()
}

/// Makes a copy with the time of its original, as `cp -p` does.
fn copy(shelf: &Shelf, from: &str, to: &str) {
    let time = shelf.path(from).metadata().unwrap().modified().unwrap();
    shelf.write(to, std::fs::read(shelf.path(from)).unwrap());
    shelf.set_modified(to, time);
}

async fn get(server: &Server, link: &str) -> Reply {
    server
        .get(link.strip_prefix("https://media.example").unwrap(), &[])
        .await
}

/// A stray download into the mount point is no sign that the disk's films were deleted.
#[tokio::test]
async fn a_failed_mount_with_a_new_film_in_it_keeps_the_disks_films() {
    let shelf = shelf();
    // Nothing is remembered of films that are gone, so whatever is taken for gone loses its link.
    let options = || Options {
        remember: Duration::ZERO,
        ..quick()
    };
    let mut library = shelf.open_with(options()).await;
    let first = shelf.link(&library, ALIEN);
    shelf.rename(ALIEN, RENAMED);
    library.rescan().await;
    shelf.rename("Media", "away");
    for stray in ["Media/Stray.2024.mkv", "Media/Another.2024.mkv"] {
        shelf.add(stray);
        library.rescan().await;
        library.rescan().await;
        library.close().await;
        library = shelf.open_with(options()).await;
    }
    let expected = [
        ("Alien (1979).mkv", false),
        ("Another.2024.mkv", true),
        ("Brazil.1985.mkv", false),
        ("Contact.1997.mkv", true),
        ("Stray.2024.mkv", true),
    ];
    assert_eq!(
        listing(&library),
        expected.map(|(name, there)| (name.to_owned(), there))
    );

    std::fs::remove_dir_all(shelf.path("Media")).unwrap();
    shelf.rename("away", "Media");
    library.rescan().await;
    assert_eq!(shelf.link(&library, RENAMED), first);
    assert!(listing(&library).iter().all(|(_, there)| *there));
    assert_eq!(library.films().len(), 3);
}

#[tokio::test]
async fn a_change_of_case_alone_changes_no_link() {
    let shelf = shelf();
    let library = shelf.open().await;
    let episode = "Media/severance/season 1/01.mkv";
    let before = [ALIEN, episode].map(|path| shelf.link(&library, path));
    shelf.rename(ALIEN, "Media/Alien.1979.mkv");
    shelf.rename("Media/severance", "Media/Severance");
    library.rescan().await;
    let after = ["Media/Alien.1979.mkv", "Media/Severance/season 1/01.mkv"];
    assert_eq!(after.map(|path| shelf.link(&library, path)), before);
    assert_eq!(library.films().len(), 3);
}

/// Moving a folder between disks copies all of it before it deletes anything.
#[tokio::test]
async fn a_copy_takes_over_once_its_original_goes() {
    for copied in ["More/alien.1979.mkv", "Media/Copy of alien.1979.mkv"] {
        let shelf = shelf();
        let library = shelf.open().await;
        let server = serve_library(library.clone(), None).await;
        let first = shelf.link(&library, ALIEN);
        copy(&shelf, ALIEN, copied);
        library.rescan().await;
        until(&library, |library| at(library, copied).is_some()).await;
        let own = shelf.link(&library, copied);
        assert_ne!(own, first);

        shelf.remove(ALIEN);
        library.rescan().await;
        assert_eq!(shelf.link(&library, copied), first);
        // Whoever began to watch the copy goes on, too.
        library.close().await;
        for link in [&first, &own] {
            assert_eq!(get(&server, link).await.body, ALIEN.as_bytes());
        }
        let library = shelf.open().await;
        let server = serve_library(library, None).await;
        for link in [&first, &own] {
            assert_eq!(get(&server, link).await.body, ALIEN.as_bytes(), "restarted");
        }
    }
}

#[tokio::test]
async fn a_disk_with_coarser_times_changes_no_link() {
    let shelf = shelf();
    let library = shelf.open().await;
    let first = shelf.link(&library, ALIEN);
    let moved = "More/alien.mkv";
    let time = shelf.path(ALIEN).metadata().unwrap().modified().unwrap();
    // As FAT keeps them: every other second.
    let seconds = time.duration_since(UNIX_EPOCH).unwrap().as_secs() / 2 * 2;
    copy(&shelf, ALIEN, moved);
    shelf.set_modified(moved, UNIX_EPOCH + Duration::from_secs(seconds));
    shelf.remove(ALIEN);
    library.rescan().await;
    library.rescan().await;
    assert_eq!(shelf.link(&library, moved), first);
}

#[tokio::test]
async fn a_duplicate_deleted_long_ago_is_no_rival() {
    let shelf = shelf();
    copy(&shelf, ALIEN, "Media/duplicate.mkv");
    let library = shelf.open().await;
    let first = shelf.link(&library, ALIEN);
    shelf.remove("Media/duplicate.mkv");
    library.rescan().await;
    shelf.rename(ALIEN, RENAMED);
    library.rescan().await;
    assert_eq!(shelf.link(&library, RENAMED), first);
}

#[tokio::test]
async fn films_that_swap_names_keep_their_links() {
    let shelf = shelf();
    let library = shelf.open().await;
    let before = [ALIEN, BRAZIL].map(|path| shelf.link(&library, path));
    shelf.rename(ALIEN, "Media/.between");
    shelf.rename(BRAZIL, ALIEN);
    shelf.rename("Media/.between", BRAZIL);
    library.rescan().await;
    assert_eq!(
        [BRAZIL, ALIEN].map(|path| shelf.link(&library, path)),
        before
    );
}

/// Another program that writes to the server's database, such as a backup.
struct Lock {
    shell: Child,
    input: ChildStdin,
}

impl Lock {
    fn new(shelf: &Shelf, files: &[&str]) -> Vec<Self> {
        let lock = |file: &&str| {
            let mut shell = Command::new("sqlite3")
                .arg(shelf.path(&format!("data/{file}")))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = shell.stdin.take().unwrap();
            writeln!(input, ".timeout 10000\nBEGIN IMMEDIATE;\nSELECT 'locked';").unwrap();
            let mut said = [0; 6];
            std::io::Read::read_exact(shell.stdout.as_mut().unwrap(), &mut said).unwrap();
            assert_eq!(&said, b"locked");
            Self { shell, input }
        };
        files.iter().map(lock).collect()
    }

    fn release(mut self) {
        writeln!(self.input, "COMMIT;").unwrap();
        drop(self.input);
        self.shell.wait().unwrap();
    }
}

fn databases(shelf: &Shelf) -> Vec<String> {
    let files = shelf.settings.data_dir.read_dir().unwrap();
    let names = files.map(|file| file.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.ends_with(".sqlite")).collect()
}

/// Longer than one try to write takes.
#[tokio::test]
async fn a_database_that_is_locked_for_a_while_loses_nothing() {
    let shelf = shelf();
    let library = shelf.open().await;
    until(&library, |library| {
        library.films().iter().all(|film| film.probed)
    })
    .await;
    let brazil = shelf.link(&library, BRAZIL);
    let files = databases(&shelf);
    let locks = Lock::new(
        &shelf,
        &files.iter().map(String::as_str).collect::<Vec<_>>(),
    );

    shelf.rename(BRAZIL, "Media/Brazil (1985).mkv");
    library.rescan().await;
    // One try to write ends after 5 s.
    tokio::time::sleep(Duration::from_secs(6)).await;
    locks.into_iter().for_each(Lock::release);
    shelf.write(BRAZIL, "another film");
    library.rescan().await;

    library.close().await;
    let library = shelf.open().await;
    assert_eq!(shelf.link(&library, "Media/Brazil (1985).mkv"), brazil);
    assert_ne!(shelf.link(&library, BRAZIL), brazil);
    assert_eq!(library.films().len(), 4);
}

/// Without a watch or a scan in between.
#[tokio::test]
async fn a_request_finds_a_film_that_was_just_moved() {
    let shelf = shelf();
    let gather = Duration::from_secs(3600);
    let library = shelf.open_with(Options { gather, ..quick() }).await;
    let link = shelf.link(&library, ALIEN);
    let server = serve_library(library.clone(), None).await;

    shelf.rename(ALIEN, RENAMED);
    let reply = get(&server, &link).await;
    assert_eq!(
        (reply.status, &*reply.body),
        (StatusCode::OK, ALIEN.as_bytes())
    );
    // And never plays what lies at its old place.
    shelf.rename(RENAMED, "More/Alien.mkv");
    shelf.write(RENAMED, "quite another film");
    let reply = get(&server, &link).await;
    assert_eq!(
        (reply.status, &*reply.body),
        (StatusCode::OK, ALIEN.as_bytes())
    );

    shelf.remove("More/Alien.mkv");
    let asked = Instant::now();
    assert_eq!(get(&server, &link).await.status, StatusCode::NOT_FOUND);
    assert!(asked.elapsed() < Duration::from_secs(8));
}

#[tokio::test]
async fn a_film_on_a_disk_that_is_gone_will_be_back() {
    let shelf = shelf();
    let library = shelf.open().await;
    let link = shelf.link(&library, ALIEN);
    let server = serve_library(library.clone(), None).await;
    shelf.rename("Media", "away");
    library.rescan().await;
    let status = get(&server, &link).await.status;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

/// The links can't be made again, so a file that isn't understood stops the start.
#[tokio::test]
async fn links_that_cannot_be_read_stop_the_start() {
    let shelf = shelf();
    let library = shelf.open().await;
    let first = shelf.link(&library, ALIEN);
    shelf.rename(ALIEN, RENAMED);
    library.rescan().await;
    library.close().await;

    let links = shelf.path("data/links.sqlite");
    let good = std::fs::read(&links).unwrap();
    let version = |number: u32| {
        let sql = format!("PRAGMA user_version = {number}");
        let done = Command::new("sqlite3")
            .arg(&links)
            .arg(sql)
            .status()
            .unwrap();
        assert!(done.success());
    };
    let refusal = async || {
        let opened = Library::open(&shelf.settings, quick()).await;
        format!("{:#}", opened.err().expect("it started"))
    };
    version(99);
    let reason = refusal().await;
    assert!(
        reason.contains("links.sqlite") && reason.contains("99"),
        "{reason}"
    );
    std::fs::write(&links, "no database".repeat(100)).unwrap();
    let reason = refusal().await;
    assert!(reason.contains("links.sqlite"), "{reason}");

    std::fs::write(&links, good).unwrap();
    assert_eq!(shelf.link(&shelf.open().await, RENAMED), first);
}

/// Everything else can be read again.
#[tokio::test]
async fn the_rest_of_the_database_may_go_without_harm_to_links() {
    let shelf = shelf();
    let mut library = shelf.open().await;
    let first = shelf.link(&library, ALIEN);
    let added = at(&library, ALIEN).unwrap().added;
    shelf.rename(ALIEN, RENAMED);
    library.rescan().await;
    for content in [None, Some("no database")] {
        library.close().await;
        for file in databases(&shelf) {
            if file != "links.sqlite" {
                std::fs::remove_file(shelf.path(&format!("data/{file}"))).unwrap();
                if let Some(content) = content {
                    std::fs::write(shelf.path(&format!("data/{file}")), content.repeat(100))
                        .unwrap();
                }
            }
        }
        library = shelf.open().await;
        assert_eq!(shelf.link(&library, RENAMED), first);
        assert_eq!(at(&library, RENAMED).unwrap().added, added);
    }
}

/// The time an owner sees doesn't tell of a program that writes and puts the old time back; the system's does.
#[tokio::test]
async fn a_download_that_keeps_size_and_time_is_still_waited_for() {
    let shelf = shelf();
    let settle = Duration::from_millis(1500);
    let library = shelf.open_with(Options { settle, ..quick() }).await;
    let old = SystemTime::now() - Duration::from_secs(100_000);
    let path = "Media/Reserved.2024.mkv";
    let mut last = Instant::now();
    for part in ["a...", "al..", "all."] {
        shelf.write(path, part);
        shelf.set_modified(path, old);
        last = Instant::now();
        library.rescan().await;
        tokio::time::sleep(settle * 2 / 3).await;
    }
    until(&library, |library| at(library, path).is_some()).await;
    assert!(last.elapsed() >= settle, "after {:?}", last.elapsed());
}

/// Between the look at the root and the listing of it, that is.
#[tokio::test]
async fn a_disk_that_goes_during_a_scan_keeps_its_films() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien.mkv");
    let library = shelf.open().await;
    let link = shelf.link(&library, "Media/Alien.mkv");
    library.close().await;

    let (root, away) = (shelf.path("Media"), shelf.path("away"));
    let is_there = AtomicBool::new(true);
    let on_folder = move |folder: &Path| {
        if folder == root && is_there.swap(false, Ordering::Relaxed) {
            std::fs::rename(&root, &away).unwrap();
            std::fs::create_dir(&root).unwrap();
            std::fs::write(root.join("Stray.mkv"), "stray").unwrap();
        }
    };
    let options = Options {
        on_folder: Box::new(on_folder),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let film = at(&library, "Media/Alien.mkv").expect("it is still listed");
    assert!(!film.available);
    assert_eq!(shelf.link(&library, "Media/Alien.mkv"), link);
}
