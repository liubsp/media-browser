//! Disks behind a network: slow, silent, failing in places, with a clock and numbers of their own. And people who don't
//! want to wait for the next scan.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::http::StatusCode;
use media_browser_server::library::{Library, Options};
use tokio::runtime::Runtime;
use tokio::time::{sleep, timeout};

use crate::shelf::{Shelf, at, quick, until};
use crate::support::{pattern, serve_library};

/// Long enough for whatever doesn't wait for a disk.
const SOON: Duration = Duration::from_secs(5);

pub async fn soon(holds: impl Fn() -> bool) {
    let waited = timeout(SOON, async {
        while !holds() {
            sleep(Duration::from_millis(5)).await;
        }
    });
    waited.await.expect("it never came");
}

/// A disk that says nothing until it is freed, at the latest when the test ends.
#[derive(Clone, Default)]
pub struct Silence(Arc<(Mutex<bool>, Condvar, AtomicUsize)>);

impl Silence {
    pub fn begin(&self) {
        *self.0.0.lock().unwrap() = true;
    }

    pub fn end(&self) {
        *self.0.0.lock().unwrap() = false;
        self.0.1.notify_all();
    }

    pub fn wait(&self) {
        let silent = self.0.0.lock().unwrap();
        self.0.2.fetch_add(1, Ordering::Relaxed);
        drop(self.0.1.wait_while(silent, |silent| *silent).unwrap());
        self.0.2.fetch_sub(1, Ordering::Relaxed);
    }

    /// How many threads wait for the disk.
    pub fn waiting(&self) -> usize {
        self.0.2.load(Ordering::Relaxed)
    }

    /// Of everything under `root`.
    pub fn options(&self, root: &Path) -> Options {
        let (scan, request) = (self.clone(), self.clone());
        let (scanned, requested) = (root.to_owned(), root.to_owned());
        Options {
            stall: Duration::from_millis(500),
            on_disk: Box::new(move |path| {
                if path.starts_with(&scanned) {
                    scan.wait();
                }
                Ok(())
            }),
            on_request: Arc::new(move |path| {
                if path.starts_with(&requested) {
                    request.wait();
                }
            }),
            ..quick()
        }
    }
}

pub struct Freed(pub Silence);

impl Drop for Freed {
    fn drop(&mut self) {
        self.0.end();
    }
}

#[tokio::test]
async fn many_clients_of_a_silent_disk_take_nothing_from_others() {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.write("Media/Alien (1979).mkv", pattern(1000));
    shelf.write("More/Brazil (1985).mkv", pattern(2000));
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let library = shelf.open_with(silence.options(&shelf.path("Media"))).await;
    let link = |path| {
        let link = shelf.link(&library, path);
        link.strip_prefix("https://media.example")
            .unwrap()
            .to_owned()
    };
    let [alien, brazil] = ["Media/Alien (1979).mkv", "More/Brazil (1985).mkv"].map(link);
    let server = Arc::new(serve_library(library.clone(), None).await);

    silence.begin();
    let clients: Vec<_> = (0..100)
        .map(|_| {
            let (server, alien) = (Arc::clone(&server), alien.clone());
            tokio::spawn(async move { server.get(&alien, &[]).await.status })
        })
        .collect();
    library.look_soon();
    soon(|| silence.waiting() > 0).await;
    for _ in 0..20 {
        let reply = timeout(SOON, server.get(&brazil, &[])).await.unwrap();
        assert_eq!(reply.body, pattern(2000));
        assert_eq!(library.films().len(), 2);
    }
    assert!(
        silence.waiting() <= 10,
        "{} threads wait",
        silence.waiting()
    );

    silence.end();
    for client in clients {
        let status = client.await.unwrap();
        assert!(
            status == StatusCode::OK || status == StatusCode::SERVICE_UNAVAILABLE,
            "{status}"
        );
    }
}

/// Nothing can end a thread that waits for a dead server.
#[test]
fn a_silent_disk_does_not_hold_up_the_stop() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien (1979).mkv");
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let runtime = Runtime::new().unwrap();
    let library = runtime.block_on(async {
        let library = shelf.open_with(silence.options(&shelf.path("Media"))).await;
        silence.begin();
        library.look_soon();
        shelf.add("Media/Brazil (1985).mkv");
        drop(library.look_now());
        library
    });
    while silence.waiting() == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    runtime.block_on(library.close());
    let (stopped, stop) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(runtime);
        let _ = stopped.send(());
    });
    stop.recv_timeout(SOON)
        .expect("the runtime waits for the disk");
    assert!(started.elapsed() < SOON);
}

