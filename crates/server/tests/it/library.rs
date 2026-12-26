//! What the library shows of the folders on the disks.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use media_browser_names::Recognised;
use media_browser_server::library::{Library, Options, Series};

use crate::ignored::log;
use crate::shelf::{Shelf, at, quick, until};
use crate::support::{pattern, serve_library};

const ALIEN: &str = "Media/Alien.1979.2160p.mkv";

fn film_titles(library: &Library) -> Vec<String> {
    let films = library.films();
    films.iter().map(|film| film.title().to_owned()).collect()
}

fn recent(library: &Library) -> Vec<String> {
    let recent = library.recently_added(100);
    recent.iter().map(|item| item.file_name.clone()).collect()
}

fn names(folder: &media_browser_server::library::Folder) -> (Vec<&str>, Vec<&str>) {
    let folders = folder.folders.iter().map(|f| f.name.as_str()).collect();
    let files = folder.files.iter().map(|f| f.file_name.as_str()).collect();
    (folders, files)
}

/// Films lie loose in one folder, beside a folder for each series, laid out in any way.
#[tokio::test]
async fn one_folder_for_everything_is_sorted_into_films_and_series() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(ALIEN);
    shelf.add("Media/Alien.1979.2160p.en.srt");
    shelf.add("Media/Dune.2021.2160p.mkv");
    shelf.add("Media/Severance/Season 1/01.mkv");
    shelf.add("Media/Severance/Season 1/02.mkv");
    shelf.add("Media/Severance.S02.2160p-GRP/Severance.S02E01.mkv");
    shelf.add("Media/SEVERANCE.S03E01.mkv");
    let library = shelf.open().await;
    assert_eq!(film_titles(&library), ["Alien", "Dune"]);
    let series = library.series();
    assert_eq!(series.len(), 1);
    let seasons = series[0]
        .seasons
        .iter()
        .map(|s| (s.number, s.episodes.len()));
    assert_eq!(seasons.collect::<Vec<_>>(), [(1, 2), (2, 1), (3, 1)]);
}

#[tokio::test]
async fn films_come_and_go_with_their_files() {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.add(ALIEN);
    shelf.add("More/Brazil (1985).mp4");
    shelf.add("Media/notes.txt");
    shelf.add("Media/.hidden/Secret (2001).mkv");
    shelf.add("Media/$RECYCLE.BIN/Deleted (2002).mkv");
    let library = shelf.open().await;
    assert_eq!(film_titles(&library), ["Alien", "Brazil"]);
    let alien = library.films().remove(0);
    assert_eq!((alien.year(), &*alien.root), (Some(1979), "Media"));
    assert_eq!(alien.path, shelf.path(ALIEN));

    shelf.add("Media/Contact (1997).mkv");
    shelf.remove("More/Brazil (1985).mp4");
    shelf.add("More/Dune (2021).mkv");
    library.rescan().await;
    assert_eq!(film_titles(&library), ["Alien", "Contact", "Dune"]);
}

#[tokio::test]
async fn a_new_film_is_noticed_without_a_scan_being_asked_for() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(ALIEN);
    let library = shelf.open().await;
    shelf.add("Media/New/Contact (1997).mkv");
    until(&library, |library| library.films().len() == 2).await;
}

#[tokio::test]
async fn extras_lie_in_their_folders_only() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien (1979)/Alien (1979).mkv");
    shelf.add("Media/Alien (1979)/Extras/Interview.mkv");
    let library = shelf.open().await;
    assert_eq!(film_titles(&library), ["Alien"]);
    assert_eq!(recent(&library), ["Alien (1979).mkv"]);
    assert!(library.search("interview").films.is_empty());

    let folder = library.folder("Media/Alien (1979)").unwrap();
    assert_eq!(names(&folder), (vec!["Extras"], vec!["Alien (1979).mkv"]));
    let extras = library.folder("Media/Alien (1979)/Extras").unwrap();
    assert_eq!(names(&extras), (vec![], vec!["Interview.mkv"]));
}

