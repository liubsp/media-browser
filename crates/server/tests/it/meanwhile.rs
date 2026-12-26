//! What other programs do between a question and the end of its deletion: take, move, change and leave out files.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_api::Removed;
use media_browser_server::library::Options;

use crate::remove::{agree, answer, later, open, question, series, tree, video};
use crate::removing::{FILM, FIRST, SECOND, THIRD, shelf, status_of};
use crate::shelf::{Shelf, at, quick};
use crate::site::{Site, no_pictures};
use crate::waiting::{Freed, Silence, soon};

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

/// Holds up a deletion before its first file. The question looks at the disk, the answer does so again, and then come
/// the files.
pub fn held(shelf: &Shelf, silence: &Silence) -> Options {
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
