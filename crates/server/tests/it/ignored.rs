//! `.mediaignore`: what it leaves out goes at once and comes back the same, and a link plays all the while.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_server::library::{Library, Options, Target};
use tracing_subscriber::fmt::MakeWriter;

use crate::shelf::{Shelf, at, quick, until};
use crate::support::{Server, serve_library};
use crate::waiting::{Freed, Silence};

const RULES: &str = "Media/.mediaignore";
const FILM: &str = "Media/Alien.1979.mkv";
const KIDS: &str = "Media/Kids/Totoro (1988).mkv";
const TRAILER: &str = "Media/Dune trailer.mp4";
const FIRST: &str = "Media/Dark/Season 1/Dark S01E01.mkv";
const SECOND: &str = "Media/Dark/Season 1/Dark S01E02.mkv";
const BRACKETS: &str = "Media/Kids/Ponyo [2008] {anime}.mkv";
/// The first with an accent of its own, as a Mac may write it.
const ACCENT: &str = "Media/Ame\u{301}lie (2001).mkv";
const CYRILLIC: &str = "Media/Кино/Сталкер (1979).mkv";
const ALL: [&str; 8] = [
    FILM, KIDS, TRAILER, FIRST, SECOND, BRACKETS, ACCENT, CYRILLIC,
];

/// Looks at the rules so often that no test waits for it.
fn attentive() -> Options {
    Options {
        between_rules: Duration::from_millis(20),
        ..quick()
    }
}

fn shelf() -> Shelf {
    let shelf = Shelf::new(&["Media", "More"]);
    for path in ALL {
        shelf.add(path);
    }
    shelf.add("More/Brazil.1985.mkv");
    shelf
}

fn links(shelf: &Shelf, library: &Library) -> BTreeMap<&'static str, String> {
    let link = |path| (path, shelf.link(library, path));
    ALL.into_iter().map(link).collect()
}

fn is_shown(library: &Library, path: &str) -> bool {
    at(library, path).is_some()
}

async fn hidden(library: &Library, hidden: &[&str]) {
    until(library, |library| {
        ALL.iter()
            .all(|path| is_shown(library, path) != hidden.contains(path))
    })
    .await;
}

async fn plays(server: &Server, link: &str) -> Option<String> {
    let path = link.strip_prefix("https://media.example").unwrap();
    let reply = server.get(path, &[]).await;
    let body = String::from_utf8(reply.body.clone()).unwrap();
    (reply.status == StatusCode::OK).then_some(body)
}

#[tokio::test]
async fn an_edit_counts_while_the_server_runs_and_the_way_back_restores_every_link() {
    let shelf = shelf();
    let library = shelf.open_with(attentive()).await;
    let before = links(&shelf, &library);
    for (rules, out) in [
        // Made, then changed: a film, a folder, a pattern, an exception, a comment.
        ("Alien.1979.mkv\n", &[FILM][..]),
        ("Kids/\n", &[KIDS, BRACKETS]),
        ("/Dark/*/*E01*\r\n*.mp4\r\n", &[FIRST, TRAILER]),
        ("Kids/*\n!Kids/Totoro*\n", &[BRACKETS]),
        // Nothing in a folder that is left out can be let in, as in git.
        ("Kids/\n!Kids/Totoro*\n", &[KIDS, BRACKETS]),
        ("# Kids/\n\n   \n", &[]),
        // Spaces, brackets and braces, and letters of any kind, however they are put together.
        (
            "\u{feff}Kids/Ponyo \\[2008\\] {anime}.mkv\nAm\u{e9}lie (2001).mkv",
            &[BRACKETS, ACCENT],
        ),
        ("Кино\nDark/**/*2.mkv", &[CYRILLIC, SECOND]),
        ("*", &ALL),
        // Emptied.
        ("", &[]),
    ] {
        shelf.write(RULES, rules);
        hidden(&library, out).await;
        assert!(is_shown(&library, "More/Brazil.1985.mkv"), "{rules}");
    }
    assert_eq!(links(&shelf, &library), before);

    // Written into the file itself, with its size and date as before.
    shelf.write(RULES, "Kids/");
    hidden(&library, &[KIDS, BRACKETS]).await;
    let modified = shelf.path(RULES).metadata().unwrap().modified().unwrap();
    std::fs::write(shelf.path(RULES), "Dark/").unwrap();
    shelf.set_modified(RULES, modified);
    hidden(&library, &[FIRST, SECOND]).await;

    // An editor writes a new file and gives it the name of the old one.
    shelf.write("Media/.mediaignore~", "Dark/\nKids/");
    shelf.rename("Media/.mediaignore~", RULES);
    hidden(&library, &[FIRST, SECOND, KIDS, BRACKETS]).await;

    shelf.remove(RULES);
    hidden(&library, &[]).await;
    assert_eq!(links(&shelf, &library), before);
}

