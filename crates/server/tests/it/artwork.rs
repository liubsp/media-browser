//! Pictures from the videos and from TMDB, over HTTP.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_api::*;
use media_browser_server::library::Options;
use media_browser_server::settings::Secret;
use media_browser_server::{artwork, metadata};
use serde_json::json;
use tokio::time::sleep;

use crate::probing::samples;
use crate::remove::{agree, question, video};
use crate::shelf::{Shelf, quick};
use crate::site::{KEY, Site, no_pictures};
use crate::support::Reply;
use crate::tmdb::Tmdb;
use crate::waiting::{Freed, Silence, soon};

/// A video of 10 s in H.264 that is red for 1 s, then blue. Its pictures are twice as wide as they are stored.
fn squeezed(shelf: &Shelf) -> Vec<u8> {
    let path = shelf.path("made.mkv");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=red:s=360x360:r=10:d=1",
        ])
        .args(["-f", "lavfi", "-i", "color=blue:s=360x360:r=10:d=9"])
        .args([
            "-filter_complex",
            "concat,setsar=2",
            "-c:v",
            "libx264",
            "-g",
            "10",
        ])
        .arg(&path)
        .status();
    assert!(made.unwrap().success());
    std::fs::read(path).unwrap()
}

/// Runs `script` in place of ffmpeg. `$here` is the shelf's folder.
fn program(shelf: &Shelf, script: &str) -> PathBuf {
    shelf.write(
        "ffmpeg.sh",
        format!("#!/bin/sh\nhere={:?}\n{script}\n", shelf.path("")),
    );
    let path = shelf.path("ffmpeg.sh");
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    path
}

/// The real one, which notes when it starts and ends. It hands over the picture last, since it may be ended then.
const NOTED: &str = "echo start >> \"$here/runs\"\nffmpeg \"$@\" > \"$here/made.$$\"\ncode=$?\n\
    echo end >> \"$here/runs\"\ncat \"$here/made.$$\"\nexit $code";

fn runs(shelf: &Shelf) -> Vec<String> {
    let runs = std::fs::read_to_string(shelf.path("runs")).unwrap_or_default();
    runs.lines().map(str::to_owned).collect()
}

fn with(ffmpeg: PathBuf) -> metadata::Options {
    metadata::Options {
        artwork: artwork::Options {
            ffmpeg,
            minute: Duration::from_millis(100),
            between: Duration::ZERO,
            ..artwork::Options::default()
        },
        ..no_pictures()
    }
}

fn real() -> Options {
    Options {
        ffprobe: "ffprobe".into(),
        ..quick()
    }
}

/// The width, the height and the colour in the middle of a JPEG.
fn seen(reply: &Reply) -> (u32, u32, [u8; 3]) {
    assert_eq!(
        (reply.status, reply.header("content-type")),
        (StatusCode::OK, "image/jpeg")
    );
    let picture = image::load_from_memory_with_format(&reply.body, image::ImageFormat::Jpeg);
    let picture = picture.unwrap().into_rgb8();
    let (width, height) = picture.dimensions();
    (width, height, picture.get_pixel(width / 2, height / 2).0)
}

fn is_like(colour: [u8; 3], wanted: [u8; 3]) -> bool {
    colour.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) < 40)
}

