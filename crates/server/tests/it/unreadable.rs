//! Files that can't be read yet: they are tried until they can, and show from then on.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use media_browser_server::library::{Item, Library, Options};

use crate::ignored::log;
use crate::probing::{count, counted, samples, stand_in};
use crate::shelf::{Shelf, at, quick, until};
use crate::support::serve_library;

const FILM: &str = "Media/Alien.1979.mkv";
const EPISODE: &str = "Media/Dark/Dark S01E01.mkv";

/// Longer than any test takes: whatever happens doesn't happen by the schedule.
const NEVER: Duration = Duration::from_secs(3600);

/// In place of ffprobe, by the file's first word and without another program. Every start adds the file's name to
/// `count`.
const SCRIPT: &str = r#"for file; do :; done
file=${file#file:}
echo "${file##*/}" >> "$here/count"
read -r word rest < "$file"
video='"codec_type": "video", "codec_name": "hevc", "width": 64, "height": 36'
case $word in
good) echo "{\"streams\": [{$video}], \"format\": {\"duration\": \"7.0\"}}" ;;
short) echo "{\"streams\": [{$video}], \"format\": {}}" ;;
sound) echo '{"streams": [{"codec_type": "audio"}], "format": {"duration": "7.0"}}' ;;
slow) sleep 1; echo "{\"streams\": [{$video}], \"format\": {\"duration\": \"7.0\"}}" ;;
hangs) exec sleep 600 ;;
*) echo "Invalid data found" >&2; exit 1 ;;
esac"#;

/// `minute` is how long a minute of the schedule takes.
fn reading(shelf: &Shelf, minute: Duration) -> Options {
    Options {
        ffprobe: stand_in(shelf, SCRIPT),
        minute,
        ..quick()
    }
}

fn item(library: &Library, path: &str) -> Arc<Item> {
    at(library, path).unwrap_or_else(|| panic!("{path} isn't in its folder"))
}

async fn failed(library: &Library, path: &str) {
    until(library, |library| item(library, path).failing.is_some()).await;
}

/// Another content, while neither size nor date tell.
fn change_unseen(shelf: &Shelf, path: &str, content: &[u8]) {
    let before = shelf.path(path).metadata().unwrap();
    assert_eq!(before.len(), content.len() as u64);
    std::fs::write(shelf.path(path), content).unwrap();
    shelf.set_modified(path, before.modified().unwrap());
}

/// As a download that takes its whole room first. With the real ffprobe.
#[tokio::test]
async fn zeros_that_become_a_video_show_everywhere_as_newly_added() {
    let shelf = Shelf::new(&["Media"]);
    let video = &samples().full;
    shelf.write("Media/Brazil.1985.mkv", video);
    let options = Options {
        minute: Duration::from_millis(100),
        ..counted(&shelf)
    };
    let library = shelf.open_with(options).await;
    until(&library, |library| library.films().len() == 1).await;
    for path in [FILM, EPISODE] {
        shelf.write(path, vec![0; video.len()]);
    }
    library.rescan().await;
    failed(&library, FILM).await;
    failed(&library, EPISODE).await;

    // Until then it is in its folder alone, and its link gives what there is.
    let new = item(&library, FILM);
    assert!(!new.was_readable() && new.available);
    assert!(library.item(&new.id).is_some());
    let films: Vec<String> = library.films().iter().map(|f| f.title().into()).collect();
    assert_eq!(films, ["Brazil"]);
    assert!(library.series().is_empty());
    assert!(library.search("alien").films.is_empty() && library.search("dark").series.is_empty());
    assert_eq!(library.recently_added(10).len(), 1);
    let link = shelf.link(&library, FILM);
    let server = serve_library(library.clone(), None).await;
    let path = link.strip_prefix("https://media.example").unwrap();
    assert_eq!(server.get(path, &[]).await.body.len(), video.len());

    let before = SystemTime::now();
    change_unseen(&shelf, FILM, video);
    until(&library, |library| library.films().len() == 2).await;
    change_unseen(&shelf, EPISODE, video);
    until(&library, |library| library.series().len() == 1).await;
    let new = item(&library, FILM);
    assert!(new.was_readable() && new.failing.is_none());
    assert!(new.added >= before);
    assert_eq!(library.recently_added(1)[0].id, item(&library, EPISODE).id);
    assert_eq!(shelf.link(&library, FILM), link);
    assert_eq!(&server.get(path, &[]).await.body[..], &video[..]);

    // The time it is new from lasts.
    library.close().await;
    let library = shelf.open().await;
    assert_eq!(item(&library, FILM).added, new.added);
    assert_eq!(library.films().len(), 2);
}