#[tokio::test]
async fn what_is_left_out_is_nowhere_but_plays_for_whoever_has_the_link() {
    let shelf = shelf();
    let library = shelf.open_with(attentive()).await;
    let before = links(&shelf, &library);
    let ids = [KIDS, FIRST].map(|path| at(&library, path).unwrap().id);
    shelf.write(RULES, "Kids/\nDark S01E01.mkv\n");
    hidden(&library, &[KIDS, BRACKETS, FIRST]).await;

    let check = async |library: &Library| {
        let server = serve_library(library.clone(), None).await;
        for (path, link) in &before {
            let played = plays(&server, link).await;
            assert_eq!(played.as_deref(), Some(*path), "{link}");
        }
        assert!(ids.iter().all(|id| library.item(id).is_none()));
        let titles: Vec<String> = library.films().iter().map(|f| f.title().into()).collect();
        assert_eq!(titles.len(), 5, "{titles:?}");
        assert!(library.search("totoro").films.is_empty());
        assert!(library.folder("Media/Kids").is_none());
        let recent = library.recently_added(100);
        assert!(recent.iter().all(|item| !ids.contains(&item.id)));
        // Of the series the other episode is left.
        let series = library.series();
        let numbers = series[0].seasons[0].episodes.iter();
        let numbers: Vec<_> = numbers.map(|episode| episode.file_name.clone()).collect();
        assert_eq!((series.len(), numbers), (1, vec!["Dark S01E02.mkv".into()]));
        assert!(library.series_by_id(&series[0].id).is_some());
    };
    check(&library).await;

    // Also after a restart, and however long ago it was left out: here everything that is gone is forgotten at once.
    library.close().await;
    let options = Options {
        remember: Duration::ZERO,
        ..attentive()
    };
    let library = shelf.open_with(options).await;
    library.rescan().await;
    check(&library).await;
    shelf.write(RULES, "");
    hidden(&library, &[]).await;
    assert_eq!(links(&shelf, &library), before);
}

#[tokio::test]
async fn a_video_renamed_while_it_is_left_out_keeps_its_link() {
    let shelf = shelf();
    let library = shelf.open_with(attentive()).await;
    let before = links(&shelf, &library);
    shelf.write(RULES, "Kids/\nOther/\n");
    hidden(&library, &[KIDS, BRACKETS]).await;
    shelf.rename(KIDS, "Media/Other/My Neighbour.mkv");
    // A copy that nobody left out is another video.
    let modified = shelf.path(BRACKETS).metadata().unwrap().modified().unwrap();
    shelf.write("Media/copy.mkv", BRACKETS);
    shelf.set_modified("Media/copy.mkv", modified);
    library.rescan().await;
    assert_ne!(shelf.link(&library, "Media/copy.mkv"), before[BRACKETS]);
    // Out of the folder, while the rules stay.
    shelf.rename(BRACKETS, "Media/Ponyo.mkv");
    library.rescan().await;
    assert_eq!(shelf.link(&library, "Media/Ponyo.mkv"), before[BRACKETS]);

    library.close().await;
    let library = shelf.open_with(attentive()).await;
    shelf.write(RULES, "");
    until(&library, |library| {
        is_shown(library, "Media/Other/My Neighbour.mkv")
    })
    .await;
    library.rescan().await;
    let link = shelf.link(&library, "Media/Other/My Neighbour.mkv");
    assert_eq!(link, before[KIDS]);
}

/// Before and after the deleted one is forgotten.
#[tokio::test]
async fn a_copy_that_is_left_out_goes_on_answering_for_the_one_that_was_deleted() {
    for remember in [Duration::from_secs(3600), Duration::ZERO] {
        let shelf = shelf();
        let modified = shelf.path(FILM).metadata().unwrap().modified().unwrap();
        shelf.write("Media/Kids/copy.mkv", FILM);
        shelf.set_modified("Media/Kids/copy.mkv", modified);
        let options = || Options {
            remember,
            // No sign of a move.
            node: Box::new(|_| None),
            ..attentive()
        };
        let library = shelf.open_with(options()).await;
        let link = shelf.link(&library, FILM);
        shelf.write(RULES, "Kids/");
        until(&library, |library| !is_shown(library, KIDS)).await;
        shelf.remove(FILM);
        library.rescan().await;
        library.rescan().await;
        library.close().await;
        let library = shelf.open_with(options()).await;
        let server = serve_library(library.clone(), None).await;
        assert_eq!(plays(&server, &link).await.as_deref(), Some(FILM));
    }
}