#[tokio::test]
async fn a_cover_or_a_frame_is_taken_once_and_comes_in_the_width_asked_for() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write("Media/Alien.1979.mkv", squeezed(&shelf));
    shelf.write("Media/Brazil.1985.mkv", &samples().full);
    let site = Site::open(&shelf, real(), with(program(&shelf, NOTED))).await;
    let have_art = |tiles: &Vec<Tile>| {
        tiles.len() == 2
            && tiles
                .iter()
                .all(|t| t.art.poster.is_some() && t.art.wide.is_some())
    };
    let tiles = site.tiles_until("/api/films", have_art).await;

    // A frame from a fifth into the film, in its true shape, that stands in for the poster as well.
    let film = &tiles[0];
    assert_eq!(film.art.poster, film.art.wide);
    let version = film.art.wide.as_ref().unwrap().version.clone();
    assert!(!film.art.wide.as_ref().unwrap().is_tall);
    let address = format!("/api/art/{}/wide", film.id);
    for (query, width) in [
        ("?w=1", 320),
        ("?w=320", 320),
        ("?w=321", 640),
        ("?w=5000", 720),
        ("", 720),
    ] {
        let (w, h, colour) = seen(&site.server.get(&format!("{address}{query}"), &[]).await);
        assert_eq!((w, h), (width, width / 2), "{query}");
        assert!(is_like(colour, [0, 0, 254]), "{colour:?}");
    }

    // A browser keeps the picture of that version for good, and asks again after one without.
    let named = site
        .server
        .get(&format!("{address}?w=320&v={version}"), &[])
        .await;
    assert!(named.header("cache-control").contains("immutable"));
    for query in ["?w=320", "?w=320&v=another"] {
        let reply = site.server.get(&format!("{address}{query}"), &[]).await;
        assert_eq!(reply.header("cache-control"), "no-cache");
    }
    let tag = [("if-none-match", named.header("etag"))];
    let again = site.server.get(&format!("{address}?w=320"), &tag).await;
    assert_eq!(
        (again.status, again.body.len()),
        (StatusCode::NOT_MODIFIED, 0)
    );
    let other = site.server.get(&format!("{address}?w=640"), &tag).await;
    assert_eq!(other.status, StatusCode::OK);
    for wrong in [
        "/api/art/0123456789abcdef/wide",
        &format!("/api/art/{}/round", film.id),
    ] {
        assert_eq!(
            site.server.get(wrong, &[]).await.status,
            StatusCode::NOT_FOUND
        );
    }

    // The cover is wide, so there is no need for a frame. One ffmpeg ran after the other.
    assert_eq!(runs(&shelf), ["start", "end", "start", "end"]);
    site.close().await;
    let site = Site::open(&shelf, real(), with(program(&shelf, NOTED))).await;
    assert_eq!(site.tiles("/api/films").await, tiles);
    sleep(Duration::from_millis(500)).await;
    assert_eq!(runs(&shelf).len(), 4);
}

#[tokio::test]
async fn pictures_from_tmdb_come_before_a_frame() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Heat.1995.mkv", 170);
    shelf.video("Media/Dark/Dark S01E01.mkv", 50);
    let tmdb = Tmdb::new().await;
    let film = json!({ "poster_path": "/poster-film.png", "backdrop_path": "/wide-film.png" });
    tmdb.film(949, "Heat", 1995, 170, film);
    tmdb.series(
        7,
        "Dark",
        2017,
        50,
        &[1],
        json!({ "poster_path": "/poster-series.png" }),
    );
    shelf.settings.tmdb_key = Some(Secret(KEY.to_owned()));
    let options = metadata::Options {
        tmdb: tmdb.address(),
        ..with(program(&shelf, NOTED))
    };
    let library = Options {
        remember: Duration::ZERO,
        ..shelf.lengths()
    };
    let site = Site::open(&shelf, library, options).await;
    let has_art = |tiles: &Vec<Tile>| {
        tiles
            .iter()
            .any(|t| t.art.poster.as_ref().is_some_and(|p| p.is_tall) && t.art.wide.is_some())
    };
    let film = site.tiles_until("/api/films", has_art).await.remove(0);
    let series = site.tiles_until("/api/series", has_art).await.remove(0);
    let episode = site
        .json::<Series>(&format!("/api/series/{}", series.id))
        .await;
    let episode = episode.seasons[0].episodes[0].file.id.clone();
    for (id, shape, name, size) in [
        (&film.id, "poster", "poster-film.png", (640, 960)),
        (&film.id, "wide", "wide-film.png", (640, 360)),
        (&series.id, "poster", "poster-series.png", (640, 960)),
        // It has none of its own.
        (&series.id, "wide", "still-7-1-1.png", (640, 360)),
        (&episode, "poster", "still-7-1-1.png", (640, 360)),
    ] {
        let reply = site
            .server
            .get(&format!("/api/art/{id}/{shape}?w=640"), &[])
            .await;
        let (width, height, colour) = seen(&reply);
        assert_eq!((width, height), size, "{name}");
        let wanted = blake3::hash(name.as_bytes()).as_bytes()[..3]
            .try_into()
            .unwrap();
        assert!(
            is_like(colour, wanted),
            "{name}: {colour:?}, not {wanted:?}"
        );
    }
    assert!(runs(&shelf).is_empty(), "{:?}", runs(&shelf));

    // Of a film that is gone for good no picture stays.
    let kept = || {
        std::fs::read_dir(shelf.path("data/artwork"))
            .unwrap()
            .count()
    };
    assert_eq!(kept(), 4 * WIDTHS.len());
    shelf.remove("Media/Heat.1995.mkv");
    site.shows("/api/films", &[]).await;
    site.library.rescan().await;
    // It goes with the next change.
    shelf.write("Media/Unfinished.mkv", "not yet");
    soon(|| kept() == 2 * WIDTHS.len()).await;
}

