//! Links that outlive what happens to the files. Players remember where a film stopped by its whole link, so every test
//! here compares whole links.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use axum::http::StatusCode;
use media_browser_server::library::{Library, Options};

use crate::shelf::{Shelf, at, quick, until};
use crate::support::{pattern, serve_library};

const OLD: &str = "Media/Alien.1979.2160p.mkv";
const NEW: &str = "Media/Alien - Director's Cut (1979).mkv";
/// The link of `OLD`. Its id was computed apart from this program, with a separate BLAKE3 implementation.
const LINK: &str = "https://media.example/media/d3dc6dfe6bca2665/Alien.1979.2160p.mkv";

/// Loose films beside a series, and a second root, neither ever empty.
fn shelf() -> Shelf {
    let shelf = Shelf::new(&["Media", "More"]);
    for path in [OLD, "Media/Brazil.1985.mkv", "More/Contact.1997.mkv"] {
        shelf.add(path);
    }
    for n in 1..=5 {
        shelf.add(&episode("Severance", n));
    }
    shelf
}

fn episode(folder: &str, n: u32) -> String {
    format!("Media/{folder}/Season 1/0{n}.mkv")
}

async fn reopen(shelf: &Shelf, library: Library) -> Library {
    library.close().await;
    shelf.open().await
}

#[tokio::test]
async fn restarts_scans_and_a_lost_database_change_no_link() {
    let shelf = shelf();
    let library = shelf.open().await;
    assert_eq!(shelf.link(&library, OLD), LINK);
    library.rescan().await;
    assert_eq!(shelf.link(&library, OLD), LINK);
    let library = reopen(&shelf, library).await;
    assert_eq!(shelf.link(&library, OLD), LINK);
    library.close().await;
    shelf.forget_database();
    assert_eq!(shelf.link(&shelf.open().await, OLD), LINK);
}

#[tokio::test]
async fn a_renamed_or_moved_film_keeps_its_link() {
    let shelf = shelf();
    let mut library = shelf.open().await;
    let added = at(&library, OLD).unwrap().added;
    let mut path = OLD;
    for next in [NEW, "Media/Best/of all/Alien.mkv", "More/A.mkv", OLD, NEW] {
        shelf.rename(path, next);
        path = next;
        library.rescan().await;
        // Between roots it takes a second scan, which the library asks for by itself.
        until(&library, |library| at(library, path).is_some()).await;
        assert_eq!(shelf.link(&library, path), LINK, "{path}");
        let film = at(&library, path).unwrap();
        assert_eq!((film.added, &film.path), (added, &shelf.path(path)));
        assert_eq!(library.films().len(), 3, "{path}");
        library = reopen(&shelf, library).await;
        assert_eq!(shelf.link(&library, path), LINK, "{path} after a restart");
    }
    assert_eq!(library.search("director's cut").films.len(), 1);
}

#[tokio::test]
async fn a_film_moved_while_the_server_is_off_keeps_its_link() {
    let shelf = shelf();
    shelf.open().await.close().await;
    shelf.rename(OLD, "More/Alien.mkv");
    let library = shelf.open().await;
    until(&library, |library| at(library, "More/Alien.mkv").is_some()).await;
    assert_eq!(shelf.link(&library, "More/Alien.mkv"), LINK);
}

#[tokio::test]
async fn a_whole_series_moves_with_its_links() {
    let shelf = shelf();
    let library = shelf.open().await;
    let links = |folder: &str| {
        let link = |n| shelf.link(&library, &episode(folder, n));
        (1..=5).map(link).collect::<Vec<_>>()
    };
    let before = links("Severance");
    shelf.rename("Media/Severance", "Media/Severance (2022)");
    library.rescan().await;
    assert_eq!(links("Severance (2022)"), before);
}

#[tokio::test]
async fn a_root_renamed_in_the_settings_keeps_its_links() {
    let mut shelf = shelf();
    shelf.open().await.close().await;
    shelf.settings.roots[0].name = "Cinema".to_owned();
    let mut library = shelf.open().await;
    for _ in 0..2 {
        assert_eq!(library.films().len(), 3);
        assert_eq!(shelf.link(&library, "Cinema/Alien.1979.2160p.mkv"), LINK);
        library = reopen(&shelf, library).await;
    }
}