/// A link that ends does less harm than one that plays another video.
#[tokio::test]
async fn a_new_file_takes_no_link_from_a_video_that_is_left_out() {
    let shelf = shelf();
    let library = shelf.open_with(attentive()).await;
    let before = links(&shelf, &library);
    let server = serve_library(library.clone(), None).await;
    shelf.rename(FILM, "Media/Kids/Alien.mkv");
    library.rescan().await;
    shelf.write(RULES, "Kids/");
    hidden(&library, &[FILM, KIDS, BRACKETS]).await;

    // One where a video was first listed that is left out now.
    shelf.write(FILM, "another video");
    // A copy of another such video in place of a third, with a time of its own.
    shelf.write(TRAILER, KIDS);
    library.rescan().await;
    assert_ne!(shelf.link(&library, FILM), before[FILM]);
    assert_eq!(plays(&server, &before[FILM]).await.as_deref(), Some(FILM));
    assert_ne!(shelf.link(&library, TRAILER), before[TRAILER]);
    assert_eq!(plays(&server, &before[TRAILER]).await, None);

    // One at the very place of a video that is left out.
    shelf.remove(KIDS);
    shelf.rename(BRACKETS, KIDS);
    let gone = before[KIDS].strip_prefix("https://media.example").unwrap();
    assert_eq!(server.get(gone, &[]).await.status, StatusCode::NOT_FOUND);
    shelf.write(RULES, "");
    until(&library, |library| is_shown(library, KIDS)).await;
    library.rescan().await;
    assert_eq!(shelf.link(&library, KIDS), before[BRACKETS]);
    assert_eq!(plays(&server, &before[KIDS]).await, None);
}

#[tokio::test]
async fn everything_left_out_is_no_disk_that_went() {
    let shelf = shelf();
    let library = shelf.open_with(attentive()).await;
    let before = links(&shelf, &library);
    shelf.write(RULES, "*");
    hidden(&library, &ALL).await;
    let is_there = |library: &Library| {
        let roots = library.folder("").unwrap().folders;
        roots
            .iter()
            .any(|root| root.name == "Media" && root.available)
    };
    library.rescan().await;
    assert!(is_there(&library));

    // Nor does a disk that goes let anything in: the folder it is mounted on has no rules.
    shelf.rename("Media", "away");
    std::fs::create_dir(shelf.path("Media")).unwrap();
    library.rescan().await;
    library.rescan().await;
    library.close().await;
    let library = shelf.open_with(attentive()).await;
    library.rescan().await;
    assert!(!is_there(&library));
    assert!(ALL.iter().all(|path| !is_shown(&library, path)));
    shelf.remove_folder("Media");
    shelf.rename("away", "Media");
    library.rescan().await;
    assert!(is_there(&library));
    assert!(ALL.iter().all(|path| !is_shown(&library, path)));
    shelf.write(RULES, "");
    hidden(&library, &[]).await;
    assert_eq!(links(&shelf, &library), before);
}

#[tokio::test]
async fn rules_that_cannot_be_read_go_on_holding() {
    let shelf = shelf();
    shelf.write(RULES, "Kids/");
    let is_broken = Arc::new(AtomicBool::new(false));
    let options = || {
        let is_broken = Arc::clone(&is_broken);
        Options {
            on_disk: Box::new(move |path| {
                let is_rules = path.ends_with(".mediaignore");
                if is_rules && is_broken.load(Ordering::Relaxed) {
                    return Err(io::Error::other("a share that fails"));
                }
                Ok(())
            }),
            ..attentive()
        }
    };
    let library = shelf.open_with(options()).await;
    hidden(&library, &[KIDS, BRACKETS]).await;
    let holds = async |library: Library| {
        for _ in 0..3 {
            library.rescan().await;
            hidden(&library, &[KIDS, BRACKETS]).await;
        }
        library.close().await;
        let library = shelf.open_with(options()).await;
        library.rescan().await;
        hidden(&library, &[KIDS, BRACKETS]).await;
        library
    };
    is_broken.store(true, Ordering::Relaxed);
    let library = holds(library).await;
    is_broken.store(false, Ordering::Relaxed);

    let allow = |mode| {
        std::fs::set_permissions(shelf.path(RULES), PermissionsExt::from_mode(mode)).unwrap();
    };
    allow(0o000);
    let library = match std::fs::read(shelf.path(RULES)) {
        Ok(_) => library, // Root may read anything.
        Err(_) => holds(library).await,
    };
    allow(0o644);
    // Something else of that name.
    shelf.remove(RULES);
    std::fs::create_dir(shelf.path(RULES)).unwrap();
    let library = holds(library).await;
    // Really gone.
    shelf.remove_folder(RULES);
    hidden(&library, &[]).await;
}