#[tokio::test]
async fn folders_begin_with_the_roots() {
    let shelf = Shelf::new(&["Media", "Empty"]);
    shelf.add("Media/10 Great.mkv");
    shelf.add("Media/2 Good.mkv");
    shelf.add("Media/Größe 100%/a/Alien (1979).mkv");
    let library = shelf.open().await;
    let roots = library.folder("").unwrap();
    assert_eq!(names(&roots), (vec!["Media", "Empty"], vec![]));

    let films = library.folder("Media").unwrap();
    let files = vec!["2 Good.mkv", "10 Great.mkv"];
    assert_eq!(names(&films), (vec!["Größe 100%"], files));
    let inner = library.folder(&films.folders[0].path).unwrap();
    assert_eq!(
        (inner.name.as_str(), names(&inner).0),
        ("Größe 100%", vec!["a"])
    );

    assert!(names(&library.folder("Empty").unwrap()).1.is_empty());
    for path in ["Nowhere", "Media/Nowhere", "Media/..", "/", "Media/Größe"] {
        let folder = library.folder(path);
        assert!(folder.is_none_or(|f| f.path.is_empty()), "{path}");
    }
}

#[tokio::test]
async fn episodes_gather_in_their_series() {
    let shelf = Shelf::new(&["Series", "Media"]);
    let season = "Series/The Quiet Harbour/Season 1/The Quiet Harbour";
    shelf.add(&format!("{season} S01E03.mkv"));
    shelf.add(&format!("{season} S01E01E02.mkv"));
    shelf.add("Media/THE.QUIET.HARBOUR.S02E01.mkv");
    shelf.add("Series/The Quiet Harbour (2015)/Season 1/The Quiet Harbour (2015) S01E01.mkv");
    let library = shelf.open().await;
    assert!(library.films().is_empty());

    let series = library.series();
    let years: Vec<_> = series.iter().map(|series| series.year).collect();
    assert_eq!(years, [None, Some(2015)]);
    let episodes = |series: &Series| {
        let of_season = |season: &media_browser_server::library::Season| {
            let episodes = season.episodes.iter().map(|item| match &item.recognised {
                Recognised::Episode { episodes, .. } => episodes.clone(),
                other => panic!("{other:?}"),
            });
            (season.number, episodes.collect::<Vec<_>>())
        };
        series.seasons.iter().map(of_season).collect::<Vec<_>>()
    };
    let expected = [(1, vec![vec![1, 2], vec![3]]), (2, vec![vec![1]])];
    assert_eq!(episodes(&series[0]), expected);

    // An episode leads to its series, by an id that needs no database.
    let episode = library.item(&series[0].seasons[0].episodes[0].id).unwrap();
    let id = episode.series.unwrap();
    assert_eq!(library.series_by_id(&id).unwrap().name, series[0].name);
    library.close().await;
    shelf.forget_database();
    let library = shelf.open().await;
    assert_eq!(library.series()[0].id.to_string(), id.to_string());
}

#[tokio::test]
async fn a_search_finds_words_in_any_order_case_and_accent() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Amélie (2001).mkv");
    shelf.add("Media/The Quiet Harbour S01E01 The Storm.mkv");
    let library = shelf.open().await;
    let found = |text: &str| {
        let found = library.search(text);
        (found.films.len(), found.series.len(), found.episodes.len())
    };
    assert_eq!(found("2001 AMELIE"), (1, 0, 0));
    assert_eq!(found("quiet harb"), (0, 1, 0));
    assert_eq!(found("harbour storm"), (0, 0, 1));
    assert_eq!(found("amelie storm"), (0, 0, 0));
    assert_eq!(found("  "), (0, 0, 0));
}

