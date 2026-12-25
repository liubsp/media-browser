//! A hundred videos among very many files that are none.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use media_browser_server::library::{Library, Options};
use tokio::time::sleep;

use crate::shelf::{Shelf, at, quick, until};

const VIDEOS: usize = 100;

/// Names of the kinds that lie about: known endings, unknown ones, none.
const UNRELATED: [&str; 7] = [
    "IMG_.jpg",
    "notes.txt",
    "book.epub",
    "Show.S01.part",
    "data",
    "archive.r07",
    "Alien.mkv.sha9",
];

struct Crowd {
    shelf: Shelf,
    /// What the library asked the disk about.
    asked: Arc<Mutex<Vec<PathBuf>>>,
}

fn unrelated(n: usize, folders: usize) -> String {
    let (stem, ending) = UNRELATED[n % UNRELATED.len()].split_at(4);
    let name = format!("{stem}{n}{ending}");
    match folders {
        0 => format!("Media/{name}"),
        _ => format!("Media/Photos v{}.old/{name}", n % folders),
    }
}

impl Crowd {
    /// With all files in the root itself, or spread over folders.
    fn new(files: usize, folders: usize) -> Self {
        let shelf = Shelf::new(&["Media"]);
        for n in 0..folders {
            std::fs::create_dir(shelf.path(&format!("Media/Photos v{n}.old"))).unwrap();
        }
        for n in 0..files {
            std::fs::write(shelf.path(&unrelated(n, folders)), "").unwrap();
        }
        for n in 0..VIDEOS {
            let folder = match folders {
                0 => String::new(),
                _ => format!("Photos v{}.old/", n * folders / VIDEOS),
            };
            shelf.add(&format!("Media/{folder}Film {n} (1979).mkv"));
        }
        // Whoever opens one of these waits forever.
        let pipes = ["Media/pipe.jpg", "Media/pipe"].map(|pipe| shelf.path(pipe));
        assert!(
            Command::new("mkfifo")
                .args(pipes)
                .status()
                .unwrap()
                .success()
        );
        Self {
            shelf,
            asked: Arc::default(),
        }
    }

    fn options(&self) -> Options {
        let asked = Arc::clone(&self.asked);
        Options {
            on_disk: Box::new(move |path| {
                if !path.ends_with(".mediaignore") {
                    asked.lock().unwrap().push(path.to_owned());
                }
                Ok(())
            }),
            gather: Duration::from_millis(5),
            ..quick()
        }
    }

