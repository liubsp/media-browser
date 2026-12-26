//! What a deletion takes and what it leaves, on real folders: each test compares everything there is before and after.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_api::{Item, Removal, Removed, Series, Tile};
use media_browser_server::settings::Root;
use tokio::time::{advance, pause, resume};

use crate::shelf::{Shelf, at, quick};
use crate::site::{Site, no_pictures};
use crate::support::Reply;

/// Everything under a folder of the shelf but the server's own notes: folders end in a slash, links tell where they lead,
/// files what they hold.
pub fn tree(shelf: &Shelf, folder: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(shelf.path(&folder)).unwrap() {
            let entry = entry.unwrap();
            let path = format!("{folder}/{}", entry.file_name().to_str().unwrap());
            if path == "./data" {
                continue;
            }
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                found.insert(format!("{path}/"), String::new());
                folders.push(path);
            } else if kind.is_symlink() {
                let to = std::fs::read_link(entry.path()).unwrap();
                found.insert(path, format!("-> {}", to.display()));
            } else {
                let content = std::fs::read(entry.path()).unwrap();
                let modified = entry.metadata().unwrap().modified().unwrap();
                let content = String::from_utf8_lossy(&content).into_owned();
                found.insert(path, format!("{content} {modified:?}"));
            }
        }
    }
    found
}

/// Without a test having to wait. The time stands still for no longer than this takes.
pub async fn later(by: Duration) {
    pause();
    advance(by).await;
    resume();
}

pub async fn open(shelf: &Shelf) -> Site {
    Site::open(shelf, quick(), no_pictures()).await
}

/// The question's query for the video at this path.
pub fn video(site: &Site, path: &str) -> String {
    let item = at(&site.library, path).unwrap_or_else(|| panic!("{path} isn't listed"));
    format!("item={}", item.id)
}

pub fn series(site: &Site, name: &str) -> String {
    let series = site.library.series();
    let series = series.iter().find(|series| series.name == name);
    format!("series={}", series.expect("the series").id)
}

pub async fn asked(site: &Site, query: &str) -> Reply {
    site.server
        .get(&format!("/api/removals?{query}"), &[])
        .await
}

pub async fn question(site: &Site, query: &str) -> Removal {
    let reply = asked(site, query).await;
    assert_eq!(reply.status, StatusCode::OK, "{query}");
    serde_json::from_slice(&reply.body).unwrap()
}

pub async fn answer(site: &Site, query: &str, token: &str) -> Reply {
    let path = format!("/api/removals/{token}?{query}");
    site.server.delete(&path).await
}

/// Answers the question, once somebody could have read it.
pub async fn agree(site: &Site, query: &str, question: &Removal) -> Removed {
    later(Duration::from_secs(1)).await;
    let reply = answer(site, query, &question.token).await;
    assert_eq!(reply.status, StatusCode::OK, "{query}");
    serde_json::from_slice(&reply.body).unwrap()
}

/// How many files the question tells of.
pub fn count(question: &Removal) -> usize {
    question.videos + question.subtitles + question.extras
}

/// Deletes it, and checks that exactly `gone` went, folders included, and that the question had told so.
pub async fn takes(shelf: &Shelf, site: &Site, query: &str, gone: &[&str]) -> Removal {
    let before = tree(shelf, ".");
    let gone: BTreeSet<String> = gone.iter().map(|path| format!("./{path}")).collect();
    let files = gone.iter().filter(|path| !path.ends_with('/'));
    let (files, bytes) = files.fold((0, 0), |(files, bytes), path| {
        let there = std::fs::symlink_metadata(shelf.path(path)).unwrap();
        (files + 1, bytes + there.len())
    });
    let question = question(site, query).await;
    assert!(tree(shelf, ".") == before, "a question deletes nothing");
    let removed = agree(site, query, &question).await;

    let after = tree(shelf, ".");
    let mut expected = before;
    expected.retain(|path, _| !gone.contains(path));
    let names = |tree: &BTreeMap<String, String>| tree.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&after), names(&expected), "{query}");
    assert!(after == expected, "what stays was changed");
    assert_eq!(
        (count(&question), question.bytes),
        (files, bytes),
        "{question:?}"
    );
    assert_eq!((removed.deleted, removed.refused), (files, Vec::new()));
    question
}