#[tokio::test]
async fn the_newest_come_first_even_with_a_new_database() {
    let shelf = Shelf::new(&["Media"]);
    let day = Duration::from_secs(24 * 60 * 60);
    let harbour = "The Quiet Harbour";
    let files = [
        ("Old (1950).mkv".to_owned(), 9),
        (format!("{harbour} S01E01.mkv"), 8),
        ("Middle (1960).mkv".to_owned(), 5),
        (format!("{harbour} S01E02.mkv"), 3),
    ];
    for (name, days) in &files {
        shelf.add(&format!("Media/{name}"));
        shelf.set_modified(&format!("Media/{name}"), SystemTime::now() - *days * day);
    }
    let sorted = [
        "The Quiet Harbour S01E02.mkv",
        "Middle (1960).mkv",
        "Old (1950).mkv",
    ];
    let library = shelf.open().await;
    assert_eq!(recent(&library), sorted);

    // From now on it counts when a film came, not how old its file is.
    shelf.add("Media/Late (1940).mkv");
    shelf.set_modified("Media/Late (1940).mkv", SystemTime::now() - 20 * day);
    library.rescan().await;
    assert_eq!(recent(&library)[0], "Late (1940).mkv");
    assert_eq!(library.recently_added(1).len(), 1);
    library.close().await;
    let library = shelf.open().await;
    assert_eq!(recent(&library)[0], "Late (1940).mkv");
    library.close().await;

    shelf.forget_database();
    let library = shelf.open().await;
    assert_eq!(recent(&library)[..3], sorted);
}

#[tokio::test]
async fn a_root_that_vanishes_or_turns_empty_keeps_its_films() {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.add(ALIEN);
    shelf.add("More/Brazil (1985).mkv");
    let mut library = shelf.open().await;
    let availability = |library: &Library| {
        let films = library.films();
        let films = films.iter().map(|film| film.available).collect::<Vec<_>>();
        (films, library.folder("").unwrap().folders[0].available)
    };
    let link = shelf.link(&library, ALIEN);

    for turns_empty in [false, true] {
        shelf.rename("Media", "away");
        if turns_empty {
            std::fs::create_dir(shelf.path("Media")).unwrap();
        }
        library.rescan().await;
        assert_eq!(availability(&library), (vec![false, true], false));

        // Nor does a server started meanwhile forget them.
        library.close().await;
        library = shelf.open().await;
        assert_eq!(availability(&library), (vec![false, true], false));

        if turns_empty {
            std::fs::remove_dir(shelf.path("Media")).unwrap();
        }
        shelf.rename("away", "Media");
        library.rescan().await;
        assert_eq!(availability(&library), (vec![true, true], true));
        assert_eq!(shelf.link(&library, ALIEN), link);
    }
}

/// Other than a mount point without its disk, it is still the same folder.
#[tokio::test]
async fn a_root_that_is_really_emptied_loses_its_films() {
    let shelf = Shelf::new(&["Media"]);
    let library = shelf.open().await;
    for while_off in [false, true] {
        shelf.add(ALIEN);
        library.rescan().await;
        assert_eq!(library.films().len(), 1);
        if while_off {
            library.close().await;
        }
        shelf.remove(ALIEN);
        let library = if while_off {
            shelf.open().await
        } else {
            library.rescan().await;
            library.clone()
        };
        assert!(library.films().is_empty());
        assert!(library.folder("").unwrap().folders[0].available);
    }
}

/// Other programs remove whole seasons at any time.
#[tokio::test]
async fn a_burst_of_deletions_is_one_change() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(ALIEN);
    for n in 1..=60 {
        shelf.add(&format!(
            "Media/Severance.S01.2160p/Severance.S01E{n:02}.mkv"
        ));
        shelf.add(&format!("Media/Severance/Season 2/{n:02}.mkv"));
    }
    let gather = Duration::from_secs(3600);
    let options = Options {
        gather,
        // Nothing is read, so that nothing but the deletions changes.
        ffprobe: "no-such-program".into(),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let seasons = |library: &Library| {
        let series = library.series();
        let seasons = series.iter().flat_map(|series| &series.seasons);
        seasons
            .map(|s| (s.number, s.episodes.len()))
            .collect::<Vec<_>>()
    };
    assert_eq!(seasons(&library), [(1, 60), (2, 60)]);

    let mut events = library.events();
    std::fs::remove_dir_all(shelf.path("Media/Severance.S01.2160p")).unwrap();
    for n in 1..60 {
        shelf.remove(&format!("Media/Severance/Season 2/{n:02}.mkv"));
    }
    library.rescan().await;
    assert_eq!(seasons(&library), [(2, 1)]);
    assert_eq!(events.len(), 1);
    assert!(library.folder("Media/Severance.S01.2160p").is_none());

    // With the last episode goes the series, and its folder though that still exists.
    events = events.resubscribe();
    shelf.remove("Media/Severance/Season 2/60.mkv");
    library.rescan().await;
    assert!(library.series().is_empty());
    assert!(names(&library.folder("Media").unwrap()).0.is_empty());
    assert_eq!(events.len(), 1);
}