#[tokio::test]
async fn a_change_a_wish_or_a_restart_needs_no_waiting() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, "bad file");
    let library = shelf.open_with(reading(&shelf, NEVER)).await;
    failed(&library, FILM).await;
    // It grows, twice.
    shelf.write(FILM, "bad file, more of it");
    library.rescan().await;
    failed(&library, FILM).await;
    shelf.write(FILM, "good file, and all of it");
    library.rescan().await;
    until(&library, |library| library.films().len() == 1).await;

    let [wish, restart] = ["Media/Brazil.mkv", "Media/Contact.mkv"];
    shelf.write(wish, "bad file");
    shelf.write(restart, "bad file");
    library.rescan().await;
    failed(&library, wish).await;
    failed(&library, restart).await;
    // An ordinary look is no reason.
    let before = count(&shelf);
    library.rescan().await;
    change_unseen(&shelf, wish, b"good one");
    drop(library.look_now());
    until(&library, |library| library.films().len() == 2).await;
    until(&library, |_| count(&shelf) == before + 2).await;
    failed(&library, restart).await;

    library.close().await;
    change_unseen(&shelf, restart, b"good one");
    let library = shelf.open_with(reading(&shelf, NEVER)).await;
    until(&library, |library| library.films().len() == 3).await;
}

#[tokio::test]
async fn a_video_without_a_duration_shows_and_gets_it_later() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, "short");
    shelf.write("Media/Song.mkv", "sound");
    let library = shelf
        .open_with(reading(&shelf, Duration::from_millis(20)))
        .await;
    until(&library, |library| library.films().len() == 1).await;
    // Sound alone is no video.
    failed(&library, "Media/Song.mkv").await;
    let added = item(&library, FILM).added;
    let duration = |library: &Library| {
        let technical = item(library, FILM).technical.clone();
        technical.unwrap().duration
    };
    assert_eq!(duration(&library), None);
    change_unseen(&shelf, FILM, b"good ");
    until(&library, |library| duration(library).is_some()).await;
    assert_eq!(item(&library, FILM).added, added);
    assert_eq!(library.films().len(), 1);
}

/// The schedule goes on over a restart, and the log says twice what there is to say.
#[tokio::test]
async fn a_file_that_is_unreadable_for_hours_is_tried_now_and_then() {
    let log = log();
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, "bad file");
    let minute = Duration::from_millis(5);
    let library = shelf.open_with(reading(&shelf, minute)).await;
    failed(&library, FILM).await;
    let since = item(&library, FILM).failing.unwrap();
    let hours = async |hours: u32| {
        while since.elapsed().unwrap() < hours * 60 * minute {
            tokio::time::sleep(minute).await;
        }
    };
    hours(2).await;
    library.close().await;
    let library = shelf.open_with(reading(&shelf, minute)).await;
    hours(3).await;
    assert_eq!(item(&library, FILM).failing, Some(since));
    // At once and after 1, 3, 8, 18, 48, 108 and 168 minutes; and at the restart.
    let tries = count(&shelf);
    assert!((5..=9).contains(&tries), "{tries} tries");

    change_unseen(&shelf, FILM, b"good one");
    until(&library, |library| library.films().len() == 1).await;
    let path = shelf.path(FILM);
    let said = log.lines(path.to_str().unwrap());
    // Every start says once more what is wrong.
    assert_eq!(said.len(), 3, "{said:?}");
    assert!(said[0].contains("can't") && said[1].contains("can't"));
    assert!(said[2].contains("INFO"));
}

