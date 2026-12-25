//! Where nothing proves what became of a video, its link says so instead of playing another; and a root that is another
//! folder than before.

use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_server::library::{Library, Options};

use crate::shelf::{Shelf, at, quick};
use crate::support::{Server, serve_library};

const FIRST: &str = "Media/01.mkv";
const SECOND: &str = "Media/02.mkv";
const ANOTHER: &str = "another video";

fn shelf() -> Shelf {
    let shelf = Shelf::new(&["Media", "More"]);
    for path in [FIRST, SECOND, "Media/Dune.2021.mkv", "More/sub/x.mkv"] {
        shelf.add(path);
    }
    // Of another size than the first.
    shelf.write(SECOND, "the second video");
    shelf
}

fn listing(library: &Library) -> Vec<(String, bool)> {
    let films = library.films();
    let name = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    films
        .iter()
        .map(|film| (name(&film.inside), film.available))
        .collect()
}

fn copy(shelf: &Shelf, from: &str, to: &str) {
    let time = shelf.path(from).metadata().unwrap().modified().unwrap();
    shelf.write(to, std::fs::read(shelf.path(from)).unwrap());
    shelf.set_modified(to, time);
}

/// Into the file itself, as programs do that change its tags.
fn edit(shelf: &Shelf, path: &str) {
    let file = std::fs::File::options().append(true).open(shelf.path(path));
    file.unwrap().write_all(b", edited").unwrap();
}

/// What the link gives: a status and the content.
async fn get(server: &Server, link: &str) -> (StatusCode, String) {
    let path = link.strip_prefix("https://media.example").unwrap();
    let reply = server.get(path, &[]).await;
    (reply.status, String::from_utf8(reply.body.clone()).unwrap())
}

#[tokio::test]
async fn a_video_in_a_folder_that_cannot_be_read_gives_its_link_to_no_other() {
    for folder in ["Media/sub", "More/sub"] {
        let shelf = shelf();
        let library = shelf.open().await;
        let first = shelf.link(&library, FIRST);
        let server = serve_library(library.clone(), None).await;
        let moved = format!("{folder}/first.mkv");
        shelf.rename(FIRST, &moved);
        shelf.write(FIRST, ANOTHER);
        let allow = |mode| {
            std::fs::set_permissions(shelf.path(folder), PermissionsExt::from_mode(mode)).unwrap();
        };
        allow(0o000);
        if shelf.path(folder).read_dir().is_ok() {
            return; // Root may read anything.
        }
        library.rescan().await;
        let given = get(&server, &first).await;
        allow(0o755);
        assert_eq!(given.0, StatusCode::NOT_FOUND, "{folder}: {given:?}");
        assert_ne!(shelf.link(&library, FIRST), first);

        library.rescan().await;
        assert_eq!(shelf.link(&library, &moved), first);
        assert_eq!(get(&server, &first).await.1, FIRST);
    }
}

/// All between two looks.
#[tokio::test]
async fn an_edited_or_copied_video_gives_its_link_to_no_other() {
    for (what, moved) in [
        ("edited", "Media/old 01.mkv"),
        ("edited", "More/old 01.mkv"),
        ("copied", "Media/old 01.mkv"),
        ("copied", "More/old 01.mkv"),
    ] {
        let shelf = shelf();
        let library = shelf.open().await;
        let first = shelf.link(&library, FIRST);
        let server = serve_library(library.clone(), None).await;
        if what == "edited" {
            shelf.rename(FIRST, moved);
            edit(&shelf, moved);
        } else {
            // With a time of its own.
            shelf.write(moved, FIRST);
        }
        shelf.write(FIRST, ANOTHER);
        library.rescan().await;
        library.rescan().await;
        let given = get(&server, &first).await;
        assert_eq!(given.0, StatusCode::NOT_FOUND, "{what} {moved}: {given:?}");
        assert!(at(&library, FIRST).is_some() && at(&library, moved).is_some());
    }
}

/// The last look sees nothing of the old video, but the one before did, while the new file was still being written.
#[tokio::test]
async fn a_doubt_lasts_until_the_new_file_has_settled() {
    let shelf = shelf();
    let settle = Duration::from_millis(400);
    let library = shelf.open_with(Options { settle, ..quick() }).await;
    library.look_now().await;
    let first = shelf.link(&library, FIRST);
    let server = serve_library(library.clone(), None).await;
    shelf.rename(FIRST, "Media/old 01.mkv");
    edit(&shelf, "Media/old 01.mkv");
    shelf.write(FIRST, ANOTHER);
    library.rescan().await;
    shelf.rename("Media/old 01.mkv", "on its way.mkv");
    library.look_now().await;
    assert_ne!(shelf.link(&library, FIRST), first);
    assert_eq!(get(&server, &first).await.0, StatusCode::NOT_FOUND);
}

