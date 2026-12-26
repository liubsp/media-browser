//! What may come between a deletion and its end: slips, other programs, scans, players and disks.

use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use http_body_util::BodyExt;
use media_browser_api::{Folder, Item, Removed, Series};
use media_browser_server::library::Options;
use tokio::time::sleep;

use crate::ignored::log;
use crate::remove::{agree, answer, asked, count, later, open, question, series, tree, video};
use crate::shelf::{Shelf, at, quick, until};
use crate::site::{Site, no_pictures};
use crate::support::{collect, pattern, send};
use crate::waiting::{Freed, Silence, soon};

const FILM: &str = "Media/Alien/Alien.1979.mkv";
const FIRST: &str = "Media/Dark/Season 1/Dark S01E01.mkv";
const SECOND: &str = "Media/Dark/Season 1/Dark S01E02.mkv";
const THIRD: &str = "Media/Dark/Season 1/Dark S01E03.mkv";

fn shelf(paths: &[&str]) -> Shelf {
    let shelf = Shelf::new(&["Media"]);
    for path in paths {
        shelf.add(path);
    }
    shelf
}

fn permit(shelf: &Shelf, path: &str, mode: u32) {
    let permissions = PermissionsExt::from_mode(mode);
    std::fs::set_permissions(shelf.path(path), permissions).unwrap();
}

/// The part of a link that a player sends.
fn sent(link: &str) -> &str {
    link.strip_prefix("https://media.example").unwrap()
}

async fn status_of(site: &Site, link: &str) -> StatusCode {
    site.server.get(sent(link), &[]).await.status
}

#[tokio::test]
async fn a_slip_deletes_nothing() {
    let shelf = shelf(&[FILM, "Media/Brazil.1985.mkv"]);
    let site = open(&shelf).await;
    let film = video(&site, FILM);
    let other = video(&site, "Media/Brazil.1985.mkv");
    let before = tree(&shelf, ".");
    let refused = async |query: &str, token: &str| {
        let reply = answer(&site, query, token).await;
        assert_eq!(reply.status, StatusCode::CONFLICT);
        assert!(tree(&shelf, ".") == before);
    };

    // The second press of a double one, and those that follow it.
    let early = question(&site, &film).await;
    refused(&film, &early.token).await;
    later(Duration::from_secs(2)).await;
    refused(&film, &early.token).await;

    let late = question(&site, &film).await;
    later(Duration::from_secs(10 * 60)).await;
    refused(&film, &late.token).await;

    let another = question(&site, &other).await;
    assert_ne!(another.token, late.token);
    later(Duration::from_secs(2)).await;
    refused(&film, &another.token).await;
    refused(&film, "0123456789abcdef").await;

    let good = question(&site, &film).await;
    assert_eq!(agree(&site, &film, &good).await.deleted, 1);
    let left = tree(&shelf, ".");
    let again = answer(&site, &film, &good.token).await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert!(tree(&shelf, ".") == left);
}

/// The pages come from the server that asks this one, so no browser has to be let in from elsewhere.
#[tokio::test]
async fn no_page_from_elsewhere_can_ask_for_it() {
    let shelf = shelf(&[FILM]);
    let site = open(&shelf).await;
    let query = video(&site, FILM);
    let token = question(&site, &query).await.token;
    let foreign = [
        ("origin", "https://elsewhere.example"),
        ("access-control-request-method", "DELETE"),
    ];
    for (method, path) in [
        (Method::OPTIONS, format!("/api/removals/{token}?{query}")),
        (Method::GET, format!("/api/removals?{query}")),
        (Method::DELETE, format!("/api/removals/{token}?{query}")),
    ] {
        let mut connection = site.server.connect().await;
        let reply = collect(send(&mut connection, method, &path, &foreign).await).await;
        let allows = |name: &str| name.starts_with("access-control");
        assert!(!reply.headers.keys().any(|name| allows(name.as_str())));
    }
}