/// Neither many broken ones, which are due all the time, nor some that hang.
#[tokio::test]
async fn broken_files_hold_up_no_good_one() {
    let shelf = Shelf::new(&["Media"]);
    for n in 0..50 {
        shelf.write(&format!("Media/broken {n}.mkv"), "bad file");
    }
    let hanging = ["Media/hangs 1.mkv", "Media/hangs 2.mkv"];
    for path in hanging {
        shelf.write(path, "bad file");
    }
    let library = shelf.open_with(reading(&shelf, NEVER)).await;
    let is_all = |library: &Library| {
        let files = library.folder("Media").unwrap().files;
        files.iter().all(|file| file.failing.is_some())
    };
    until(&library, is_all).await;
    library.close().await;
    std::fs::remove_file(shelf.path("count")).unwrap();
    for path in hanging {
        change_unseen(&shelf, path, b"hangs   ");
    }

    let library = shelf
        .open_with(reading(&shelf, Duration::from_millis(1)))
        .await;
    shelf.write(FILM, "good file");
    library.rescan().await;
    let before = count(&shelf);
    until(&library, |library| library.films().len() == 1).await;
    let names = std::fs::read_to_string(shelf.path("count")).unwrap();
    let after = names.lines().skip(before);
    let first = after.take_while(|name| !FILM.ends_with(name)).count();
    assert!(first <= 2, "{first} others came first");
}

/// Such as a season that is being downloaded, all of whose files were never tried.
#[tokio::test]
async fn new_files_that_hang_hold_up_a_good_one_only_shortly() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, "good file");
    shelf.set_modified(FILM, SystemTime::UNIX_EPOCH);
    for n in 1..=4 {
        shelf.write(&format!("Media/{n}.mkv"), format!("hangs {n}"));
    }
    let options = Options {
        first_probe_limit: Duration::from_millis(300),
        probe_limit: NEVER,
        ..reading(&shelf, NEVER)
    };
    let library = shelf.open_with(options).await;
    until(&library, |library| !library.films().is_empty()).await;
}

#[tokio::test]
async fn a_file_that_takes_long_gets_more_time_at_its_second_try() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, "slow file");
    let options = Options {
        first_probe_limit: Duration::from_millis(300),
        ..reading(&shelf, Duration::from_millis(1))
    };
    let library = shelf.open_with(options).await;
    failed(&library, FILM).await;
    until(&library, |library| item(library, FILM).was_readable()).await;
}

#[tokio::test]
async fn a_video_that_was_readable_stays_while_it_is_not() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, "good file");
    let library = shelf.open_with(reading(&shelf, NEVER)).await;
    until(&library, |library| library.films().len() == 1).await;
    let before = item(&library, FILM);
    let link = shelf.link(&library, FILM);
    let is_as_before = |library: &Library| {
        let now = item(library, FILM);
        assert_eq!(
            (now.added, &now.technical),
            (before.added, &before.technical)
        );
        assert_eq!(
            (library.films().len(), shelf.link(library, FILM)),
            (1, link.clone())
        );
    };
    shelf.write(FILM, "bad file, for it is being replaced");
    library.rescan().await;
    failed(&library, FILM).await;
    is_as_before(&library);
    library.close().await;
    let library = shelf.open_with(reading(&shelf, NEVER)).await;
    failed(&library, FILM).await;
    is_as_before(&library);

    shelf.write(FILM, "good file again");
    library.rescan().await;
    until(&library, |library| item(library, FILM).failing.is_none()).await;
    is_as_before(&library);
}

/// Without a limit ffprobe would look for the rest until its time is up, and again at every try.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_large_file_of_which_little_has_arrived_is_not_read_again_before_it_changes() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, &samples().full[..2000]);
    let film = std::fs::File::options().write(true).open(shelf.path(FILM));
    film.unwrap().set_len(1 << 40).unwrap();
    let options = Options {
        minute: Duration::from_millis(10),
        first_probe_limit: NEVER,
        ..counted(&shelf)
    };
    let library = shelf.open_with(options).await;
    failed(&library, FILM).await;
    drop(library.look_now());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(count(&shelf), 1);

    shelf.write(FILM, &samples().full);
    library.rescan().await;
    until(&library, |library| library.films().len() == 1).await;
}