    fn take_asked(&self) -> Vec<PathBuf> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    fn looks(&self) -> usize {
        let root = self.shelf.path("Media");
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|path| **path == root)
            .count()
    }

    /// One look asks for each folder once and for each video once.
    async fn is_listed_with_few_questions(&self, folders: usize) -> Library {
        let library = Library::open(&self.shelf.settings, self.options())
            .await
            .unwrap();
        until(&library, |library| library.films().len() == VIDEOS).await;
        library.rescan().await;
        self.take_asked();
        library.rescan().await;
        let looks = self.looks();
        let asked = self.take_asked();
        assert_eq!(asked.len(), looks * (1 + folders + VIDEOS));
        assert_eq!(library.films().len(), VIDEOS);
        library
    }

    /// New unrelated files all the time are no reason to look, and hide no new film.
    async fn new_files_ask_for_no_look(&self, library: &Library, folders: usize) {
        // What happened before is told in order.
        self.shelf.add("Media/Marker (1980).mkv");
        until(library, |library| library.films().len() == VIDEOS + 1).await;
        library.rescan().await;
        self.take_asked();

        let is_over = Arc::new(AtomicBool::new(false));
        let made = Arc::new(AtomicUsize::new(0));
        let making = std::thread::spawn({
            let (is_over, made) = (Arc::clone(&is_over), Arc::clone(&made));
            let media = self.shelf.path("");
            move || {
                for n in 10_000_000.. {
                    if is_over.load(Ordering::Relaxed) {
                        return;
                    }
                    let path = media.join(unrelated(n, folders));
                    // As downloads do.
                    let unfinished = path.with_extension("part");
                    std::fs::write(&unfinished, "new").unwrap();
                    std::fs::rename(&unfinished, &path).unwrap();
                    if n % 3 == 0 {
                        std::fs::remove_file(&path).unwrap();
                    }
                    made.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        while made.load(Ordering::Relaxed) < 300 {
            sleep(Duration::from_millis(10)).await;
        }
        let looks = self.looks();
        self.shelf.add("Media/Late (1981).mkv");
        let added = Instant::now();
        until(library, |library| {
            at(library, "Media/Late (1981).mkv").is_some()
        })
        .await;
        println!("a new film was listed after {:?}", added.elapsed());
        is_over.store(true, Ordering::Relaxed);
        making.join().unwrap();
        // One may still be due to the marker.
        assert!(
            looks <= 1,
            "{looks} looks for {} files",
            made.load(Ordering::Relaxed)
        );
    }
}

#[tokio::test]
async fn unrelated_files_in_the_films_folder_cost_nothing() {
    let crowd = Crowd::new(3000, 0);
    let library = crowd.is_listed_with_few_questions(0).await;
    crowd.new_files_ask_for_no_look(&library, 0).await;
}

#[tokio::test]
async fn unrelated_files_in_many_folders_cost_nothing() {
    let crowd = Crowd::new(3000, 200);
    let library = crowd.is_listed_with_few_questions(200).await;
    crowd.new_files_ask_for_no_look(&library, 200).await;
}

/// Some disks list names only. Then nothing whose name says enough is asked about.
#[tokio::test]
async fn a_listing_without_types_asks_only_where_a_folder_may_be() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Severance.S01.2160p/Season 1/01.mkv");
    for name in ["Alien.jpg", "Alien.srt", "Alien.nfo", "README"] {
        shelf.add(&format!("Media/{name}"));
    }
    let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let library = shelf
        .open_with(Options {
            typed: false,
            on_disk: Box::new({
                let asked = Arc::clone(&asked);
                move |path: &Path| {
                    asked.lock().unwrap().push(path.to_owned());
                    Ok(())
                }
            }),
            ..quick()
        })
        .await;
    assert_eq!(library.series().len(), 1);
    let asked = asked.lock().unwrap();
    let is_asked = |name: &str| asked.contains(&shelf.path(&format!("Media/{name}")));
    assert!(is_asked("README"));
    for name in ["Alien.jpg", "Alien.srt", "Alien.nfo"] {
        assert!(!is_asked(name), "{name}");
    }
}

/// Of a folder that comes, goes or is renamed only its own name is told.
#[tokio::test]
async fn a_folder_with_an_odd_name_is_noticed() {
    let crowd = Crowd::new(10, 0);
    let library = crowd.shelf.open_with(crowd.options()).await;
    let shelf = &crowd.shelf;
    shelf.add("elsewhere/Brazil.1985.x265/Brazil.mkv");
    shelf.rename("elsewhere/Brazil.1985.x265", "Media/Brazil.1985.x265");
    until(&library, |library| library.films().len() == VIDEOS + 1).await;
    shelf.rename("Media/Brazil.1985.x265", "Media/Brazil.v1.2160p");
    until(&library, |library| {
        at(library, "Media/Brazil.v1.2160p/Brazil.mkv").is_some()
    })
    .await;
    std::fs::remove_dir_all(shelf.path("Media/Brazil.v1.2160p")).unwrap();
    until(&library, |library| library.films().len() == VIDEOS).await;
    // A finished download: the old name says nothing.
    std::fs::write(shelf.path("Media/Dune (2021).mkv.part"), "a film").unwrap();
    shelf.rename("Media/Dune (2021).mkv.part", "Media/Dune (2021).mkv");
    until(&library, |library| library.films().len() == VIDEOS + 1).await;
}

/// Something that never stops, and a disk that takes its time.
#[tokio::test]
async fn news_without_end_leave_a_slow_disk_time_to_breathe() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien.1979.mkv");
    let looks = Arc::new(AtomicUsize::new(0));
    let options = Options {
        gather: Duration::ZERO,
        on_disk: Box::new({
            let (looks, root) = (Arc::clone(&looks), shelf.path("Media"));
            move |path: &Path| {
                if path == root {
                    looks.fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(())
            }
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    until(&library, |library| library.films().len() == 1).await;
    let (before, started) = (looks.load(Ordering::Relaxed), Instant::now());
    for n in 0..200 {
        shelf.add(&format!("Media/new {n}/note.txt"));
        sleep(Duration::from_millis(10)).await;
    }
    let looks = looks.load(Ordering::Relaxed) - before;
    // Each takes 0.1 s and is followed by a pause of 0.4 s.
    let most = started.elapsed().as_millis() / 500 + 2;
    assert!(
        (1..=most as usize).contains(&looks),
        "{looks} looks, not {most}"
    );
    shelf.add("Media/Brazil (1985).mkv");
    until(&library, |library| library.films().len() == 2).await;
}

/// `cargo test --release -p media-browser-server --test it crowd::a_hundred -- --ignored --nocapture --test-threads 1`
#[tokio::test(flavor = "multi_thread")]
#[ignore = "makes 200,000 files"]
async fn a_hundred_thousand_unrelated_files_cost_little() {
    for folders in [0, 4000] {
        println!("100,000 unrelated files, {folders} folders");
        let crowd = Crowd::new(100_000, folders);
        for delay in [Duration::ZERO, Duration::from_millis(1)] {
            let options = || Options {
                on_disk: Box::new(move |_| {
                    if !delay.is_zero() {
                        std::thread::sleep(delay);
                    }
                    Ok(())
                }),
                ..quick()
            };
            println!("  with {delay:?} more for every question to the disk");
            let started = Instant::now();
            let library = Library::open(&crowd.shelf.settings, options())
                .await
                .unwrap();
            until(&library, |library| library.films().len() == VIDEOS).await;
            println!(
                "    first start until all are listed: {:?}",
                started.elapsed()
            );
            let mut looks = Vec::new();
            for _ in 0..5 {
                let started = Instant::now();
                library.rescan().await;
                looks.push(started.elapsed());
            }
            looks.sort();
            println!("    unchanged look: {:?} to {:?}", looks[0], looks[4]);
            let look = tokio::spawn({
                let library = library.clone();
                async move { library.rescan().await }
            });
            let mut slowest = Duration::ZERO;
            while !look.is_finished() {
                let started = Instant::now();
                assert_eq!(library.films().len(), VIDEOS);
                slowest = slowest.max(started.elapsed());
                tokio::task::yield_now().await;
            }
            println!("    slowest answer during a look: {slowest:?}");
            crowd.shelf.add("Media/Late (1981).mkv");
            let added = Instant::now();
            until(&library, |library| library.films().len() == VIDEOS + 1).await;
            println!("    a new film was listed after {:?}", added.elapsed());
            crowd.shelf.remove("Media/Late (1981).mkv");
            library.close().await;
            crowd.shelf.forget_database();
        }
        let pid = std::process::id().to_string();
        let ps = Command::new("ps").args(["-o", "rss=", "-p", &pid]).output();
        let kib = String::from_utf8(ps.unwrap().stdout).unwrap();
        println!(
            "  memory of the test itself: {} MiB",
            kib.trim().parse::<usize>().unwrap() / 1024
        );
        let library = crowd.is_listed_with_few_questions(folders).await;
        crowd.new_files_ask_for_no_look(&library, folders).await;
    }
}