/// What the network does to a folder now and then: a listing or a look that fails says nothing about what is there.
#[tokio::test]
async fn a_folder_that_fails_keeps_its_films_while_others_go_on() {
    const ESTALE: i32 = if cfg!(target_os = "linux") { 116 } else { 70 };
    const EIO: i32 = 5;
    const ETIMEDOUT: i32 = if cfg!(target_os = "linux") { 110 } else { 60 };
    let shelf = Shelf::new(&["Media"]);
    for path in [
        "Fails/Alien.mkv",
        "Fails/deeper/Brazil.mkv",
        "Works/Contact.mkv",
        "Dune.mkv",
    ] {
        shelf.add(&format!("Media/{path}"));
    }
    let failure = Arc::new(Mutex::new(None::<(&str, i32)>));
    let options = Options {
        on_disk: Box::new({
            let failure = Arc::clone(&failure);
            move |path: &Path| match *failure.lock().unwrap() {
                Some((name, code)) if path.ends_with(name) => {
                    Err(io::Error::from_raw_os_error(code))
                }
                _ => Ok(()),
            }
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let link = |path: &str| shelf.link(&library, &format!("Media/{path}"));
    let links = [
        link("Fails/Alien.mkv"),
        link("Fails/deeper/Brazil.mkv"),
        link("Dune.mkv"),
    ];

    let mut contact = "Works/Contact.mkv".to_owned();
    for (n, (name, code)) in [("Fails", ESTALE), ("Dune.mkv", EIO), ("Fails", ETIMEDOUT)]
        .into_iter()
        .enumerate()
    {
        *failure.lock().unwrap() = Some((name, code));
        let to = format!("Works/Contact {n}.mkv");
        shelf.rename(&format!("Media/{contact}"), &format!("Media/{to}"));
        contact = to;
        library.rescan().await;
        assert!(at(&library, &format!("Media/{contact}")).is_some_and(|item| item.available));
        assert_eq!(library.films().len(), 4, "{name} failed with {code}");
        *failure.lock().unwrap() = None;
        library.rescan().await;
        assert!(library.films().iter().all(|film| film.available));
    }
    let now = [
        link("Fails/Alien.mkv"),
        link("Fails/deeper/Brazil.mkv"),
        link("Dune.mkv"),
    ];
    assert_eq!(now, links);
}

/// Its device has another number after every mount. Two files of the same size and time are told apart by their inodes
/// alone.
#[tokio::test]
async fn a_new_number_for_the_disk_changes_no_link() {
    let shelf = Shelf::new(&["Media"]);
    let time = SystemTime::now() - Duration::from_secs(1000);
    for (path, content) in [("Media/one.mkv", "first"), ("Media/two.mkv", "other")] {
        shelf.write(path, content);
        shelf.set_modified(path, time);
    }
    let library = shelf.open().await;
    let [one, two] = ["Media/one.mkv", "Media/two.mkv"].map(|path| shelf.link(&library, path));
    library.close().await;

    shelf.rename("Media/one.mkv", "Media/three.mkv");
    shelf.rename("Media/two.mkv", "Media/four.mkv");
    let options = Options {
        node: Box::new(|metadata| Some((metadata.dev() + 1, metadata.ino()))),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    assert_eq!(shelf.link(&library, "Media/three.mkv"), one);
    assert_eq!(shelf.link(&library, "Media/four.mkv"), two);
}

/// The server's clock may be behind ours or ahead: a file is complete once it stays the same, whatever its time says.
#[tokio::test]
async fn the_time_of_a_file_does_not_make_it_complete() {
    let settle = Duration::from_millis(400);
    for age in [Duration::ZERO, Duration::from_secs(10 * 60)] {
        for is_ahead in [false, true] {
            let shelf = Shelf::new(&["Media"]);
            let now = SystemTime::now();
            let time = if is_ahead { now + age } else { now - age };
            shelf.write("Media/Alien.mkv", "half");
            shelf.set_modified("Media/Alien.mkv", time);
            let started = Instant::now();
            let library = Library::open(&shelf.settings, Options { settle, ..quick() }).await;
            let library = library.unwrap();
            until(&library, |library| library.films().len() == 1).await;
            assert!(started.elapsed() >= settle, "{age:?}");
        }
    }
}

/// Counts how often the root was listed.
pub fn counting(shelf: &Shelf, looks: &Arc<AtomicUsize>) -> Options {
    let (looks, root) = (Arc::clone(looks), shelf.path("Media"));
    Options {
        // Nobody but the test asks.
        gather: Duration::from_secs(60),
        on_disk: Box::new(move |path| {
            if path == root {
                looks.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        }),
        ..quick()
    }
}

#[tokio::test]
async fn a_visitor_asks_for_a_look_only_when_the_last_is_long_ago() {
    let shelf = Shelf::new(&["Media"]);
    let looks = Arc::new(AtomicUsize::new(0));
    let looked = || looks.load(Ordering::Relaxed);
    let library = shelf.open_with(counting(&shelf, &looks)).await;
    let before = looked();
    library.look_soon();
    // Nothing tells that nothing happens.
    sleep(Duration::from_millis(200)).await;
    assert_eq!(looked(), before);
    library.close().await;

    let options = Options {
        between_visits: Duration::ZERO,
        ..counting(&shelf, &looks)
    };
    let library = shelf.open_with(options).await;
    let before = looked();
    let visited = || {
        library.look_soon();
        looked() > before
    };
    soon(visited).await;
}

/// However many pages are open, a slow disk is left alone most of the time. Whoever presses the button doesn't wait.
#[tokio::test]
async fn visitors_let_a_slow_disk_rest_and_the_button_does_not() {
    const TAKES: Duration = Duration::from_millis(400);
    let shelf = Shelf::new(&["Media"]);
    let looks = Arc::new(AtomicUsize::new(0));
    let looked = || looks.load(Ordering::Relaxed);
    let counted = counting(&shelf, &looks);
    let options = Options {
        between_visits: Duration::ZERO,
        gather: counted.gather,
        on_disk: Box::new(move |path| {
            (counted.on_disk)(path)?;
            std::thread::sleep(TAKES);
            Ok(())
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let (ended, before) = (Instant::now(), looked());
    let visited = || {
        library.look_soon();
        looked() > before
    };
    soon(visited).await;
    let rested = ended.elapsed();
    assert!(rested > 3 * TAKES, "after {rested:?}");

    library.look_now().await;
    let (pressed, before) = (Instant::now(), looked());
    drop(library.look_now());
    soon(|| looked() > before).await;
    let waited = pressed.elapsed();
    assert!(waited < 2 * TAKES, "after {waited:?}");
}

/// Neither do many of them make one look follow another.
#[tokio::test]
async fn visitors_do_not_ask_for_a_look_while_one_runs() {
    let shelf = Shelf::new(&["Media"]);
    let looks = Arc::new(AtomicUsize::new(0));
    let looked = || looks.load(Ordering::Relaxed);
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let counted = counting(&shelf, &looks);
    let options = Options {
        between_visits: Duration::ZERO,
        gather: counted.gather,
        on_disk: Box::new({
            let silence = silence.clone();
            move |path| {
                silence.wait();
                (counted.on_disk)(path)
            }
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let before = looked();
    silence.begin();
    let visited = || {
        library.look_soon();
        silence.waiting() > 0
    };
    soon(visited).await;
    for _ in 0..10 {
        library.look_soon();
    }
    silence.end();
    sleep(Duration::from_millis(200)).await;
    assert_eq!(looked(), before + 1);
}

#[tokio::test]
async fn a_button_tells_what_came_and_went() {
    let shelf = Shelf::new(&["Media", "More"]);
    for path in ["Media/Alien.mkv", "Media/Brazil.mkv", "More/Contact.mkv"] {
        shelf.add(path);
    }
    let settle = Duration::from_millis(300);
    let library = shelf.open_with(Options { settle, ..quick() }).await;
    until(&library, |library| library.films().len() == 3).await;

    // Nothing changed.
    let looked = library.look_now().await;
    assert_eq!((looked.came, looked.went, looked.silent.len()), (0, 0, 0));

    shelf.remove("Media/Alien.mkv");
    shelf.rename("Media/Brazil.mkv", "Media/Brazil (1985).mkv");
    shelf.rename("More/Contact.mkv", "Media/Contact (1997).mkv");
    shelf.add("Media/Dune.mkv");
    shelf.add("More/Severance/s01e01.mkv");
    // Several people, and one of them goes away.
    drop(library.look_now());
    let (one, two) = tokio::join!(library.look_now(), library.look_now());
    assert_eq!((one.came, one.went), (2, 1));
    assert_eq!((two.came, two.went), (2, 1));
    assert!(at(&library, "Media/Dune.mkv").is_some());
}

#[tokio::test]
async fn a_file_that_grows_does_not_hold_up_the_button() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien.mkv");
    let settle = Duration::from_millis(300);
    let library = shelf.open_with(Options { settle, ..quick() }).await;
    until(&library, |library| library.films().len() == 1).await;
    let is_over = Arc::new(AtomicBool::new(false));
    let growing = std::thread::spawn({
        let (is_over, path) = (Arc::clone(&is_over), shelf.path("Media/Growing.mkv"));
        move || {
            let mut content = String::new();
            while !is_over.load(Ordering::Relaxed) {
                content.push_str("more");
                std::fs::write(&path, &content).unwrap();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    });
    soon(|| shelf.path("Media/Growing.mkv").exists()).await;
    shelf.add("Media/Brazil.mkv");
    let looked = timeout(SOON, library.look_now()).await;
    let is_listed = at(&library, "Media/Growing.mkv").is_some();
    is_over.store(true, Ordering::Relaxed);
    growing.join().unwrap();
    assert_eq!(looked.expect("it waits for the growing file").came, 1);
    assert!(!is_listed);
}

#[tokio::test]
async fn a_button_names_the_disks_that_say_nothing() {
    let shelf = Shelf::new(&["Media", "More", "Away"]);
    for path in ["Media/Alien.mkv", "More/Brazil.mkv", "Away/Contact.mkv"] {
        shelf.add(path);
    }
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let library = shelf.open_with(silence.options(&shelf.path("Media"))).await;
    silence.begin();
    shelf.rename("Away", "unmounted");
    shelf.add("More/Dune.mkv");
    let looked = timeout(SOON, library.look_now()).await.unwrap();
    assert_eq!(looked.silent, ["Media", "Away"]);
    // Their films didn't go.
    assert_eq!((looked.came, looked.went), (1, 0));
}

/// A scan may stumble over something, or the system have no thread for it.
#[tokio::test]
async fn a_scan_that_dies_is_begun_anew_and_its_disk_is_named_meanwhile() {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.add("Media/Alien.mkv");
    let dies = Arc::new(AtomicBool::new(false));
    let options = Options {
        minute: Duration::from_millis(300),
        on_disk: Box::new({
            let (dies, root) = (Arc::clone(&dies), shelf.path("Media"));
            move |path| {
                let is_met = path.starts_with(&root) && dies.load(Ordering::Relaxed);
                assert!(!is_met, "a test lets the scan die");
                Ok(())
            }
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    dies.store(true, Ordering::Relaxed);
    shelf.add("Media/Brazil.mkv");
    shelf.add("More/Contact.mkv");
    for came in [1, 0] {
        let looked = timeout(SOON, library.look_now()).await.unwrap();
        assert_eq!((looked.came, looked.went), (came, 0));
        assert_eq!(looked.silent, ["Media"]);
    }
    // What is known of it stays.
    assert!(at(&library, "Media/Alien.mkv").is_some_and(|film| film.available));

    dies.store(false, Ordering::Relaxed);
    soon(|| at(&library, "Media/Brazil.mkv").is_some()).await;
    let looked = timeout(SOON, library.look_now()).await.unwrap();
    assert_eq!(looked.silent, Vec::<String>::new());
}

/// Such as a NAS that is off for the night.
#[tokio::test]
async fn a_disk_that_was_silent_for_long_is_looked_at_again_soon() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien.mkv");
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let options = Options {
        between_visits: Duration::from_millis(100),
        ..silence.options(&shelf.path("Media"))
    };
    let library = shelf.open_with(options).await;
    let is_there = || at(&library, "Media/Alien.mkv").is_some_and(|film| film.available);
    silence.begin();
    drop(library.look_now());
    soon(|| silence.waiting() > 0).await;
    sleep(Duration::from_secs(2)).await;
    assert!(!is_there());
    silence.end();
    soon(is_there).await;

    shelf.add("Media/Brazil.mkv");
    soon(|| {
        library.look_soon();
        at(&library, "Media/Brazil.mkv").is_some()
    })
    .await;
}