#[tokio::test]
async fn a_series_removed_during_a_scan_goes_as_a_whole() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(ALIEN);
    for n in 1..=40 {
        shelf.add(&format!("Media/Doomed/Season {}/{n:02}.mkv", n % 4 + 1));
    }
    shelf.open().await.close().await;

    // As another program would, once the scan has seen the first half.
    let seasons = AtomicUsize::new(0);
    let on_disk = move |folder: &Path| {
        let above = folder.parent().unwrap();
        if above.ends_with("Doomed") && seasons.fetch_add(1, Ordering::Relaxed) == 2 {
            std::fs::remove_dir_all(above).unwrap();
        }
        Ok(())
    };
    let options = Options {
        on_disk: Box::new(on_disk),
        ..quick()
    };
    let library = Library::open(&shelf.settings, options).await.unwrap();
    let episodes = |library: &Library| {
        let series = library.series();
        let seasons = series.iter().flat_map(|series| &series.seasons);
        seasons.map(|season| season.episodes.len()).sum::<usize>()
    };
    assert_eq!(episodes(&library), 40);
    until(&library, |library| episodes(library) < 40).await;
    assert_eq!(episodes(&library), 0);
    assert!(library.films()[0].available);
}

#[tokio::test]
async fn a_folder_that_cannot_be_read_keeps_its_films() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Alien (1979)/Alien (1979).mkv");
    shelf.add("Media/Brazil (1985).mkv");
    let library = shelf.open().await;
    let folder = shelf.path("Media/Alien (1979)");
    let allow = |mode| {
        std::fs::set_permissions(&folder, PermissionsExt::from_mode(mode)).unwrap();
    };
    allow(0o000);
    let is_readable = folder.read_dir().is_ok();
    library.rescan().await;
    let films = library.films();
    allow(0o755);
    if is_readable {
        return; // Root may read anything.
    }
    let films: Vec<_> = films.iter().map(|f| (f.title(), f.available)).collect();
    assert_eq!(films, [("Alien", false), ("Brazil", true)]);
    library.rescan().await;
    assert!(library.films()[0].available);
}

#[tokio::test]
async fn a_film_appears_once_it_is_copied() {
    let settle = Duration::from_millis(1500);
    let options = || Options { settle, ..quick() };
    let shelf = Shelf::new(&["Media"]);
    let day = Duration::from_secs(24 * 60 * 60);
    let copied = "Media/Brazil (1985).mkv";
    shelf.add(ALIEN);
    shelf.write(copied, "the beg");
    let library = shelf.open_with(options()).await;
    // Even at the first scan.
    assert!(library.films().is_empty());

    let mut last = Instant::now();
    for part in [
        "the beginning",
        "the beginning, the middle",
        "all of it, to the end",
    ] {
        shelf.write(copied, part);
        // Some programs give the copy the time of its original at once.
        shelf.set_modified(copied, SystemTime::now() - day);
        last = Instant::now();
        library.rescan().await;
        assert!(at(&library, copied).is_none());
    }
    until(&library, |library| library.films().len() == 2).await;
    assert!(last.elapsed() >= settle, "after {:?}", last.elapsed());
    assert_eq!(at(&library, copied).unwrap().version.size, 21);
}