#[tokio::test]
async fn a_question_that_makes_no_sense_is_refused() {
    let shelf = shelf(&[FILM, FIRST]);
    let site = open(&shelf).await;
    let (film, series) = (video(&site, FILM), series(&site, "Dark"));
    for (query, status) in [
        (String::new(), StatusCode::BAD_REQUEST),
        (format!("{film}&{series}"), StatusCode::BAD_REQUEST),
        (format!("{film}&season=1"), StatusCode::BAD_REQUEST),
        ("item=../../etc".to_owned(), StatusCode::NOT_FOUND),
        ("item=0123456789abcdef".to_owned(), StatusCode::NOT_FOUND),
        (format!("{series}&season=7"), StatusCode::NOT_FOUND),
    ] {
        assert_eq!(asked(&site, &query).await.status, status, "{query}");
    }
}

#[tokio::test]
async fn nothing_goes_if_the_files_are_others_than_the_question_said() {
    let shelf = shelf(&[FIRST, SECOND, "Media/Dark/poster.jpg"]);
    let site = open(&shelf).await;
    let query = series(&site, "Dark");
    let changes: [&dyn Fn(); 5] = [
        &|| shelf.add("Media/Dark/Season 1/Dark S01E01.srt"),
        &|| shelf.write("Media/Dark/poster.jpg", "another picture"),
        &|| shelf.add("Media/Dark/letter.docx"),
        &|| shelf.add(THIRD),
        &|| shelf.write(FIRST, "a better copy"),
    ];
    for change in changes {
        let asked = question(&site, &query).await;
        change();
        let before = tree(&shelf, ".");
        later(Duration::from_secs(1)).await;
        let reply = answer(&site, &query, &asked.token).await;
        assert_eq!(reply.status, StatusCode::CONFLICT);
        assert!(tree(&shelf, ".") == before);
        site.library.rescan().await;
    }
    let asked = question(&site, &query).await;
    assert_eq!((asked.videos, asked.subtitles, asked.extras), (3, 1, 1));
    assert!(asked.others_stay);
    assert_eq!(agree(&site, &query, &asked).await.deleted, 5);
    let left = tree(&shelf, "Media");
    let left: Vec<&str> = left.keys().map(String::as_str).collect();
    assert_eq!(left, ["Media/Dark/", "Media/Dark/letter.docx"]);
}