/// A video of 1 s in H.264 with the picture `from` ffmpeg's filters as its cover, of which only a `part` is there.
fn covered(shelf: &Shelf, from: &str, part: f64) -> Vec<u8> {
    let run = |arguments: &str| {
        let mut command = Command::new("ffmpeg");
        command
            .current_dir(shelf.path(""))
            .args(["-v", "error", "-y"]);
        assert!(
            command
                .args(arguments.split(' '))
                .status()
                .unwrap()
                .success()
        );
    };
    run(&format!("-f lavfi -i {from} -frames:v 1 cover.jpg"));
    let cover = std::fs::read(shelf.path("cover.jpg")).unwrap();
    let part = (cover.len() as f64 * part) as usize;
    shelf.write("cover.jpg", &cover[..part]);
    run(
        "-f lavfi -i color=black:s=64x36:r=10:d=1 -c:v libx264 -attach cover.jpg \
         -metadata:s:t mimetype=image/jpeg -metadata:s:t filename=cover.jpg covered.mkv",
    );
    std::fs::read(shelf.path("covered.mkv")).unwrap()
}

/// Lets the file go on with nothing for longer than anybody could read it in the test's time.
fn lengthen(shelf: &Shelf, name: &str) {
    let film = std::fs::File::options().write(true).open(shelf.path(name));
    film.unwrap().set_len(1 << 40).unwrap();
}

#[tokio::test]
async fn a_cover_is_taken_without_reading_the_film_to_its_end() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(
        "Media/Alien.1979.mkv",
        covered(&shelf, "color=red:s=400x600", 1.0),
    );
    lengthen(&shelf, "Media/Alien.1979.mkv");
    let site = Site::open(&shelf, real(), with("ffmpeg".into())).await;
    let has_poster = |tiles: &Vec<Tile>| {
        tiles.len() == 1 && tiles[0].art.poster.as_ref().is_some_and(|p| p.is_tall)
    };
    let tiles = site.tiles_until("/api/films", has_poster).await;
    let address = format!("/api/art/{}/poster", tiles[0].id);
    let (_, _, colour) = seen(&site.server.get(&address, &[]).await);
    assert!(is_like(colour, [254, 0, 0]), "{colour:?}");
}

/// The real one, on Linux, where the system tells what a program has read. That is noted all the time, since ffmpeg may be
/// ended at any.
#[cfg(target_os = "linux")]
const COUNTED: &str = "(while cat /proc/$$/io > \"$here/new.$$\" 2>&1\n\
    do mv \"$here/new.$$\" \"$here/io.$$\"; sleep 0.01; done) > /dev/null 2>&1 &\nexec ffmpeg \"$@\"";

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_large_cover_takes_a_few_mb_of_a_large_film() {
    let shelf = Shelf::new(&["Media"]);
    // The film has about 80 Mbit/s, and its cover takes ffmpeg a while.
    let run = |arguments: &str| {
        let mut command = Command::new("ffmpeg");
        command.current_dir(shelf.path("")).args(["-v", "error"]);
        let status = command.args(arguments.split(' ')).status();
        assert!(status.unwrap().success());
    };
    run(
        "-f lavfi -i color=gray:s=640x360:r=25:d=1,noise=alls=100:allf=t -c:v libx264 -preset ultrafast \
         -b:v 80M -minrate 80M -maxrate 80M -bufsize 80M second.mkv",
    );
    run("-f lavfi -i testsrc2=s=2000x3000 -frames:v 1 cover.png");
    run(
        "-stream_loop 59 -i second.mkv -c copy -attach cover.png -metadata:s:t mimetype=image/png \
         -metadata:s:t filename=cover.png Media/Alien.1979.mkv",
    );
    let size = std::fs::metadata(shelf.path("Media/Alien.1979.mkv"))
        .unwrap()
        .len();
    assert!(size > 400_000_000, "{size}");

    let site = Site::open(&shelf, real(), with(program(&shelf, COUNTED))).await;
    let have_art = |tiles: &Vec<Tile>| {
        tiles.len() == 1
            && tiles[0].art.poster.as_ref().is_some_and(|p| p.is_tall)
            && tiles[0].art.wide.is_some()
    };
    site.tiles_until("/api/films", have_art).await;
    let files = std::fs::read_dir(shelf.path("")).unwrap().flatten();
    let counts = files.filter(|file| file.file_name().to_string_lossy().starts_with("io."));
    let read: Vec<u64> = counts
        .map(|file| {
            let told = std::fs::read_to_string(file.path()).unwrap();
            let line = told.lines().find_map(|line| line.strip_prefix("rchar: "));
            line.unwrap().parse().unwrap()
        })
        .collect();
    // The cover and the frame.
    assert_eq!(read.len(), 2);
    assert!(
        read.iter().all(|read| (100_000..60_000_000).contains(read)),
        "{read:?}"
    );
}