/// All that the server logs in this process.
#[derive(Clone, Default)]
pub struct Log(Arc<Mutex<Vec<u8>>>);

impl Log {
    /// All that name this.
    pub fn lines(&self, name: &str) -> Vec<String> {
        let said = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        let about = said.lines().filter(|line| line.contains(name));
        about.map(str::to_owned).collect()
    }
}

impl io::Write for Log {
    fn write(&mut self, said: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend(said);
        Ok(said.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for Log {
    type Writer = Self;

    fn make_writer(&self) -> Self {
        self.clone()
    }
}

pub fn log() -> &'static Log {
    static LOG: OnceLock<Log> = OnceLock::new();
    LOG.get_or_init(|| {
        let log = Log::default();
        let subscriber = tracing_subscriber::fmt().with_ansi(false);
        let subscriber = subscriber.with_writer(log.clone()).finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
        log
    })
}

#[tokio::test]
async fn a_bad_line_is_named_in_the_log_and_the_others_count() {
    let log = log();
    let shelf = shelf();
    let mut rules = b"*.mp4\n[z-a].mkv\n\xff\xfe.mkv\n".to_vec();
    rules.extend("Кино/".bytes());
    shelf.write(RULES, rules);
    let library = shelf.open_with(attentive()).await;
    hidden(&library, &[TRAILER, CYRILLIC]).await;
    for _ in 0..3 {
        library.rescan().await;
    }
    let about = log.lines(shelf.path(RULES).to_str().unwrap());
    // Once for each.
    assert_eq!(about.len(), 2, "{about:?}");
    assert!(about[0].contains("line 2") && about[1].contains("line 3"));
}

#[tokio::test]
async fn what_happens_in_a_folder_that_is_left_out_is_no_reason_to_look() {
    let shelf = shelf();
    shelf.write(RULES, "Kids/\n");
    let looks = Arc::new(AtomicUsize::new(0));
    let options = Options {
        gather: Duration::ZERO,
        on_disk: Box::new({
            let (looks, root) = (Arc::clone(&looks), shelf.path("Media"));
            move |path| {
                looks.fetch_add(usize::from(path == root), Ordering::Relaxed);
                Ok(())
            }
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    // The system tells of everything in order.
    shelf.add("Media/first.mkv");
    until(&library, |library| is_shown(library, "Media/first.mkv")).await;
    library.rescan().await;
    let before = looks.load(Ordering::Relaxed);
    for n in 0..50 {
        shelf.add(&format!("Media/Kids/{n}.mkv"));
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let looks = looks.load(Ordering::Relaxed) - before;
    // One may still be due to the first.
    assert!(looks <= 1, "{looks} looks");
    shelf.add("Media/last.mkv");
    until(&library, |library| is_shown(library, "Media/last.mkv")).await;
}

/// However full it is, and whether the listing tells folders from files or not.
#[tokio::test]
async fn a_folder_that_is_left_out_is_never_looked_into() {
    for typed in [true, false] {
        let shelf = shelf();
        shelf.write(RULES, "Kids/\nDark\n");
        let asked: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let options = Options {
            typed,
            on_disk: Box::new({
                let asked = Arc::clone(&asked);
                move |path| {
                    asked.lock().unwrap().push(path.to_owned());
                    Ok(())
                }
            }),
            ..attentive()
        };
        let library = shelf.open_with(options).await;
        hidden(&library, &[KIDS, BRACKETS, FIRST, SECOND]).await;
        library.rescan().await;
        let asked = asked.lock().unwrap();
        let is_inside = |path: &&PathBuf| {
            let names = ["Kids", "Dark"].map(|name| shelf.path("Media").join(name));
            // Without types only a look at the folder itself tells that `Kids/` means it.
            let is_known = typed || path.starts_with(&names[1]);
            names
                .iter()
                .any(|name| path.starts_with(name) && (is_known || *path != name))
        };
        let inside: Vec<_> = asked.iter().filter(is_inside).collect();
        assert!(inside.is_empty(), "{inside:?}");
    }
}

/// Everything but one folder.
const BUT_ONE: &str = "/*\n!/Dark/\n";

/// Whatever the server knows of the disk at the time: the videos let in are listed and their links answer.
#[tokio::test]
async fn what_the_rules_let_in_is_never_away() {
    let shelf = shelf();
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let options = || Options {
        on_disk: Box::new({
            let (silence, root) = (silence.clone(), shelf.path("Media"));
            move |path| {
                // The rules are read before the folders.
                if path == root {
                    silence.wait();
                }
                Ok(())
            }
        }),
        ..attentive()
    };
    let library = shelf.open_with(options()).await;
    let before = links(&shelf, &library);
    let left_out = [FILM, KIDS, TRAILER, BRACKETS, ACCENT, CYRILLIC];
    let holds = async |library: &Library, status| {
        hidden(library, &left_out).await;
        let server = serve_library(library.clone(), None).await;
        for (path, link) in &before {
            let path_of = link.strip_prefix("https://media.example").unwrap();
            assert_eq!(server.get(path_of, &[]).await.status, status, "{path}");
        }
        for path in [FIRST, SECOND] {
            assert_eq!(shelf.link(library, path), before[path]);
        }
    };

    // As soon as the rules are read, and once the folders were gone through.
    silence.begin();
    shelf.write(RULES, BUT_ONE);
    until(&library, |library| !is_shown(library, FILM)).await;
    holds(&library, StatusCode::OK).await;
    silence.end();
    library.rescan().await;
    holds(&library, StatusCode::OK).await;
    library.close().await;

    // After a restart, before the first look.
    silence.begin();
    let library = Library::open(&shelf.settings, options()).await.unwrap();
    holds(&library, StatusCode::OK).await;
    silence.end();
    library.close().await;

    // While the disk is away, and when it is back.
    shelf.rename("Media", "away");
    let library = shelf.open_with(options()).await;
    holds(&library, StatusCode::SERVICE_UNAVAILABLE).await;
    shelf.rename("away", "Media");
    library.rescan().await;
    holds(&library, StatusCode::OK).await;

    // They can be deleted like any other.
    let first = at(&library, FIRST).unwrap().id;
    let plan = library.plan(Target::Video(first)).await.unwrap();
    assert_eq!(library.remove(plan).await.unwrap().deleted, 1);
    assert!(!shelf.path(FIRST).exists());
}

#[tokio::test]
async fn a_video_let_in_keeps_its_link_whatever_happens_while_the_server_is_off() {
    type Change = fn(&Shelf);
    let edited: Change = |shelf| shelf.write(FIRST, "the same in another version");
    let moved: Change = |shelf| shelf.rename(FIRST, "Media/Dark/Season 1/Dark 1x01.mkv");
    let changes: [(&str, Change); 3] = [("nothing", |_| {}), ("edited", edited), ("moved", moved)];
    for (what, change) in changes {
        for has_inodes in [true, false] {
            let shelf = shelf();
            // No other is as long, so nothing speaks for a new version of it being another video.
            shelf.write(FIRST, "as long as no other of the videos here");
            shelf.write(RULES, BUT_ONE);
            let options = || {
                let lasting = quick().node;
                Options {
                    node: Box::new(move |file| lasting(file).filter(|_| has_inodes)),
                    ..attentive()
                }
            };
            let library = shelf.open_with(options()).await;
            let known = shelf.link(&library, FIRST);
            library.close().await;
            change(&shelf);
            let library = shelf.open_with(options()).await;
            library.rescan().await;
            let folder = library.folder("Media/Dark/Season 1").unwrap();
            let links = folder.files.iter();
            let links: Vec<_> = links.map(|f| f.url(&shelf.settings.public_url)).collect();
            assert!(links.contains(&known), "{what}, inodes: {has_inodes}");
            let server = serve_library(library, None).await;
            assert!(plays(&server, &known).await.is_some(), "{what}");
        }
    }
}

/// The system may tell of the folder alone, and not whether it is one.
#[tokio::test]
async fn a_folder_that_is_let_in_shows_soon_after_it_was_moved_there() {
    let shelf = shelf();
    shelf.write(RULES, "/*\n!/Dark/\n!/Series/\n");
    shelf.add("elsewhere/Severance/s01e01.mkv");
    let library = shelf.open_with(attentive()).await;
    shelf.add("Media/Dark/first.mkv");
    until(&library, |library| {
        is_shown(library, "Media/Dark/first.mkv")
    })
    .await;
    library.rescan().await;
    shelf.rename("elsewhere", "Media/Series");
    let new = "Media/Series/Severance/s01e01.mkv";
    until(&library, |library| is_shown(library, new)).await;
}