/// Folders whose name begins with "hangs" don't answer while the disk is stuck.
static STUCK: Mutex<bool> = Mutex::new(false);
static FREED: Condvar = Condvar::new();

fn wait_while_stuck(folder: &Path) -> std::io::Result<()> {
    if folder
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("hangs")
    {
        let stuck = STUCK.lock().unwrap();
        drop(FREED.wait_while(stuck, |stuck| *stuck).unwrap());
    }
    Ok(())
}

struct Stuck;

impl Stuck {
    fn new() -> Self {
        *STUCK.lock().unwrap() = true;
        Self
    }
}

impl Drop for Stuck {
    fn drop(&mut self) {
        *STUCK.lock().unwrap_or_else(|e| e.into_inner()) = false;
        FREED.notify_all();
    }
}

#[tokio::test]
async fn a_hanging_disk_holds_up_neither_the_start_nor_other_roots_nor_streams() {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.add("Media/hangs/Alien (1979).mkv");
    shelf.write("More/Brazil (1985).mkv", pattern(1000));
    shelf.add("Media/Deleted.2002.mkv");
    let library = shelf.open().await;
    shelf.remove("Media/Deleted.2002.mkv");
    library.rescan().await;
    library.close().await;

    let stuck = Stuck::new();
    shelf.add("More/Contact (1997).mkv");
    let options = Options {
        stall: Duration::from_millis(300),
        on_disk: Box::new(wait_while_stuck),
        ..quick()
    };
    let library = Library::open(&shelf.settings, options).await.unwrap();
    // What was known is there before any scan.
    let titles = film_titles(&library);
    assert!(titles.starts_with(&["Alien".to_owned(), "Brazil".to_owned()]));
    assert!(!titles.contains(&"Deleted".to_owned()));
    until(&library, |library| library.films().len() == 3).await;
    until(&library, |library| !library.films()[0].available).await;
    let brazil = shelf.link(&library, "More/Brazil (1985).mkv");
    let server = serve_library(library.clone(), None).await;
    let path = brazil.strip_prefix("https://media.example").unwrap();
    assert_eq!(server.get(path, &[]).await.body, pattern(1000));

    drop(stuck);
    until(&library, |library| library.films()[0].available).await;
}

#[tokio::test]
async fn links_are_followed_but_not_in_circles() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(ALIEN);
    shelf.add("elsewhere/Severance/s01e01.mkv");
    shelf.add("elsewhere/Brazil.mkv");
    let link = |to: &str, from: &str| {
        std::os::unix::fs::symlink(shelf.path(to), shelf.path(from)).unwrap();
    };
    link("elsewhere/Severance", "Media/Severance");
    link("elsewhere/Brazil.mkv", "Media/Brazil (1985).mkv");
    link("elsewhere/nothing.mkv", "Media/Broken (2000).mkv");
    link("Media", "elsewhere/Severance/back");
    let library = shelf.open().await;
    assert_eq!(film_titles(&library), ["Alien", "Brazil"]);
    assert_eq!(library.series().len(), 1);
    assert_eq!(library.recently_added(10).len(), 3);
}

/// Whoever sets the server up looks for that line, also where the wrong folder is mounted.
#[tokio::test]
async fn the_log_tells_once_how_many_videos_a_root_has_also_when_there_are_none() {
    let log = log();
    let shelf = Shelf::new(&["Barren", "Fruitful"]);
    shelf.write("Barren/notes.txt", "no video");
    shelf.add("Fruitful/Alien.mkv");
    let library = shelf.open().await;
    for _ in 0..3 {
        library.rescan().await;
    }
    let scanned = |root: &str| log.lines(&format!("{root:?} was scanned"));
    assert_eq!(scanned("Barren").len(), 1, "{:?}", scanned("Barren"));
    assert!(scanned("Barren")[0].contains(": 0 videos"));
    assert_eq!(scanned("Fruitful").len(), 1);
    assert!(scanned("Fruitful")[0].contains(": 1 videos"));
}