/// Only on Linux ffmpeg is ended when it has read too much, which nothing but this film makes it do.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_damaged_cover_holds_up_no_other_picture() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write("Media/Alien.1979.mkv", squeezed(&shelf));
    let damaged = covered(&shelf, "testsrc2=s=400x600", 0.5);
    shelf.write("Media/Brazil.1985.mkv", damaged);
    lengthen(&shelf, "Media/Brazil.1985.mkv");
    let site = Site::open(&shelf, real(), with("ffmpeg".into())).await;
    let have_art =
        |tiles: &Vec<Tile>| tiles.len() == 2 && tiles.iter().all(|t| t.art.wide.is_some());
    site.tiles_until("/api/films", have_art).await;
}

#[tokio::test]
async fn a_cover_comes_before_the_poster_of_tmdb_unless_it_is_tiny_or_damaged() {
    let mut shelf = Shelf::new(&["Media"]);
    let tmdb = Tmdb::new().await;
    for (id, title, cover, part) in [
        (1, "Alien", "color=red:s=400x600", 1.0),
        (2, "Brazil", "color=red:s=100x150", 1.0),
        (3, "Contact", "testsrc2=s=400x600", 0.5),
    ] {
        let film = covered(&shelf, cover, part);
        shelf.write(&format!("Media/{title}.1985.mkv"), film);
        let art = json!({ "poster_path": "/poster-film.png", "backdrop_path": "/wide-film.png" });
        tmdb.film(id, title, 1985, 100, art);
    }
    shelf.settings.tmdb_key = Some(Secret(KEY.to_owned()));
    let mut options = metadata::Options {
        tmdb: tmdb.address(),
        ..with(program(&shelf, NOTED))
    };
    options.artwork.minute = Duration::from_secs(3600);
    let site = Site::open(&shelf, real(), options).await;
    let have_art = |tiles: &Vec<Tile>| {
        tiles.len() == 3
            && tiles
                .iter()
                .all(|t| t.art.poster.as_ref().is_some_and(|p| p.is_tall) && t.art.wide.is_some())
    };
    site.tiles_until("/api/films", have_art).await;
    // The tiny one isn't even taken out.
    soon(|| runs(&shelf).len() == 4).await;
    let tiles = site.tiles_until("/api/films", have_art).await;
    let wanted = blake3::hash(b"poster-film.png").as_bytes()[..3]
        .try_into()
        .unwrap();
    for (tile, wanted) in tiles.iter().zip([[254, 0, 0], wanted, wanted]) {
        let address = format!("/api/art/{}/poster", tile.id);
        let (_, _, colour) = seen(&site.server.get(&address, &[]).await);
        assert!(is_like(colour, wanted), "{:?}: {colour:?}", tile.title);
    }
}

/// Whether this episode is there and has a wide picture.
fn has_wide(number: u16) -> impl Fn(&Series) -> bool {
    move |series| {
        let mut episodes = series.seasons.iter().flat_map(|season| &season.episodes);
        episodes.any(|e| e.place.episodes == [number] && e.art.wide.is_some())
    }
}