#[tokio::test]
async fn a_root_left_out_of_the_settings_for_a_while_keeps_its_links() {
    let mut shelf = shelf();
    let library = shelf.open().await;
    shelf.rename(OLD, NEW);
    library.rescan().await;
    library.close().await;
    let media = shelf.settings.roots.remove(0);
    let library = shelf.open().await;
    assert_eq!(library.films().len(), 1);
    library.close().await;
    shelf.settings.roots.push(media);
    assert_eq!(shelf.link(&shelf.open().await, NEW), LINK);
}

#[tokio::test]
async fn a_film_that_is_away_during_a_scan_keeps_its_link() {
    let shelf = shelf();
    let library = shelf.open().await;
    shelf.rename(OLD, "outside.mkv");
    library.rescan().await;
    assert_eq!(library.films().len(), 2);
    let library = reopen(&shelf, library).await;
    shelf.rename("outside.mkv", NEW);
    library.rescan().await;
    assert_eq!(shelf.link(&library, NEW), LINK);
}

#[tokio::test]
async fn a_film_that_was_away_for_too_long_is_a_new_one() {
    let shelf = shelf();
    let options = Options {
        remember: Duration::ZERO,
        ..quick()
    };
    let library = shelf.open_with(options).await;
    shelf.rename(OLD, "outside.mkv");
    library.rescan().await;
    library.rescan().await;
    shelf.rename("outside.mkv", NEW);
    library.rescan().await;
    assert_ne!(shelf.link(&library, NEW), LINK);
}

/// The scan meets it at both places, in one of the two rounds: which folder comes first is up to the disk.
#[tokio::test]
async fn a_film_moved_during_a_scan_keeps_its_link() {
    for (from, to) in [("a", "b"), ("b", "a")] {
        let shelf = shelf();
        let [old, new] = [from, to].map(|folder| format!("Media/{folder}/Film.mkv"));
        shelf.add(&old);
        shelf.add(&format!("Media/{to}/Other.mkv"));
        let library = shelf.open().await;
        let link = shelf.link(&library, &old);
        library.close().await;

        let [old_path, new_path] = [&old, &new].map(|path| shelf.path(path));
        let was_there = AtomicBool::new(false);
        let on_disk = move |folder: &Path| {
            if old_path.parent() == Some(folder) {
                was_there.store(true, Ordering::Relaxed);
            } else if new_path.parent() == Some(folder)
                && was_there.load(Ordering::Relaxed)
                && old_path.exists()
            {
                std::fs::rename(&old_path, &new_path).unwrap();
            }
            Ok(())
        };
        let options = Options {
            on_disk: Box::new(on_disk),
            ..quick()
        };
        let library = shelf.open_with(options).await;
        let now = if shelf.path(&new).exists() { new } else { old };
        // A scan that met it twice takes one of the two for a copy, until the next scan.
        until(&library, |library| {
            library.films().len() == 5 && shelf.link(library, &now) == link
        })
        .await;
    }
}

#[tokio::test]
async fn a_replaced_or_edited_film_keeps_its_link() {
    let shelf = shelf();
    let library = shelf.open().await;
    shelf.write(OLD, "a better copy");
    library.rescan().await;
    assert_eq!(shelf.link(&library, OLD), LINK);
    assert_eq!(at(&library, OLD).unwrap().version.size, 13);

    // Also when a scan comes between the removal and the new file.
    shelf.remove(OLD);
    library.rescan().await;
    assert!(at(&library, OLD).is_none());
    shelf.write(OLD, "the best copy so far");
    library.rescan().await;
    assert_eq!(shelf.link(&library, OLD), LINK);
}

/// Whether both changes meet one scan or two.
#[tokio::test]
async fn a_new_file_at_the_old_place_gets_a_link_of_its_own() {
    for scan_between in [false, true] {
        let shelf = shelf();
        let library = shelf.open().await;
        shelf.rename(OLD, NEW);
        if scan_between {
            library.rescan().await;
        }
        shelf.write(OLD, "another film");
        library.rescan().await;
        assert_eq!(shelf.link(&library, NEW), LINK);
        let other = shelf.link(&library, OLD);
        assert_ne!(other, LINK);
        assert!(other.ends_with("/Alien.1979.2160p.mkv"), "{other}");
        assert_eq!(library.films().len(), 4);

        let library = reopen(&shelf, library).await;
        assert_eq!(shelf.link(&library, NEW), LINK);
        assert_eq!(shelf.link(&library, OLD), other);
    }
}