/// It arrives there while the new file settles, and hasn't settled itself when that is decided.
#[tokio::test]
async fn an_edited_video_that_just_came_to_another_root_is_a_doubt_too() {
    let shelf = shelf();
    let settle = Duration::from_millis(600);
    let library = shelf.open_with(Options { settle, ..quick() }).await;
    library.look_now().await;
    let first = shelf.link(&library, FIRST);
    let server = serve_library(library.clone(), None).await;
    shelf.rename(FIRST, "on its way.mkv");
    edit(&shelf, "on its way.mkv");
    shelf.write(FIRST, ANOTHER);
    library.rescan().await;
    tokio::time::sleep(settle / 2).await;
    shelf.rename("on its way.mkv", "More/old 01.mkv");
    library.look_now().await;
    assert_ne!(shelf.link(&library, FIRST), first);
    assert_eq!(get(&server, &first).await.0, StatusCode::NOT_FOUND);
}

/// The scan of the other root is slower, so what it holds shows only after the new file was seen.
#[tokio::test]
async fn an_edited_video_on_a_disk_that_is_just_back_is_a_doubt_too() {
    let shelf = shelf();
    let slow = shelf.path("More");
    let options = Options {
        on_disk: Box::new(move |path: &std::path::Path| {
            if path.starts_with(&slow) {
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        }),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let first = shelf.link(&library, FIRST);
    let server = serve_library(library.clone(), None).await;
    shelf.rename("More", "away");
    library.rescan().await;
    library.rescan().await;
    edit(&shelf, FIRST);
    shelf.rename(FIRST, "away/old 01.mkv");
    shelf.rename("away", "More");
    shelf.write(FIRST, ANOTHER);
    library.look_now().await;
    assert_ne!(shelf.link(&library, FIRST), first);
    assert_eq!(get(&server, &first).await.0, StatusCode::NOT_FOUND);
}

/// Whether the link's own video is still there or not.
#[tokio::test]
async fn a_video_put_over_another_does_not_take_its_link() {
    for is_copied in [false, true] {
        let shelf = shelf();
        let library = shelf.open().await;
        let links = [FIRST, SECOND].map(|path| shelf.link(&library, path));
        let server = serve_library(library.clone(), None).await;
        if is_copied {
            shelf.write(SECOND, FIRST);
        } else {
            shelf.rename(FIRST, SECOND);
            edit(&shelf, SECOND);
        }
        library.rescan().await;
        let given = get(&server, &links[1]).await;
        assert_eq!(given.0, StatusCode::NOT_FOUND, "{given:?}");
        if is_copied {
            assert_eq!(get(&server, &links[0]).await.1, FIRST);
        }
    }
}

/// However long both were there, and also after the time for which gone videos are remembered.
#[tokio::test]
async fn the_copy_that_stays_answers_for_the_one_that_is_deleted() {
    for remember in [Duration::from_secs(3600), Duration::ZERO] {
        let shelf = shelf();
        copy(&shelf, FIRST, "More/copy.mkv");
        let options = || Options {
            remember,
            ..quick()
        };
        let library = shelf.open_with(options()).await;
        let first = shelf.link(&library, FIRST);
        let own = shelf.link(&library, "More/copy.mkv");
        shelf.remove(FIRST);
        library.rescan().await;
        library.rescan().await;
        library.close().await;
        let library = shelf.open_with(options()).await;
        let server = serve_library(library.clone(), None).await;
        for link in [&first, &own] {
            let given = get(&server, link).await;
            assert_eq!(given, (StatusCode::OK, FIRST.to_owned()), "{remember:?}");
        }
        assert_eq!(shelf.link(&library, "More/copy.mkv"), own);
    }
}

#[tokio::test]
async fn an_edited_video_says_that_it_will_be_back_until_it_has_settled() {
    let shelf = shelf();
    let settle = Duration::from_millis(1000);
    let library = Library::open(&shelf.settings, Options { settle, ..quick() });
    let library = library.await.unwrap();
    crate::shelf::until(&library, |library| at(library, FIRST).is_some()).await;
    let first = shelf.link(&library, FIRST);
    let server = serve_library(library.clone(), None).await;
    edit(&shelf, FIRST);
    let edited = format!("{FIRST}, edited");
    let mut statuses = vec![get(&server, &first).await.0];
    while statuses.last() != Some(&StatusCode::OK) {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (status, body) = get(&server, &first).await;
        assert!(status != StatusCode::OK || body == edited);
        statuses.push(status);
        assert!(statuses.len() < 200, "it never came back");
    }
    statuses.dedup();
    let expected = [StatusCode::SERVICE_UNAVAILABLE, StatusCode::OK];
    assert_eq!(statuses, expected);
}

/// First tried with a sample, then pointed at the real folder.
#[tokio::test]
async fn another_path_in_the_settings_is_taken_at_once() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Sample.2000.mkv");
    shelf.add("Media/Both.2001.mkv");
    shelf.add(FIRST);
    let library = shelf.open().await;
    let [both, first] = ["Media/Both.2001.mkv", FIRST].map(|path| shelf.link(&library, path));
    library.close().await;

    copy(&shelf, "Media/Both.2001.mkv", "real/Both.2001.mkv");
    shelf.write("real/01.mkv", ANOTHER);
    shelf.add("real/Dune.2021.mkv");
    shelf.settings.roots[0].path = shelf.path("real");
    // Also while new files wait to settle.
    let settle = Duration::from_millis(300);
    let library = Library::open(&shelf.settings, Options { settle, ..quick() });
    let library = library.await.unwrap();
    let there = ["01.mkv", "Both.2001.mkv", "Dune.2021.mkv"];
    let expected = there.map(|name| (name.to_owned(), true));
    crate::shelf::until(&library, |library| listing(library) == expected).await;
    assert_eq!(library.look_now().await.silent, Vec::<String>::new());
    assert!(library.folder("").unwrap().folders[0].available);
    assert_eq!(shelf.link(&library, "Media/Both.2001.mkv"), both);
    assert_ne!(shelf.link(&library, FIRST), first);

    // From now on it is the root like any other.
    shelf.rename("real", "away");
    std::fs::create_dir(shelf.path("real")).unwrap();
    library.rescan().await;
    let expected = expected.map(|(name, _)| (name, false));
    assert_eq!(listing(&library), expected);
}

/// While everything that was known in it was exchanged.
#[tokio::test]
async fn another_number_for_the_disk_makes_no_other_folder() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(FIRST);
    shelf.open().await.close().await;
    shelf.remove(FIRST);
    shelf.add(SECOND);
    let options = Options {
        node: Box::new(|file| Some((file.dev() + 1000, file.ino()))),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    assert_eq!(listing(&library), [("02.mkv".to_owned(), true)]);
    assert!(library.folder("").unwrap().folders[0].available);
}

/// A job that mirrors a library runs into the bare folder of a share that is missing.
#[tokio::test]
async fn a_few_copies_in_the_bare_folder_do_not_hide_the_rest() {
    let shelf = shelf();
    let library = shelf.open().await;
    let links = [FIRST, SECOND].map(|path| shelf.link(&library, path));
    shelf.rename("Media", "away");
    copy(&shelf, "away/01.mkv", FIRST);
    library.rescan().await;
    let names: Vec<_> = listing(&library)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["01.mkv", "02.mkv", "Dune.2021.mkv", "sub/x.mkv"]);

    std::fs::remove_dir_all(shelf.path("Media")).unwrap();
    shelf.rename("away", "Media");
    library.rescan().await;
    assert_eq!(
        [FIRST, SECOND].map(|path| shelf.link(&library, path)),
        links
    );
    assert!(listing(&library).iter().all(|(_, there)| *there));
}