#[tokio::test]
async fn a_new_episode_of_a_known_series_waits_for_its_own_picture() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Dark/Dark S01E01.mkv", 50);
    let tmdb = Tmdb::new().await;
    tmdb.series(7, "Dark", 2017, 50, &[1], json!({}));
    shelf.settings.tmdb_key = Some(Secret(KEY.to_owned()));
    let options = metadata::Options {
        tmdb: tmdb.address(),
        ..with(program(&shelf, NOTED))
    };
    let site = Site::open(&shelf, shelf.lengths(), options).await;
    let dark = site.shows("/api/series", &["Dark"]).await;
    let dark = format!("/api/series/{}", dark[0].id);
    site.until(&dark, has_wide(1)).await;

    tmdb.series(7, "Dark", 2017, 50, &[2], json!({}));
    shelf.video("Media/Dark/Dark S01E02.mkv", 50);
    site.until(&dark, has_wide(2)).await;
    assert!(runs(&shelf).is_empty(), "{:?}", runs(&shelf));

    // One that TMDB doesn't know has nothing to wait for.
    shelf.video("Media/Dark/Dark S01E03.mkv", 50);
    soon(|| !runs(&shelf).is_empty()).await;
}

#[tokio::test]
async fn while_tmdb_is_down_a_frame_is_taken_after_a_while() {
    let mut shelf = Shelf::new(&["Media"]);
    // More than it is asked for at once: the others aren't tried, so that nothing but the time tells of them.
    for year in 1981..=1988 {
        shelf.video(&format!("Media/Heat.{year}.mkv"), 170);
    }
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let tmdb = Tmdb::new().await;
    tmdb.fails(Some(500));
    shelf.settings.tmdb_key = Some(Secret(KEY.to_owned()));
    let patience = Duration::from_secs(2);
    let options = metadata::Options {
        tmdb: tmdb.address(),
        patience,
        ..with(program(&shelf, "cat \"$here/frame.png\""))
    };
    let began = std::time::Instant::now();
    let site = Site::open(&shelf, shelf.lengths(), options).await;
    let have_art =
        |tiles: &Vec<Tile>| tiles.len() == 8 && tiles.iter().all(|t| t.art.wide.is_some());
    site.tiles_until("/api/films", have_art).await;
    assert!(began.elapsed() >= patience, "{:?}", began.elapsed());
}

#[tokio::test]
async fn a_disk_has_time_for_others_between_two_pictures_and_more_while_a_video_streams() {
    let hour = Duration::from_secs(3600);
    second_picture_waits(hour, Duration::ZERO, false).await;
    second_picture_waits(Duration::ZERO, hour, true).await;
}

async fn second_picture_waits(between: Duration, beside_streams: Duration, streams: bool) {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.video("Media/Alien.1979.mkv", 117);
    let mut options = with(program(
        &shelf,
        "echo \"$*\" >> \"$here/runs\"; cat \"$here/frame.png\"",
    ));
    options.artwork.between = between;
    options.artwork.beside_streams = beside_streams;
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let site = Site::open(&shelf, shelf.lengths(), options).await;
    soon(|| runs(&shelf).len() == 1).await;
    if streams {
        let link = shelf.link(&site.library, "Media/Alien.1979.mkv");
        let link = link.strip_prefix("https://media.example").unwrap();
        assert_eq!(site.server.get(link, &[]).await.status, StatusCode::OK);
    }

    shelf.video("Media/Brazil.1985.mkv", 143);
    site.shows("/api/films", &["Alien", "Brazil"]).await;
    // The other disk is at rest.
    shelf.video("More/Casablanca.1942.mkv", 102);
    soon(|| runs(&shelf).len() == 2).await;
    sleep(Duration::from_millis(500)).await;
    assert!(runs(&shelf)[1].contains("Casablanca"), "{:?}", runs(&shelf));
    assert_eq!(runs(&shelf).len(), 2);
}