#[tokio::test]
async fn films_that_move_up_in_a_row_keep_their_links() {
    let shelf = shelf();
    let library = shelf.open().await;
    let brazil = "Media/Brazil.1985.mkv";
    let second = shelf.link(&library, brazil);
    shelf.rename(OLD, NEW);
    shelf.rename(brazil, OLD);
    library.rescan().await;
    assert_eq!(shelf.link(&library, NEW), LINK);
    assert_eq!(shelf.link(&library, OLD), second);
}

/// Where nothing but size and time tells files apart.
#[tokio::test]
async fn films_that_cannot_be_told_apart_get_new_links() {
    let shelf = shelf();
    let time = SystemTime::now() - Duration::from_secs(1000);
    let twins = ["Media/one.mkv", "Media/two.mkv"];
    for path in twins {
        shelf.write(path, "alike");
        shelf.set_modified(path, time);
    }
    let library = shelf
        .open_with(Options {
            node: Box::new(|_| None),
            ..quick()
        })
        .await;
    let links = |paths: [&str; 2]| paths.map(|path| shelf.link(&library, path));
    let before = links(twins);
    let moved = ["Media/three.mkv", "Media/four.mkv"];
    shelf.rename(twins[0], moved[0]);
    shelf.rename(twins[1], moved[1]);
    library.rescan().await;
    let after = links(moved);
    assert!(after.iter().all(|link| !before.contains(link)), "{after:?}");
    assert_ne!(after[0], after[1]);

    // Each is certain again once it is back.
    shelf.rename(moved[0], twins[0]);
    shelf.rename(moved[1], twins[1]);
    library.rescan().await;
    assert_eq!(links(twins), before);
}

#[tokio::test]
async fn a_copy_gets_a_link_of_its_own() {
    let shelf = shelf();
    let library = shelf.open().await;
    let time = shelf.path(OLD).metadata().unwrap().modified().unwrap();
    for copy in ["Media/Copy.mkv", "More/Copy.mkv"] {
        shelf.write(copy, OLD);
        shelf.set_modified(copy, time);
        library.rescan().await;
        until(&library, |library| at(library, copy).is_some()).await;
        assert_ne!(shelf.link(&library, copy), LINK);
        assert_eq!(shelf.link(&library, OLD), LINK);
    }
}

#[tokio::test]
async fn a_root_that_was_offline_comes_back_with_its_links() {
    let shelf = shelf();
    let library = shelf.open().await;
    shelf.rename(OLD, NEW);
    library.rescan().await;
    shelf.rename("Media", "away");
    library.rescan().await;
    let library = reopen(&shelf, library).await;
    assert_eq!(shelf.link(&library, NEW), LINK);
    shelf.rename("away", "Media");
    library.rescan().await;
    assert_eq!(shelf.link(&library, NEW), LINK);
}

#[tokio::test]
async fn a_renamed_film_does_not_wait_to_settle() {
    let shelf = shelf();
    shelf.open().await.close().await;
    let options = Options {
        settle: Duration::from_secs(3600),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    shelf.rename(OLD, NEW);
    library.rescan().await;
    assert_eq!(shelf.link(&library, NEW), LINK);
}

#[tokio::test]
async fn the_old_link_plays_the_renamed_film_with_its_subtitles() {
    let shelf = shelf();
    let content = pattern(100_000);
    shelf.write(OLD, &content);
    let library = shelf.open().await;
    let server = serve_library(library.clone(), None).await;
    assert_eq!(shelf.link(&library, OLD), LINK);

    shelf.rename(OLD, NEW);
    shelf.write("Media/Alien - Director's Cut (1979).en.srt", "of this film");
    // Belongs to whatever is called so now.
    shelf.write("Media/Alien.1979.2160p.de.srt", "of another film");
    library.rescan().await;

    let path = LINK.strip_prefix("https://media.example").unwrap();
    let reply = server.get(path, &[("range", "bytes=50000-")]).await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    assert!(reply.body == content[50_000..]);

    let folder = path.rsplit_once('/').unwrap().0;
    let present = "Alien%20-%20Director%27s%20Cut%20%281979%29";
    let get = async |name: String| server.get(&format!("{folder}/{name}"), &[]).await;
    assert!(get(format!("{present}.mkv")).await.body == content);
    for stem in ["Alien.1979.2160p", present] {
        let reply = get(format!("{stem}.en.srt")).await;
        assert_eq!(reply.body, b"of this film", "{stem}");
    }
    let reply = get("Alien.1979.2160p.de.srt".to_owned()).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}