/// The new version is listed only once it stayed the same for a while, so nobody was shown what would go.
#[tokio::test]
async fn a_video_that_is_being_replaced_is_not_deleted() {
    let shelf = shelf(&[FILM]);
    let options = Options {
        gather: Duration::from_secs(60 * 60),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = video(&site, FILM);
    shelf.write(FILM, "a better copy");
    assert_eq!(asked(&site, &query).await.status, StatusCode::FORBIDDEN);
    assert!(shelf.path(FILM).exists());
}

#[tokio::test]
async fn what_another_program_took_first_counts_as_deleted() {
    let shelf = shelf(&[
        FIRST,
        "Media/Dark/Season 1/Dark S01E01.srt",
        SECOND,
        "Media/Dark/Season 1/Dark S01E02.srt",
        THIRD,
    ]);
    // It learns nothing by itself.
    let options = Options {
        gather: Duration::from_secs(60 * 60),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = format!("{}&season=1", series(&site, "Dark"));
    shelf.remove(FIRST);
    let asked = question(&site, &query).await;
    // The subtitles of the one that went belong to nothing else.
    assert_eq!((asked.videos, asked.subtitles, asked.extras), (2, 2, 0));
    shelf.remove(SECOND);
    let done = agree(&site, &query, &asked).await;
    assert_eq!((done.deleted, done.refused.len()), (4, 0));
    assert!(tree(&shelf, "Media").is_empty());
    assert!(site.library.series().is_empty());
}

#[tokio::test]
async fn what_is_gone_altogether_needs_no_second_answer() {
    let shelf = shelf(&[FILM, "Media/Brazil.1985.mkv"]);
    let site = open(&shelf).await;
    for path in [FILM, "Media/Brazil.1985.mkv"] {
        let query = video(&site, path);
        let asked = question(&site, &query).await;
        shelf.remove(path);
        if path == FILM {
            site.library.rescan().await;
        }
        let done = agree(&site, &query, &asked).await;
        assert_eq!((done.deleted, done.refused.len()), (1, 0));
        let reply = crate::remove::asked(&site, &query).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn a_link_ends_with_its_file_for_good() {
    let copy = "Media/Copies/Alien.1979.mkv";
    let shelf = shelf(&[FILM, copy, "Media/Brazil.1985.mkv", FIRST]);
    shelf.write(FILM, "alike");
    shelf.write(copy, "alike");
    let time = std::time::SystemTime::now() - Duration::from_secs(3600);
    shelf.set_modified(FILM, time);
    shelf.set_modified(copy, time);
    let site = open(&shelf).await;
    let link = |site: &Site, path: &str| shelf.link(&site.library, path);
    let ended = link(&site, FILM);
    let others = [copy, "Media/Brazil.1985.mkv", FIRST];
    let kept = others.map(|path| link(&site, path));
    assert_eq!(status_of(&site, &ended).await, StatusCode::OK);

    let query = video(&site, FILM);
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    // Neither its copy nor what comes to its place answers.
    assert_eq!(status_of(&site, &ended).await, StatusCode::NOT_FOUND);
    shelf.write(FILM, "alike");
    shelf.set_modified(FILM, time);
    site.library.rescan().await;
    let new = link(&site, FILM);
    assert_ne!(new, ended);
    site.close().await;

    let site = open(&shelf).await;
    assert_eq!(status_of(&site, &ended).await, StatusCode::NOT_FOUND);
    assert_eq!(link(&site, FILM), new);
    assert_eq!(others.map(|path| link(&site, path)), kept);
    for link in kept.iter().chain([&new]) {
        assert_eq!(status_of(&site, link).await, StatusCode::OK);
    }
}

/// A video that came as a copy answers for two links.
#[tokio::test]
async fn all_links_of_a_video_end() {
    let shelf = shelf(&["Media/Old/Alien.1979.mkv"]);
    let site = open(&shelf).await;
    let old = shelf.link(&site.library, "Media/Old/Alien.1979.mkv");
    let content = std::fs::read(shelf.path("Media/Old/Alien.1979.mkv")).unwrap();
    let modified = std::fs::metadata(shelf.path("Media/Old/Alien.1979.mkv")).unwrap();
    shelf.write("Media/New/Alien.1979.mkv", content);
    shelf.set_modified("Media/New/Alien.1979.mkv", modified.modified().unwrap());
    site.library.rescan().await;
    let new = shelf.link(&site.library, "Media/New/Alien.1979.mkv");
    assert_ne!(old, new);
    shelf.remove("Media/Old/Alien.1979.mkv");
    site.library.rescan().await;
    for link in [&old, &new] {
        assert_eq!(status_of(&site, link).await, StatusCode::OK);
    }
    let query = video(&site, "Media/New/Alien.1979.mkv");
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    site.close().await;
    let site = open(&shelf).await;
    for link in [&old, &new] {
        assert_eq!(status_of(&site, link).await, StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn a_film_that_plays_goes_on_to_its_end() {
    let shelf = shelf(&[]);
    let film = pattern(16 << 20);
    shelf.write(FILM, &film);
    let site = open(&shelf).await;
    let link = shelf.link(&site.library, FILM);
    let mut connection = site.server.connect().await;
    let mut playing = send(&mut connection, Method::GET, sent(&link), &[]).await;
    let first = playing.body_mut().frame().await.unwrap().unwrap();
    let mut seen = first.into_data().unwrap().to_vec();

    let query = video(&site, FILM);
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    assert!(!shelf.path("Media/Alien").exists());
    assert_eq!(status_of(&site, &link).await, StatusCode::NOT_FOUND);
    seen.extend(collect(playing).await.body);
    assert!(seen == film);
}

/// It saw the film before that was deleted, and ends after.
#[tokio::test]
async fn a_scan_meanwhile_brings_nothing_back() {
    let film = "Media/Alien.1979.mkv";
    let shelf = shelf(&[film, "Media/Later/Brazil.1985.mkv"]);
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let (disk, last) = (silence.clone(), shelf.path("Media/Later"));
    let options = Options {
        on_disk: Box::new(move |path| {
            // The folders in a root come after its files.
            if path == last {
                disk.wait();
            }
            Ok(())
        }),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let kept = shelf.link(&site.library, "Media/Later/Brazil.1985.mkv");
    let query = video(&site, film);
    let asked = question(&site, &query).await;

    silence.begin();
    let library = site.library.clone();
    let scan = tokio::spawn(async move { library.rescan().await });
    soon(|| silence.waiting() == 1).await;
    agree(&site, &query, &asked).await;
    assert!(at(&site.library, film).is_none());
    let mut events = site.library.events();
    silence.end();
    scan.await.unwrap();
    site.library.rescan().await;
    // Not even for a moment.
    assert!(events.try_recv().is_err(), "something changed");
    assert!(at(&site.library, film).is_none());
    assert_eq!(
        shelf.link(&site.library, "Media/Later/Brazil.1985.mkv"),
        kept
    );
}

/// Holds up a deletion before its first file. The question looks at the disk, the answer does so again, and then come
/// the files.
fn held(shelf: &Shelf, silence: &Silence) -> Options {
    let (silence, root) = (silence.clone(), shelf.path("Media"));
    let looks = AtomicUsize::new(0);
    Options {
        on_request: Arc::new(move |path| {
            if path == root && looks.fetch_add(1, Ordering::Relaxed) >= 2 {
                silence.wait();
            }
        }),
        ..quick()
    }
}

#[tokio::test]
async fn a_whole_scan_meanwhile_decides_nothing_about_what_goes() {
    let shelf = shelf(&[FIRST, SECOND, FILM]);
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let options = held(&shelf, &silence);
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = series(&site, "Dark");
    let link = shelf.link(&site.library, FIRST);
    let asked = question(&site, &query).await;
    silence.begin();
    let deletion = async {
        // One is another file by the time its turn comes.
        let done = agree(&site, &query, &asked).await;
        assert_eq!(
            (done.deleted, done.refused),
            (1, vec!["Dark S01E01.mkv".to_owned()])
        );
    };
    let meanwhile = async {
        soon(|| silence.waiting() == 1).await;
        shelf.write(FIRST, "a better copy");
        site.library.rescan().await;
        assert_eq!(site.library.series()[0].seasons[0].episodes.len(), 2);
        silence.end();
    };
    tokio::join!(deletion, meanwhile);
    site.library.rescan().await;
    // What stayed is the scans' business again.
    let episodes = &site.library.series()[0].seasons[0].episodes;
    let sizes: Vec<_> = episodes
        .iter()
        .map(|episode| episode.version.size)
        .collect();
    assert_eq!(sizes, ["a better copy".len() as u64]);
    assert_eq!(status_of(&site, &link).await, StatusCode::OK);
    assert!(at(&site.library, FILM).is_some());
}

/// Runs `meanwhile` after the answer came and before the first file goes.
async fn agree_while(
    shelf: &Shelf,
    query: impl Fn(&Site) -> String,
    links: &[&str],
    meanwhile: impl Fn(),
) -> (Site, Vec<String>, Removed) {
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let site = Site::open(shelf, held(shelf, &silence), no_pictures()).await;
    let links = links.iter().map(|path| shelf.link(&site.library, path));
    let links = links.collect();
    let query = query(&site);
    let asked = question(&site, &query).await;
    silence.begin();
    let act = async {
        soon(|| silence.waiting() == 1).await;
        meanwhile();
        silence.end();
    };
    let (done, ()) = tokio::join!(agree(&site, &query, &asked), act);
    (site, links, done)
}

#[tokio::test]
async fn a_series_that_is_moved_away_while_it_goes_keeps_its_links() {
    let shelf = shelf(&[FIRST, "Media/Dark/Season 1/Dark S01E01.srt", SECOND, THIRD]);
    let all = |site: &Site| series(site, "Dark");
    let (site, links, done) = agree_while(&shelf, all, &[FIRST, SECOND, THIRD], || {
        shelf.rename("Media/Dark", "Media/Dark (keep)");
    })
    .await;
    // To whoever asked, they are gone from there.
    assert_eq!((done.deleted, done.refused.len()), (4, 0));
    assert_eq!(tree(&shelf, "Media").len(), 6);
    site.library.rescan().await;
    for link in &links {
        assert_eq!(status_of(&site, link).await, StatusCode::OK);
    }
    site.close().await;
    let site = open(&shelf).await;
    for link in &links {
        assert_eq!(status_of(&site, link).await, StatusCode::OK);
    }
}

/// Only what the server deleted itself has ended.
#[tokio::test]
async fn an_episode_that_is_moved_away_leaves_what_waits_for_it() {
    let subtitles = "Media/Dark/Season 1/Dark S01E01.srt";
    let shelf = shelf(&[FIRST, subtitles, SECOND, "Media/Dark/Season 1/cover.jpg"]);
    let all = |site: &Site| series(site, "Dark");
    let kept = "Media/Kept/Dark S01E01.mkv";
    let (site, links, done) = agree_while(&shelf, all, &[FIRST, SECOND], || {
        shelf.rename(FIRST, kept);
    })
    .await;
    assert_eq!(done.deleted, 2);
    assert_eq!(done.refused, ["Dark S01E01.srt", "cover.jpg"]);
    assert!(shelf.path(subtitles).exists() && !shelf.path(SECOND).exists());
    site.library.rescan().await;
    assert_eq!(status_of(&site, &links[0]).await, StatusCode::OK);
    assert_eq!(status_of(&site, &links[1]).await, StatusCode::NOT_FOUND);
    assert_eq!(shelf.link(&site.library, kept), links[0]);
}

/// The library itself looks at the file every few seconds only.
#[tokio::test]
async fn what_is_left_out_just_now_stays() {
    let shelf = shelf(&[FIRST, SECOND, "Media/Dark/poster.jpg"]);
    shelf.write("Media/.mediaignore", "poster.jpg\n");
    let options = Options {
        between_rules: Duration::from_secs(60 * 60),
        gather: Duration::from_secs(60 * 60),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = series(&site, "Dark");
    let before = question(&site, &query).await;
    shelf.write("Media/.mediaignore", "Dark S01E02.mkv\n");
    let there = tree(&shelf, "Media");
    later(Duration::from_secs(1)).await;
    let reply = answer(&site, &query, &before.token).await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert!(tree(&shelf, "Media") == there);

    let asked = question(&site, &query).await;
    assert!(asked.videos == 1 && asked.others_stay);
    agree(&site, &query, &asked).await;
    let left: Vec<String> = tree(&shelf, "Media").into_keys().collect();
    let kept = ["Media/Dark/Season 1/", SECOND, "Media/Dark/poster.jpg"];
    assert_eq!(
        left,
        [&["Media/.mediaignore", "Media/Dark/"], &kept[..]].concat()
    );

    // Of all that was asked for, nothing may go.
    shelf.write("Media/.mediaignore", "Season 1/\n");
    let refused = crate::remove::asked(&site, &query).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);

    // Nor does it count any longer than it is there.
    shelf.remove("Media/.mediaignore");
    let query = video(&site, SECOND);
    let asked = question(&site, &query).await;
    assert!(!asked.others_stay);
    assert_eq!(agree(&site, &query, &asked).await.deleted, 2);
    assert_eq!(tree(&shelf, "Media").len(), 0);
}

/// Of two who delete the same at once.
#[tokio::test]
async fn what_goes_already_is_not_deleted_twice() {
    let shelf = shelf(&[FILM]);
    let site = open(&shelf).await;
    let query = video(&site, FILM);
    let [first, second] = [question(&site, &query).await, question(&site, &query).await];
    later(Duration::from_secs(1)).await;
    let (first, second) = tokio::join!(
        answer(&site, &query, &first.token),
        answer(&site, &query, &second.token)
    );
    let mut statuses = [first.status, second.status];
    statuses.sort();
    assert_eq!(statuses[0], StatusCode::OK);
    assert!(tree(&shelf, "Media").is_empty());
    assert!([StatusCode::OK, StatusCode::CONFLICT].contains(&statuses[1]));
}

#[tokio::test]
async fn a_deletion_goes_on_when_nobody_waits_for_it() {
    let shelf = shelf(&[FILM]);
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let options = held(&shelf, &silence);
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = video(&site, FILM);
    let asked = question(&site, &query).await;
    later(Duration::from_secs(1)).await;
    silence.begin();
    tokio::select! {
        _ = answer(&site, &query, &asked.token) => panic!("the disk hangs"),
        () = soon(|| silence.waiting() == 1) => {}
    }
    // Whoever asked hung up.
    sleep(Duration::from_millis(100)).await;
    silence.end();
    soon(|| !shelf.path("Media/Alien").exists()).await;
    until(&site.library, |library| at(library, FILM).is_none()).await;
}

#[tokio::test]
async fn a_server_that_stops_begins_with_no_other_file() {
    let shelf = shelf(&[FILM]);
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let options = held(&shelf, &silence);
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = video(&site, FILM);
    let asked = question(&site, &query).await;
    silence.begin();
    let library = site.library.clone();
    let deletion = agree(&site, &query, &asked);
    let stop = async {
        soon(|| silence.waiting() == 1).await;
        let closing = tokio::spawn(async move { library.close().await });
        sleep(Duration::from_millis(100)).await;
        silence.end();
        closing.await.unwrap();
    };
    let (done, ()) = tokio::join!(deletion, stop);
    assert_eq!((done.deleted, done.refused.len()), (0, 1));
    assert!(shelf.path(FILM).exists());
}

#[tokio::test]
async fn the_last_film_of_a_root_leaves_a_root_that_goes_on() {
    let shelf = shelf(&[FILM]);
    let site = open(&shelf).await;
    let query = video(&site, FILM);
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    site.library.rescan().await;
    let root = async |site: &Site| site.json::<Folder>("/api/folders?path=Media").await;
    assert!(root(&site).await.available);
    site.close().await;

    let site = open(&shelf).await;
    assert!(root(&site).await.available);
    shelf.add("Media/Brazil.1985.mkv");
    site.library.rescan().await;
    let query = video(&site, "Media/Brazil.1985.mkv");
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    assert!(tree(&shelf, "Media").is_empty());
}

/// As NFS keeps a file that somebody plays.
#[tokio::test]
async fn a_folder_goes_once_the_last_player_is_done() {
    let kept = "Media/Dark/Season 1/.nfs00000000012ab";
    let shelf = shelf(&[FIRST, kept]);
    let options = || Options {
        minute: Duration::from_millis(50),
        ..quick()
    };
    let site = Site::open(&shelf, options(), no_pictures()).await;
    let query = video(&site, FIRST);
    let asked = question(&site, &query).await;
    assert_eq!((count(&asked), asked.others_stay), (1, false));
    let done = agree(&site, &query, &asked).await;
    assert_eq!((done.deleted, done.refused.len()), (1, 0));
    sleep(Duration::from_millis(200)).await;
    assert!(shelf.path(kept).exists());
    site.close().await;

    let site = Site::open(&shelf, options(), no_pictures()).await;
    sleep(Duration::from_millis(200)).await;
    assert!(shelf.path(kept).exists());
    shelf.remove(kept);
    soon(|| tree(&shelf, "Media").is_empty()).await;
    site.close().await;

    // Whoever makes a folder of that name now keeps it.
    std::fs::create_dir_all(shelf.path("Media/Dark/Season 1")).unwrap();
    let _site = Site::open(&shelf, options(), no_pictures()).await;
    sleep(Duration::from_millis(300)).await;
    assert!(shelf.path("Media/Dark/Season 1").exists());
}

#[tokio::test]
async fn a_folder_that_somebody_uses_again_stays() {
    let kept = "Media/Alien/.nfs00000000012ab";
    let shelf = shelf(&[FILM, kept]);
    let minute = Duration::from_millis(50);
    let options = Options { minute, ..quick() };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = video(&site, FILM);
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    shelf.add("Media/Alien/letter.docx");
    sleep(4 * minute).await;
    shelf.remove(kept);
    sleep(4 * minute).await;
    assert!(shelf.path("Media/Alien/letter.docx").exists());
}

#[tokio::test]
async fn half_a_deletion_tells_what_stayed() {
    let locked = "Media/Dark/Season 2/Dark S02E01.mkv";
    let subtitles = "Media/Dark/Season 2/Dark S02E01.srt";
    let shelf = shelf(&[FIRST, SECOND, locked, subtitles, "Media/Dark/poster.jpg"]);
    let site = open(&shelf).await;
    let query = series(&site, "Dark");
    let asked = question(&site, &query).await;
    permit(&shelf, "Media/Dark/Season 2", 0o555);
    let done = agree(&site, &query, &asked).await;
    assert_eq!(done.deleted, 2);
    let mut refused = done.refused;
    refused.sort();
    // What belongs to a video that stays stays with it.
    let stayed = ["Dark S02E01.mkv", "Dark S02E01.srt", "poster.jpg"];
    assert_eq!(refused, stayed);
    let left = tree(&shelf, "Media");
    let left: Vec<&str> = left.keys().map(String::as_str).collect();
    let folders = ["Media/Dark/", "Media/Dark/Season 2/"];
    assert_eq!(
        left,
        [
            folders[0],
            folders[1],
            locked,
            subtitles,
            "Media/Dark/poster.jpg"
        ]
    );

    // The catalogue tells the same, and that no more can go.
    site.library.rescan().await;
    let id = query.trim_start_matches("series=");
    let page: Series = site.json(&format!("/api/series/{id}")).await;
    let episodes = page.seasons.iter().flat_map(|season| &season.episodes);
    let names: Vec<_> = episodes.map(|episode| &episode.file.name).collect();
    assert_eq!(names, ["Dark S02E01.mkv"]);
    assert!(!page.deletable);
    assert_eq!(
        crate::remove::asked(&site, &query).await.status,
        StatusCode::FORBIDDEN
    );
    permit(&shelf, "Media/Dark/Season 2", 0o755);
    site.library.rescan().await;
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    assert!(tree(&shelf, "Media").is_empty());
}

#[tokio::test]
async fn where_the_server_may_not_write_nothing_is_offered() {
    let shelf = shelf(&[FILM]);
    let site = open(&shelf).await;
    let query = video(&site, FILM);
    let deletable = async || match site.item(FILM).await {
        Item::Film(film) => film.file.deletable,
        _ => panic!("a film"),
    };
    assert!(deletable().await);
    let asked = question(&site, &query).await;
    permit(&shelf, "Media/Alien", 0o555);
    site.library.rescan().await;
    assert!(!deletable().await);
    let refused = crate::remove::asked(&site, &query).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    later(Duration::from_secs(1)).await;
    let refused = answer(&site, &query, &asked.token).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(shelf.path(FILM).exists());
    permit(&shelf, "Media/Alien", 0o755);
}

/// Without its disk a root is an empty folder, in which every file seems to be deleted already.
#[tokio::test]
async fn from_a_disk_that_is_away_nothing_can_be_deleted() {
    let shelf = shelf(&[FILM]);
    let options = Options {
        gather: Duration::from_secs(60 * 60),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let query = video(&site, FILM);
    let link = shelf.link(&site.library, FILM);
    let first = question(&site, &query).await;
    shelf.rename("Media", "away");
    std::fs::create_dir(shelf.path("Media")).unwrap();
    later(Duration::from_secs(1)).await;
    // Before a scan knows, and after.
    let reply = answer(&site, &query, &first.token).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    site.library.rescan().await;
    let reply = asked(&site, &query).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert!(matches!(site.item(FILM).await, Item::Film(film)
        if !film.file.available && !film.file.deletable));

    std::fs::remove_dir(shelf.path("Media")).unwrap();
    shelf.rename("away", "Media");
    site.library.rescan().await;
    assert_eq!(status_of(&site, &link).await, StatusCode::OK);
    let asked = question(&site, &query).await;
    assert_eq!(agree(&site, &query, &asked).await.deleted, 1);
}

#[tokio::test]
async fn each_deletion_is_one_line_of_the_log() {
    let log = log();
    let film = "Media/Alien\n1979/Alien.1979.mkv";
    let shelf = shelf(&[film]);
    let site = open(&shelf).await;
    let query = video(&site, film);
    let asked = question(&site, &query).await;
    agree(&site, &query, &asked).await;
    let folder = shelf.path("Media");
    let lines = log.lines(folder.to_str().unwrap());
    let lines: Vec<_> = lines.iter().filter(|l| l.contains("deleted")).collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("Alien\\n1979/Alien.1979.mkv"));
}