#[tokio::test]
async fn a_frame_that_cannot_be_taken_is_tried_again_and_holds_up_no_other() {
    let shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Alien.1979.mkv", 117);
    shelf.video("Media/Brazil.1985.mkv", 143);
    let picture = crate::tmdb::picture("frame");
    shelf.write("frame.png", picture);
    // The one can't be read before the file `ready` is there.
    let script = "echo \"$*\" >> \"$here/runs\"\n\
        case \"$*\" in *Alien*) [ -e \"$here/ready\" ] || exit 1 ;; esac\n\
        cat \"$here/frame.png\"";
    let site = Site::open(&shelf, shelf.lengths(), with(program(&shelf, script))).await;
    let have_art = |wanted: [bool; 2]| {
        move |tiles: &Vec<Tile>| tiles.iter().map(|t| t.art.wide.is_some()).eq(wanted)
    };
    site.tiles_until("/api/films", have_art([false, true]))
        .await;
    shelf.write("ready", "");
    site.tiles_until("/api/films", have_art([true, true])).await;
    let of_the_good = runs(&shelf)
        .iter()
        .filter(|run| run.contains("Brazil"))
        .count();
    assert_eq!(of_the_good, 1);
}

/// As a NAS makes its own folders everywhere, for example.
#[tokio::test]
async fn what_others_put_beside_the_pictures_stays_and_what_was_never_finished_goes() {
    let shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Alien.1979.mkv", 117);
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let ffmpeg = program(&shelf, "cat \"$here/frame.png\"");
    let site = Site::open(&shelf, shelf.lengths(), with(ffmpeg.clone())).await;
    let has_art = |tiles: &Vec<Tile>| tiles.len() == 1 && tiles[0].art.wide.is_some();
    let tiles = site.tiles_until("/api/films", has_art).await;
    site.close().await;

    let folder = shelf.path("data/artwork");
    let names = || {
        let entries = std::fs::read_dir(&folder).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.collect::<std::collections::BTreeSet<_>>()
    };
    let before = names();
    let unfinished = before.first().unwrap().replace(".jpg", ".new");
    shelf.write(&format!("data/artwork/{unfinished}"), "half");
    shelf.write("data/artwork/@eaDir/index", "theirs");
    shelf.write("data/artwork/Thumbs.db", "theirs");
    let site = Site::open(&shelf, shelf.lengths(), with(ffmpeg)).await;
    assert_eq!(site.tiles("/api/films").await, tiles);
    let theirs = ["@eaDir", "Thumbs.db"].map(str::to_owned);
    assert_eq!(names(), before.into_iter().chain(theirs).collect());
}

/// Also one that is still being taken when the video goes.
#[tokio::test]
async fn the_pictures_of_a_deleted_film_go_with_it() {
    let shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Alien.1979.mkv", 117);
    shelf.video("Media/Brazil.1985.mkv", 132);
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let slow =
        "case \"$*\" in *Heat*) touch \"$here/begun\"; sleep 1; touch \"$here/taken\" ;; esac";
    let ffmpeg = program(&shelf, &format!("{slow}\ncat \"$here/frame.png\""));
    let site = Site::open(&shelf, shelf.lengths(), with(ffmpeg)).await;
    let have_art =
        |tiles: &Vec<Tile>| tiles.len() == 2 && tiles.iter().all(|tile| tile.art.wide.is_some());
    site.tiles_until("/api/films", have_art).await;
    let pictures_of = |query: &str| {
        let id = query.trim_start_matches("item=").to_owned();
        let entries = std::fs::read_dir(shelf.path("data/artwork")).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name.contains(&id)).count()
    };
    let delete = async |query: &str| {
        let asked = question(&site, query).await;
        assert_eq!(agree(&site, query, &asked).await.deleted, 1);
    };
    let [alien, brazil] = ["Media/Alien.1979.mkv", "Media/Brazil.1985.mkv"];
    let [alien, brazil] = [alien, brazil].map(|path| video(&site, path));
    let kept = pictures_of(&brazil);
    assert!(pictures_of(&alien) > 0 && kept > 0);
    delete(&alien).await;
    soon(|| pictures_of(&alien) == 0).await;
    assert_eq!(pictures_of(&brazil), kept);

    shelf.video("Media/Heat.1995.mkv", 170);
    soon(|| shelf.path("begun").exists()).await;
    let heat = video(&site, "Media/Heat.1995.mkv");
    delete(&heat).await;
    soon(|| shelf.path("taken").exists()).await;
    sleep(Duration::from_millis(500)).await;
    assert_eq!(pictures_of(&heat), 0);
}