pub fn add(shelf: &Shelf, paths: &[&str]) {
    for path in paths {
        shelf.add(path);
    }
}

#[tokio::test]
async fn a_film_takes_its_own_folder_along() {
    let shelf = Shelf::new(&["Media"]);
    let film = [
        "Media/Films/Alien (1979)/Alien (1979).mkv",
        "Media/Films/Alien (1979)/Alien (1979).en.srt",
        "Media/Films/Alien (1979)/Alien (1979).sub",
        "Media/Films/Alien (1979)/Alien (1979)-trailer.mp4",
        "Media/Films/Alien (1979)/Sample/alien-sample.mkv",
        "Media/Films/Alien (1979)/Extras/Making of.mkv",
        "Media/Films/Alien (1979)/Subs/German.srt",
        "Media/Films/Alien (1979)/poster.jpg",
        "Media/Films/Alien (1979)/movie.nfo",
        "Media/Films/Alien (1979)/.DS_Store",
    ];
    add(&shelf, &film);
    add(&shelf, &["Media/Films/Brazil.1985.mkv", "Media/poster.jpg"]);
    std::fs::create_dir_all(shelf.path("Media/Films/Alien (1979)/empty/emptier")).unwrap();
    let site = open(&shelf).await;
    let folders = [
        "Media/Films/Alien (1979)/",
        "Media/Films/Alien (1979)/Sample/",
        "Media/Films/Alien (1979)/Extras/",
        "Media/Films/Alien (1979)/Subs/",
        "Media/Films/Alien (1979)/empty/",
        "Media/Films/Alien (1979)/empty/emptier/",
    ];
    let query = video(&site, film[0]);
    let question = takes(&shelf, &site, &query, &[&film[..], &folders].concat()).await;
    assert_eq!(
        (question.title.as_deref(), question.videos),
        (Some("Alien"), 1)
    );
    // The rest are a trailer, a sample, an extra, a poster, a description and what a Mac adds.
    assert_eq!((question.subtitles, question.extras), (3, 6));
    assert!(!question.others_stay);
    // It is gone at once, and its extras with it.
    let films: Vec<Tile> = site.json("/api/films").await;
    assert_eq!(films.len(), 1);
    assert_eq!(site.library.by_name().len(), 1);
    assert_eq!(asked(&site, &query).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_loose_film_takes_only_what_has_its_name() {
    let shelf = Shelf::new(&["Media"]);
    add(
        &shelf,
        &[
            "Media/Alien.mkv",
            "Media/Alien.srt",
            "Media/Alien.en.forced.srt",
            "Media/Alien (German).ass",
            "Media/Alien.pt-BR.srt",
            "Media/Alien.idx",
            "Media/Alien.nfo",
            "Media/Alien.jpg",
            // Not its own, or not for certain.
            "Media/Alien 2.mkv",
            "Media/Alien 2.srt",
            "Media/Alien 3.srt",
            "Media/Alien.Covenant.srt",
            "Media/Alien II.srt",
            "Media/Aliens.srt",
            "Media/Alien 2.nfo",
            "Media/Alien Cover.mkv",
            "Media/Alien Cover.nfo",
            "Media/Aliens.jpg",
            "Media/notes.txt",
            "Media/Sample/other-sample.mkv",
        ],
    );
    std::fs::create_dir(shelf.path("Media/empty")).unwrap();
    let site = open(&shelf).await;
    let question = takes(
        &shelf,
        &site,
        &video(&site, "Media/Alien.mkv"),
        &[
            "Media/Alien.mkv",
            "Media/Alien.srt",
            "Media/Alien.en.forced.srt",
            "Media/Alien (German).ass",
            "Media/Alien.pt-BR.srt",
            "Media/Alien.idx",
            "Media/Alien.nfo",
            "Media/Alien.jpg",
        ],
    )
    .await;
    assert!(!question.others_stay, "the root was never to go");
}

#[tokio::test]
async fn a_film_beside_another_leaves_what_may_be_the_others() {
    let shelf = Shelf::new(&["Media"]);
    let folder = "Media/Alien";
    for name in [
        "Alien 1979.mkv",
        "Alien 1979.srt",
        "Alien 2 1986.mkv",
        "Alien 2 1986.en.srt",
        "poster.jpg",
        "Sample/sample.mkv",
        "unknown.xyz",
    ] {
        shelf.add(&format!("{folder}/{name}"));
    }
    let site = open(&shelf).await;
    let query = video(&site, "Media/Alien/Alien 1979.mkv");
    let gone = ["Media/Alien/Alien 1979.mkv", "Media/Alien/Alien 1979.srt"];
    let question = takes(&shelf, &site, &query, &gone).await;
    assert!(!question.others_stay);
    // The second is the last.
    let query = video(&site, "Media/Alien/Alien 2 1986.mkv");
    let question = takes(
        &shelf,
        &site,
        &query,
        &[
            "Media/Alien/Alien 2 1986.mkv",
            "Media/Alien/Alien 2 1986.en.srt",
            "Media/Alien/poster.jpg",
            "Media/Alien/Sample/sample.mkv",
            "Media/Alien/Sample/",
        ],
    )
    .await;
    assert!(question.others_stay);
}

/// A subtitle file goes only if no video that stays has its name.
#[tokio::test]
async fn two_files_of_one_name_share_their_subtitles() {
    let shelf = Shelf::new(&["Media"]);
    add(
        &shelf,
        &["Media/Alien.mkv", "Media/Alien.mp4", "Media/Alien.srt"],
    );
    let site = open(&shelf).await;
    let query = video(&site, "Media/Alien.mkv");
    takes(&shelf, &site, &query, &["Media/Alien.mkv"]).await;
    let query = video(&site, "Media/Alien.mp4");
    let gone = ["Media/Alien.mp4", "Media/Alien.srt"];
    takes(&shelf, &site, &query, &gone).await;
}

#[tokio::test]
async fn an_episode_a_season_and_a_series_over_two_roots() {
    let shelf = Shelf::new(&["Media", "More"]);
    add(
        &shelf,
        &[
            "Media/Alien.1979.mkv",
            "Media/Dark/poster.jpg",
            "Media/Dark/Season 1/Dark S01E01.mkv",
            "Media/Dark/Season 1/Dark S01E01.srt",
            "Media/Dark/Season 1/Dark S01E02.mkv",
            "Media/Dark/Season 1/Dark S01E02-thumb.jpg",
            "Media/Dark/Season 2/Dark S02E01.mkv",
            "Media/Dark/Season 2/Dark S02E02.mkv",
            "Media/Dark/Season 2/cover.jpg",
            "Media/Dark/Season 3/Dark S03E01.mkv",
            "Media/Dark/Extras/Featurette.mkv",
            "More/Dark S04E01.mkv",
            "More/Dark S04E01.srt",
            "More/Heat.1995.mkv",
        ],
    );
    let site = open(&shelf).await;
    let all = series(&site, "Dark");
    let page: Series = site
        .json(&format!(
            "/api/series/{}",
            all.trim_start_matches("series=")
        ))
        .await;
    assert!(page.deletable);

    let episode = video(&site, "Media/Dark/Season 1/Dark S01E01.mkv");
    let gone = [
        "Media/Dark/Season 1/Dark S01E01.mkv",
        "Media/Dark/Season 1/Dark S01E01.srt",
    ];
    let question = takes(&shelf, &site, &episode, &gone).await;
    assert_eq!((question.title, question.others_stay), (None, false));

    // The last one of its season.
    let episode = video(&site, "Media/Dark/Season 1/Dark S01E02.mkv");
    let gone = [
        "Media/Dark/Season 1/Dark S01E02.mkv",
        "Media/Dark/Season 1/Dark S01E02-thumb.jpg",
        "Media/Dark/Season 1/",
    ];
    takes(&shelf, &site, &episode, &gone).await;

    let gone = [
        "Media/Dark/Season 2/Dark S02E01.mkv",
        "Media/Dark/Season 2/Dark S02E02.mkv",
        "Media/Dark/Season 2/cover.jpg",
        "Media/Dark/Season 2/",
    ];
    let question = takes(&shelf, &site, &format!("{all}&season=2"), &gone).await;
    assert_eq!(
        (question.title.as_deref(), question.videos),
        (Some("Dark"), 2)
    );
    let missing = asked(&site, &format!("{all}&season=2")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let gone = [
        "Media/Dark/Season 3/Dark S03E01.mkv",
        "Media/Dark/Season 3/",
        "Media/Dark/Extras/Featurette.mkv",
        "Media/Dark/Extras/",
        "Media/Dark/poster.jpg",
        "Media/Dark/",
        "More/Dark S04E01.mkv",
        "More/Dark S04E01.srt",
    ];
    let question = takes(&shelf, &site, &all, &gone).await;
    assert_eq!(question.videos, 2);
    assert!(site.library.series().is_empty());
}

#[tokio::test]
async fn folders_that_become_empty_go_up_to_the_root_and_no_further() {
    let shelf = Shelf::new(&["Media"]);
    let film = "Media/Filme/Neu/1979/Alien.1979.mkv";
    shelf.add(film);
    std::fs::create_dir(shelf.path("Media/Filme/Alt")).unwrap();
    let site = open(&shelf).await;
    let gone = [film, "Media/Filme/Neu/1979/", "Media/Filme/Neu/"];
    // `Alt` was empty before, so it is none of ours, and holds `Filme`.
    takes(&shelf, &site, &video(&site, film), &gone).await;

    std::fs::remove_dir(shelf.path("Media/Filme/Alt")).unwrap();
    shelf.add(film);
    site.library.rescan().await;
    let gone = [&gone[..], &["Media/Filme/"]].concat();
    takes(&shelf, &site, &video(&site, film), &gone).await;
    assert!(shelf.path("Media").is_dir());

    // An emptied root is no failed mount: what comes to it appears.
    let folder: media_browser_api::Folder = site.json("/api/folders?path=Media").await;
    assert!(folder.available);
    shelf.add("Media/Brazil.1985.mkv");
    site.library.rescan().await;
    site.shows("/api/films", &["Brazil"]).await;
}

/// A root may lie in another, also by another path.
#[tokio::test]
async fn no_root_ever_goes() {
    let mut shelf = Shelf::new(&["Media"]);
    add(&shelf, &["Media/Inner/Alien.mkv", "Media/Other/Brazil.mkv"]);
    symlink(shelf.path("Media/Other"), shelf.path("other")).unwrap();
    for (name, path) in [("Inner", "Media/Inner"), ("Other", "other")] {
        let path = shelf.path(path);
        let name = name.to_owned();
        shelf.settings.roots.push(Root { name, path });
    }
    let site = open(&shelf).await;
    let inner = "Media/Inner/Alien.mkv";
    takes(&shelf, &site, &video(&site, inner), &[inner]).await;
    let other = "Media/Other/Brazil.mkv";
    takes(&shelf, &site, &video(&site, other), &[other]).await;
}

#[tokio::test]
async fn what_nobody_knows_stays_and_so_does_its_folder() {
    let shelf = Shelf::new(&["Media"]);
    add(
        &shelf,
        &[
            "Media/Alien/Alien.1979.mkv",
            "Media/Alien/Alien.1979.srt",
            "Media/Alien/cover.jpg",
            "Media/Alien/thesis.docx",
            "Media/Alien/.hidden",
            "Media/Alien/Photos/summer.jpg",
            "Media/Alien/Extras/interview.mka",
            "Media/Alien/Extras/interview.mkv",
        ],
    );
    let large = shelf.path("Media/Alien/large.txt");
    std::fs::File::create(large)
        .unwrap()
        .set_len(64 << 20)
        .unwrap();
    let site = open(&shelf).await;
    let question = takes(
        &shelf,
        &site,
        &video(&site, "Media/Alien/Alien.1979.mkv"),
        &[
            "Media/Alien/Alien.1979.mkv",
            "Media/Alien/Alien.1979.srt",
            "Media/Alien/cover.jpg",
            "Media/Alien/Extras/interview.mkv",
        ],
    )
    .await;
    assert!(question.others_stay);
}

/// Folders of other things with a video among them: pictures are known, but these are nobody's covers.
#[tokio::test]
async fn a_clip_among_photos_or_papers_takes_none_of_them() {
    let shelf = Shelf::new(&["Media"]);
    for number in 0..40 {
        shelf.add(&format!("Media/Holidays/Lisbon/IMG_{number}.jpg"));
    }
    let clip = "Media/Holidays/Lisbon/The tram.mp4";
    let recording = "Media/Papers/Recordings/Lecture.mp4";
    let season = "Media/Mother/Dark S01/Dark S01E01.mkv";
    add(
        &shelf,
        &[
            clip,
            recording,
            season,
            "Media/Papers/letter.txt",
            "Media/Papers/scan.jpg",
            "Media/Mother/portrait.jpg",
        ],
    );
    let site = open(&shelf).await;
    let question = takes(&shelf, &site, &video(&site, clip), &[clip]).await;
    assert!(question.others_stay);
    let gone = [recording, "Media/Papers/Recordings/"];
    takes(&shelf, &site, &video(&site, recording), &gone).await;
    let gone = [season, "Media/Mother/Dark S01/"];
    takes(&shelf, &site, &video(&site, season), &gone).await;
}

/// Folders by year or number are no seasons unless they hold episodes.
#[tokio::test]
async fn a_clip_beside_folders_of_photos_takes_none_of_them() {
    let shelf = Shelf::new(&["Media"]);
    let clips = [
        "Media/Lisbon/2019/The tram.mp4",
        "Media/Kyoto/The garden.mp4",
    ];
    add(&shelf, &clips);
    add(
        &shelf,
        &[
            "Media/Lisbon/cover.jpg",
            "Media/Lisbon/2020/beach.jpg",
            "Media/Kyoto/2/temple.jpg",
        ],
    );
    for number in 100..150 {
        shelf.add(&format!("Media/Kyoto/The garden-{number}.jpg"));
    }
    let site = open(&shelf).await;
    let gone = [clips[0], "Media/Lisbon/2019/"];
    takes(&shelf, &site, &video(&site, clips[0]), &gone).await;
    let question = takes(&shelf, &site, &video(&site, clips[1]), &[clips[1]]).await;
    assert!(question.others_stay);
}

/// Such a folder is nobody's own, as little as the root.
#[tokio::test]
async fn the_last_film_of_a_shelf_takes_only_what_has_its_name() {
    let shelf = Shelf::new(&["Media"]);
    let film = ["Media/Downloads/Alien.mkv", "Media/Downloads/Alien.srt"];
    add(&shelf, &film);
    add(
        &shelf,
        &[
            "Media/Downloads/invoice.jpg",
            "Media/Downloads/Alien 2.nfo",
            "Media/Downloads/Sample/other-sample.mkv",
        ],
    );
    let site = open(&shelf).await;
    let question = takes(&shelf, &site, &video(&site, film[0]), &film).await;
    assert!(question.others_stay);
}

/// A Mac keeps in such a file what the disk has no place for.
#[tokio::test]
async fn what_belongs_to_a_file_that_stays_stays_with_it() {
    let shelf = Shelf::new(&["Media"]);
    let gone = ["Media/Alien/Alien.1979.mkv", "Media/Alien/._Alien.1979.mkv"];
    add(&shelf, &gone);
    add(
        &shelf,
        &["Media/Alien/thesis.docx", "Media/Alien/._thesis.docx"],
    );
    let site = open(&shelf).await;
    takes(&shelf, &site, &video(&site, gone[0]), &gone).await;
}

/// It is asked for by itself, and so nothing else that comes with the film is meant.
#[tokio::test]
async fn a_trailer_takes_no_other_trailer() {
    let shelf = Shelf::new(&["Media"]);
    let first = "Media/Alien (1979)/Trailers/Trailer 1.mkv";
    add(
        &shelf,
        &[
            first,
            "Media/Alien (1979)/Trailers/Trailer 2.mkv",
            "Media/Alien (1979)/Trailers/cover.jpg",
            "Media/Alien (1979)/Alien (1979).mkv",
        ],
    );
    let site = open(&shelf).await;
    takes(&shelf, &site, &video(&site, first), &[first]).await;
}

#[tokio::test]
async fn of_a_link_only_the_link_goes_and_nothing_behind_it() {
    let shelf = Shelf::new(&["Media"]);
    add(
        &shelf,
        &[
            "outside/Alien.1979.mkv",
            "outside/extras/Making of.mkv",
            "outside/covers/cover.jpg",
            "outside/films/Brazil.1985.mkv",
            "Media/Alien/movie.nfo",
        ],
    );
    let link = |to: &str, at: &str| symlink(shelf.path(to), shelf.path(at)).unwrap();
    link("outside/Alien.1979.mkv", "Media/Alien/Alien.1979.mkv");
    link("outside/extras", "Media/Alien/Extras");
    link("outside/covers/cover.jpg", "Media/Alien/cover.jpg");
    link("outside/films", "Media/Linked");
    let site = open(&shelf).await;
    let gone = [
        "Media/Alien/Alien.1979.mkv",
        "Media/Alien/Extras",
        "Media/Alien/cover.jpg",
        "Media/Alien/movie.nfo",
        "Media/Alien/",
    ];
    let query = video(&site, "Media/Alien/Alien.1979.mkv");
    takes(&shelf, &site, &query, &gone).await;

    // A film in a folder that is a link lies outside.
    let before = tree(&shelf, "outside");
    let film = "Media/Linked/Brazil.1985.mkv";
    let Item::Film(page) = site.item(film).await else {
        panic!("a film")
    };
    assert!(page.file.available && !page.file.deletable);
    let refused = asked(&site, &video(&site, film)).await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(tree(&shelf, "outside") == before);
}

/// A folder may become a link while its question is open.
#[tokio::test]
async fn a_link_on_the_way_is_never_followed() {
    let shelf = Shelf::new(&["Media"]);
    add(&shelf, &["Media/Films/Alien/Alien.1979.mkv"]);
    let site = open(&shelf).await;
    let query = video(&site, "Media/Films/Alien/Alien.1979.mkv");
    let asked = question(&site, &query).await;
    shelf.rename("Media/Films", "outside");
    symlink(shelf.path("outside"), shelf.path("Media/Films")).unwrap();
    let before = tree(&shelf, "outside");
    later(Duration::from_secs(1)).await;
    let reply = answer(&site, &query, &asked.token).await;
    assert_ne!(reply.status, StatusCode::OK);
    assert!(tree(&shelf, "outside") == before);
}

#[tokio::test]
async fn names_of_any_kind_go_like_others() {
    let names = [
        "100% #1; what?",
        "It's \"quoted\" & <more>",
        "Кино (1979)",
        "千と千尋の神隠し",
        "Am\u{e9}lie 🎬",
        "-rf *",
        "a\\b\nc",
        "%2e%2e%2f",
    ];
    let shelf = Shelf::new(&["Media"]);
    for name in names {
        shelf.add(&format!("Media/{name}/{name}.mkv"));
        shelf.add(&format!("Media/{name}/{name}.en.srt"));
        shelf.add(&format!("Media/{name}.mkv"));
    }
    let site = open(&shelf).await;
    for name in names {
        let [folder, film, subtitles] = ["", &format!("{name}.mkv"), &format!("{name}.en.srt")]
            .map(|file| format!("Media/{name}/{file}"));
        takes(
            &shelf,
            &site,
            &video(&site, &film),
            &[&film, &subtitles, &folder],
        )
        .await;
        let loose = format!("Media/{name}.mkv");
        takes(&shelf, &site, &video(&site, &loose), &[&loose]).await;
    }
}

#[tokio::test]
async fn what_is_left_out_stays_and_the_question_says_so() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(
        "Media/.mediaignore",
        "*trailer*\nDark S01E02*\nBehind/\nkeep.jpg\n",
    );
    add(
        &shelf,
        &[
            "Media/Alien/Alien.1979.mkv",
            "Media/Alien/Alien.1979-trailer.mkv",
            "Media/Alien/keep.jpg",
            "Media/Alien/cover.jpg",
            "Media/Dark/Season 1/Dark S01E01.mkv",
            "Media/Dark/Season 1/Dark S01E02.mkv",
            "Media/Dark/Season 1/Dark S01E02.srt",
            "Media/Dark/Season 1/cover.jpg",
            "Media/Dark/Behind/Making of.mkv",
        ],
    );
    let site = open(&shelf).await;
    let query = video(&site, "Media/Alien/Alien.1979.mkv");
    let gone = ["Media/Alien/Alien.1979.mkv", "Media/Alien/cover.jpg"];
    assert!(takes(&shelf, &site, &query, &gone).await.others_stay);
    // One that is left out is an episode all the same, so the pictures there may be its own.
    let query = series(&site, "Dark");
    let gone = ["Media/Dark/Season 1/Dark S01E01.mkv"];
    assert!(takes(&shelf, &site, &query, &gone).await.others_stay);
}

/// Unfinished downloads and videos nobody has seen yet.
#[tokio::test]
async fn what_can_not_be_read_or_is_new_stays() {
    let shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Dark/Dark S01E01.mkv", 50);
    shelf.video("Media/Dark/Dark S01E02.mkv", 50);
    shelf.write("Media/Dark/Dark S01E03.mkv", "half of it");
    let site = Site::plain(&shelf).await;
    let has_both = |series: &Vec<media_browser_api::Tile>| !series.is_empty();
    site.until("/api/series", has_both).await;
    let query = series(&site, "Dark");
    let page = format!("/api/series/{}", query.trim_start_matches("series="));
    site.until(&page, |series: &Series| {
        series.seasons[0].episodes.len() == 2
    })
    .await;
    let gone = ["Media/Dark/Dark S01E01.mkv", "Media/Dark/Dark S01E02.mkv"];
    // What else lies there may be of the one that stays.
    let others = ["Media/Dark/English.srt", "Media/Dark/poster.jpg"];
    add(&shelf, &others);
    assert!(takes(&shelf, &site, &query, &gone).await.others_stay);
    // By itself it can be deleted.
    let unread = "Media/Dark/Dark S01E03.mkv";
    let query = video(&site, unread);
    let gone = [unread, others[0], others[1], "Media/Dark/"];
    takes(&shelf, &site, &query, &gone).await;
    assert!(Path::new(&shelf.path("Media")).is_dir());
}