/// Files that were seen in another folder than the disk's say nothing about a third one.
#[tokio::test]
async fn strays_go_only_with_the_folder_they_were_seen_in() {
    let shelf = shelf();
    let library = shelf.open().await;
    shelf.rename("Media", "away");
    shelf.add("Media/Stray.2024.mkv");
    library.rescan().await;
    let stray = || at(&library, "Media/Stray.2024.mkv").map(|stray| stray.available);
    assert_eq!(stray(), Some(true));
    shelf.rename("Media", "other");
    std::fs::create_dir(shelf.path("Media")).unwrap();
    library.rescan().await;
    assert_eq!(stray(), Some(false));

    std::fs::remove_dir(shelf.path("Media")).unwrap();
    shelf.rename("other", "Media");
    shelf.remove("Media/Stray.2024.mkv");
    library.rescan().await;
    assert_eq!(stray(), None);
    assert_eq!(library.films().len(), 4);
}

/// Whether the one below the disk is still there or not when the disk is back.
#[tokio::test]
async fn a_file_on_the_disk_is_no_new_version_of_one_in_the_folder_below_it() {
    for is_there in [true, false] {
        let shelf = shelf();
        let library = shelf.open().await;
        shelf.rename("Media", "away");
        shelf.add("Media/new.mkv");
        library.rescan().await;
        let below = shelf.link(&library, "Media/new.mkv");
        shelf.write("away/new.mkv", ANOTHER);
        if !is_there {
            shelf.remove("Media/new.mkv");
            library.rescan().await;
        }
        shelf.remove_folder("Media");
        shelf.rename("away", "Media");
        library.rescan().await;
        assert_ne!(shelf.link(&library, "Media/new.mkv"), below, "{is_there}");
        let server = serve_library(library.clone(), None).await;
        assert_eq!(get(&server, &below).await.0, StatusCode::NOT_FOUND);
    }
}