#[tokio::test]
async fn a_share_that_hangs_holds_up_no_picture_of_another() {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.video("More/Casablanca.1942.mkv", 102);
    sleep(Duration::from_millis(20)).await;
    for year in 1981..=1985 {
        shelf.video(&format!("Media/Heat.{year}.mkv"), 170);
    }
    let plain = Site::plain(&shelf).await;
    let are_read =
        |tiles: &Vec<Tile>| tiles.len() == 6 && tiles.iter().all(|t| t.duration_seconds.is_some());
    plain.tiles_until("/api/films", are_read).await;
    plain.close().await;

    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    silence.begin();
    let library = Options {
        stall: Duration::from_secs(3600),
        on_disk: Options::default().on_disk,
        ..silence.options(&shelf.path("Media"))
    };
    let mut options = with(program(&shelf, "cat \"$here/frame.png\""));
    options.artwork.disk_limit = Duration::from_millis(500);
    options.artwork.minute = Duration::from_secs(3600);
    let site = Site::open(&shelf, library, options).await;
    let has_other = |tiles: &Vec<Tile>| {
        let other = tiles
            .iter()
            .find(|t| t.title.as_deref() == Some("Casablanca"));
        other.is_some_and(|tile| tile.art.wide.is_some())
    };
    site.tiles_until("/api/films", has_other).await;
    // The first of them told enough.
    assert_eq!(silence.waiting(), 1);
}

/// Films as ffprobe tells of them: two in HDR10, one in HLG, one that has nothing but Dolby Vision's own colours, and one in neither.
const LIGHTS: &str = r#"for last; do :; done
case "$last" in
*Dolby*) more=', "color_transfer": "smpte2084", "side_data_list":
    [{"side_data_type": "DOVI configuration record", "dv_profile": 5}]' ;;
*Dune*) more=', "color_transfer": "smpte2084"' ;;
*Contact*) more=', "color_transfer": "arib-std-b67"' ;;
esac
echo "{\"streams\": [{\"codec_type\": \"video\"$more}], \"format\": {\"duration\": \"100\"}}""#;

#[tokio::test]
async fn an_hdr_frame_is_converted_by_what_the_ffmpeg_there_can_do() {
    let shelf = Shelf::new(&["Media"]);
    for name in [
        "Dune.1984",
        "Dune.2021",
        "Contact.1997",
        "Dolby.2020",
        "Alien.1979",
    ] {
        shelf.add(&format!("Media/{name}.mkv"));
    }
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    // As that of Debian 13 answers.
    let script = "echo \"$*\" >> \"$here/runs\"\ncase \"$*\" in\n\
        *filter=scale*) echo 'out_color_matrix' ;;\n\
        *filter=zscale*) echo 'transfer' ;;\n\
        *filter=tonemap*) echo 'desat' ;;\n\
        *) cat \"$here/frame.png\" ;;\nesac";
    let library = Options {
        ffprobe: crate::probing::stand_in(&shelf, LIGHTS),
        ..quick()
    };
    let site = Site::open(&shelf, library, with(program(&shelf, script))).await;
    let have_art = |tiles: &Vec<Tile>| {
        let have = tiles.iter().map(|t| t.art.wide.is_some());
        have.eq([true, true, false, true, true])
    };
    site.tiles_until("/api/films", have_art).await;
    sleep(Duration::from_millis(300)).await;
    let runs = runs(&shelf);
    let of = |name: &str| -> Vec<&String> { runs.iter().filter(|r| r.contains(name)).collect() };
    assert_eq!(of("filter=").len(), 3, "{runs:?}");
    for (name, count, light) in [("Dune", 2, "smpte2084"), ("Contact", 1, "arib-std-b67")] {
        let of = of(name);
        assert_eq!(of.len(), count);
        let is_converted = |run: &&String| run.contains("tonemap") && run.contains(light);
        assert!(of.iter().all(is_converted), "{of:?}");
    }
    assert_eq!(of("Alien").len(), 1);
    assert!(!of("Alien")[0].contains("tonemap"));
    // Its colours would be wrong whatever is done.
    assert_eq!(of("Dolby").len(), 0);
}

/// As the system does with a program when memory runs short.
#[tokio::test]
async fn an_ffmpeg_that_is_killed_while_asked_what_it_can_do_is_asked_again() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/Dune.1984.mkv");
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let script = "echo \"$*\" >> \"$here/runs\"\ncase \"$*\" in\n\
        *filter=*) test -e \"$here/killed\" || { : > \"$here/killed\"; kill -9 $$; }\n\
        echo 'out_transfer' ;;\n\
        *) cat \"$here/frame.png\" ;;\nesac";
    let library = Options {
        ffprobe: crate::probing::stand_in(&shelf, LIGHTS),
        ..quick()
    };
    let site = Site::open(&shelf, library, with(program(&shelf, script))).await;
    let has_art = |tiles: &Vec<Tile>| tiles.len() == 1 && tiles[0].art.wide.is_some();
    site.tiles_until("/api/films", has_art).await;
    let runs = runs(&shelf);
    let frame = runs.iter().find(|run| run.contains("Dune")).unwrap();
    assert!(frame.contains("out_transfer=bt709"), "{runs:?}");
}

#[tokio::test]
async fn an_hdr_frame_has_the_colours_of_the_film() {
    let shelf = Shelf::new(&["Media"]);
    // A strong green, which without the conversion is a pale one. Of the second only the file tells how its light is
    // stored, not the pictures themselves; ffprobe 7 doesn't pass that on, so there it counts as an ordinary film.
    let mut hdr = Vec::new();
    for (year, name, told) in [
        (2021, "Dune.2021", ""),
        (1979, "Alien.1979", ":transfer=unknown"),
    ] {
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "color=0x649150:s=640x360:r=10:d=1", "-vf"])
            .arg("format=yuv420p10le,setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc")
            .args(["-c:v", "libx265", "-x265-params", &format!("log-level=none{told}")])
            .arg(shelf.path("made.mkv"))
            .status();
        assert!(made.unwrap().success());
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-show_entries", "stream=color_transfer"])
            .arg(shelf.path("made.mkv"))
            .output();
        if String::from_utf8_lossy(&probe.unwrap().stdout).contains("smpte2084") {
            hdr.push(year);
        }
        shelf.rename("made.mkv", &format!("Media/{name}.mkv"));
    }
    assert!(hdr.contains(&2021), "{hdr:?}");
    let site = Site::open(&shelf, real(), with("ffmpeg".into())).await;
    let has_art =
        |tiles: &Vec<Tile>| tiles.len() == 2 && tiles.iter().all(|tile| tile.art.wide.is_some());
    let films = site.tiles_until("/api/films", has_art).await;
    for film in &films {
        let is_hdr = film.badges.iter().any(|badge| badge == "HDR");
        assert_eq!(is_hdr, hdr.contains(&film.year.unwrap()), "{film:?}");
        if !is_hdr {
            continue;
        }
        let address = format!("/api/art/{}/wide", film.id);
        let (_, _, [red, green, blue]) = seen(&site.server.get(&address, &[]).await);
        assert!(
            green > 100 && red < 50 && blue < 50,
            "{film:?} {red} {green} {blue}"
        );
    }
}

#[tokio::test]
async fn frames_of_an_earlier_release_are_taken_again() {
    let shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Alien.1979.mkv", 117);
    shelf.write("frame.png", crate::tmdb::picture("frame"));
    let ffmpeg = program(
        &shelf,
        "echo start >> \"$here/runs\"\ncat \"$here/frame.png\"",
    );
    let site = Site::open(&shelf, shelf.lengths(), with(ffmpeg.clone())).await;
    soon(|| runs(&shelf).len() == 1).await;
    let has_art = |tiles: &Vec<Tile>| tiles.len() == 1 && tiles[0].art.wide.is_some();
    site.tiles_until("/api/films", has_art).await;
    site.close().await;

    for file in std::fs::read_dir(shelf.path("data/artwork")).unwrap() {
        let path = file.unwrap().path();
        let name = path.to_str().unwrap();
        let (of, rest) = name.split_once("_wide_").unwrap();
        // The first ones told the size and the time of the video, and no recipe.
        let (frame, of) = of.rsplit_once('_').unwrap();
        let of: Vec<&str> = of.split('-').take(2).collect();
        let earlier = format!("{frame}_{}_wide_{rest}", of.join("-"));
        std::fs::rename(&path, earlier).unwrap();
    }
    let _site = Site::open(&shelf, shelf.lengths(), with(ffmpeg)).await;
    soon(|| runs(&shelf).len() == 2).await;
}
