//! Technical data, read by the real ffprobe from tiny films, or by a stand-in where its behaviour is what matters.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use media_browser_server::library::{Hdr, Library, Options, Technical};
use tokio::time::timeout;

use crate::shelf::{Shelf, at, quick, until};

const FILM: &str = "Media/Alien.1979.mkv";

/// Films made once for all tests.
struct Samples {
    /// H.264, 2 s, two audio tracks, subtitles, a title and a cover.
    full: Vec<u8>,
    hdr10: Vec<u8>,
    hlg: Vec<u8>,
}

fn samples() -> &'static Samples {
    static SAMPLES: OnceLock<Samples> = OnceLock::new();
    SAMPLES.get_or_init(|| {
        let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let path = |name: &str| folder.path().join(name);
        std::fs::write(path("a.srt"), "1\n00:00:00,000 --> 00:00:01,000\nHello\n").unwrap();
        let make = |arguments: &str, name: &str| {
            let mut command = Command::new("ffmpeg");
            command.current_dir(folder.path()).args(["-v", "error", "-y"]);
            let made = command.args(arguments.split(' ')).arg(name).status().unwrap();
            assert!(made.success(), "ffmpeg {arguments} {name}");
            std::fs::read(path(name)).unwrap()
        };
        let picture = "-f lavfi -i color=red:s=64x36:r=10:d=2";
        make(&format!("{picture} -frames:v 1"), "cover.jpg");
        let full = make(
            &format!(
                "{picture} -f lavfi -i sine=d=2 -i a.srt -map 0 -map 1 -map 1 -map 2 -c:v libx264 -c:a aac -ac:a:1 2 \
                 -metadata title=Nostromo -metadata:s:a:0 language=eng -metadata:s:a:1 language=ger \
                 -metadata:s:a:1 title=Kommentar -metadata:s:s:0 language=fre \
                 -attach cover.jpg -metadata:s:t mimetype=image/jpeg -metadata:s:t filename=cover.jpg"
            ),
            "full.mkv",
        );
        let hdr = |transfer: &str| {
            let colours = format!(
                "format=yuv420p10le,setparams=color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc"
            );
            let encode = "-c:v libx265 -x265-params log-level=none";
            make(&format!("{picture} -vf {colours} {encode}"), &format!("{transfer}.mkv"))
        };
        Samples {
            full,
            hdr10: hdr("smpte2084"),
            hlg: hdr("arib-std-b67"),
        }
    })
}

/// With the real ffprobe.
fn real() -> Options {
    Options {
        ffprobe: "ffprobe".into(),
        ..quick()
    }
}

/// A program in place of ffprobe. Its folder is `$here`.
fn stand_in(shelf: &Shelf, script: &str) -> PathBuf {
    let here = shelf.path("");
    shelf.write(
        "ffprobe.sh",
        format!("#!/bin/sh\nhere={here:?}\n{script}\n"),
    );
    let path = shelf.path("ffprobe.sh");
    std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
    path
}

/// The real ffprobe, with a line in `$here/count` for every start.
fn counted(shelf: &Shelf) -> Options {
    Options {
        ffprobe: stand_in(shelf, "echo start >> \"$here/count\"\nexec ffprobe \"$@\""),
        ..quick()
    }
}

fn count(shelf: &Shelf) -> usize {
    let lines = std::fs::read_to_string(shelf.path("count")).unwrap_or_default();
    lines.lines().count()
}

fn technical(library: &Library, path: &str) -> Option<Arc<Technical>> {
    at(library, path)?.technical.clone()
}

async fn read(library: &Library, path: &str) -> Arc<Technical> {
    until(library, |library| technical(library, path).is_some()).await;
    technical(library, path).unwrap()
}

#[tokio::test]
async fn a_film_tells_its_duration_picture_tracks_title_and_cover() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, &samples().full);
    let library = shelf.open_with(real()).await;
    let film = read(&library, FILM).await;
    let duration = film.duration.unwrap().as_secs_f64();
    assert!((1.9..2.2).contains(&duration), "{duration}");
    assert_eq!((film.width, film.height), (Some(64), Some(36)));
    assert_eq!(film.frame_rate, Some(10.0));
    assert_eq!(
        (film.video_codec.as_deref(), film.hdr),
        (Some("h264"), None)
    );
    let audio = film.audio.iter().map(|track| {
        let text = |text: &Option<String>| text.clone().unwrap_or_default();
        (
            text(&track.codec),
            text(&track.language),
            text(&track.title),
            track.channels,
        )
    });
    let expected = [
        ("aac", "eng", "", Some(1)),
        ("aac", "ger", "Kommentar", Some(2)),
    ];
    let expected = expected.map(|(a, b, c, d)| (a.to_owned(), b.to_owned(), c.to_owned(), d));
    assert_eq!(audio.collect::<Vec<_>>(), expected);
    assert_eq!(film.subtitles.len(), 1);
    assert_eq!(film.subtitles[0].language.as_deref(), Some("fre"));
    assert_eq!(
        (film.title.as_deref(), film.has_cover),
        (Some("Nostromo"), true)
    );

    // The next start knows it without reading the film again.
    library.close().await;
    let library = shelf.open().await;
    assert_eq!(technical(&library, FILM), Some(film));
}

#[tokio::test]
async fn hdr_is_told_by_its_kind() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write("Media/one.mkv", &samples().hdr10);
    shelf.write("Media/two.mkv", &samples().hlg);
    let library = shelf.open_with(real()).await;
    assert_eq!(read(&library, "Media/one.mkv").await.hdr, Some(Hdr::Hdr10));
    assert_eq!(read(&library, "Media/two.mkv").await.hdr, Some(Hdr::Hlg));
}

/// By a stand-in, since such films take ffmpeg long to make.
#[tokio::test]
async fn a_frame_rate_is_told_where_the_file_has_one() {
    let shelf = Shelf::new(&["Media"]);
    for name in ["film", "guessed", "unknown"] {
        shelf.add(&format!("Media/{name}.mkv"));
    }
    let options = Options {
        ffprobe: stand_in(
            &shelf,
            r#"case "$*" in
*film*) rates='"avg_frame_rate": "24000/1001", "r_frame_rate": "48/1"' ;;
*guessed*) rates='"avg_frame_rate": "0/0", "r_frame_rate": "25/1"' ;;
*) rates='"avg_frame_rate": "0/0", "r_frame_rate": "0/0"' ;;
esac
echo "{\"streams\": [{\"codec_type\": \"video\", \"codec_name\": \"hevc\", $rates}]}""#,
        ),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    let film = read(&library, "Media/film.mkv").await.frame_rate.unwrap();
    assert!((23.975..23.977).contains(&film), "{film}");
    let guessed = read(&library, "Media/guessed.mkv").await;
    assert_eq!(guessed.frame_rate, Some(25.0));
    let unknown = read(&library, "Media/unknown.mkv").await;
    assert_eq!(unknown.frame_rate, None);
}

/// ffmpeg can't make such films, so a stand-in says what ffprobe says of them.
#[tokio::test]
async fn hdr10_plus_and_dolby_vision_are_told_from_hdr10() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/plus.mkv");
    shelf.add("Media/dolby.mkv");
    let options = Options {
        ffprobe: stand_in(
            &shelf,
            r#"video='"codec_type": "video", "codec_name": "hevc", "color_transfer": "smpte2084"'
case "$*" in
*dolby*) echo "{\"streams\": [{$video, \"side_data_list\": [{\"side_data_type\": \"DOVI configuration record\"}]}]}" ;;
*-show_frames*)
    kind='HDR Dynamic Metadata SMPTE2094-40 (HDR10+)'
    echo "{\"frames\": [{\"side_data_list\": [{\"side_data_type\": \"$kind\"}]}]}" ;;
*) echo "{\"streams\": [{$video}], \"format\": {}}" ;;
esac"#,
        ),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    assert_eq!(
        read(&library, "Media/plus.mkv").await.hdr,
        Some(Hdr::Hdr10Plus)
    );
    assert_eq!(
        read(&library, "Media/dolby.mkv").await.hdr,
        Some(Hdr::DolbyVision)
    );
}

#[tokio::test]
async fn a_file_is_read_once_until_it_changes_even_if_it_cannot_be_read() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write("Media/Good.mkv", &samples().full);
    shelf.write("Media/Broken.mkv", "this is no film");
    let library = shelf.open_with(counted(&shelf)).await;
    until(&library, |library| {
        library.films().iter().all(|film| film.probed)
    })
    .await;
    assert_eq!(count(&shelf), 2);
    assert!(technical(&library, "Media/Good.mkv").is_some());
    assert!(technical(&library, "Media/Broken.mkv").is_none());

    // Nor after a rename, a scan or a restart.
    shelf.rename("Media/Good.mkv", "Media/Better.mkv");
    library.rescan().await;
    library.close().await;
    let library = shelf.open_with(counted(&shelf)).await;
    library.rescan().await;
    // It is read last, so anything read again would have been counted by then.
    shelf.write("Media/Broken.mkv", &samples().hdr10);
    library.rescan().await;
    read(&library, "Media/Broken.mkv").await;
    // The second look for HDR10+ makes one more.
    assert_eq!(count(&shelf), 4);
    assert!(technical(&library, "Media/Better.mkv").is_some());
}

#[tokio::test]
async fn a_replaced_film_shows_its_new_data() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, &samples().full);
    let library = shelf.open_with(real()).await;
    read(&library, FILM).await;
    shelf.write(FILM, &samples().hdr10);
    library.rescan().await;
    let is_new = |library: &Library| technical(library, FILM).unwrap().hdr == Some(Hdr::Hdr10);
    until(&library, is_new).await;
}

#[tokio::test]
async fn at_most_two_are_read_at_a_time() {
    let shelf = Shelf::new(&["Media", "More"]);
    for n in 0..6 {
        shelf.add(&format!("Media/{n}.mkv"));
        shelf.add(&format!("More/{n}.mkv"));
    }
    let script = "echo start >> \"$here/count\"; sleep 0.1; echo end >> \"$here/count\"; echo '{}'";
    let options = Options {
        ffprobe: stand_in(&shelf, script),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    until(&library, |library| {
        library.films().iter().all(|film| film.technical.is_some())
    })
    .await;
    let log = std::fs::read_to_string(shelf.path("count")).unwrap();
    let mut running = 0;
    let running = log.lines().map(|line| {
        running += if line == "start" { 1 } else { -1 };
        running
    });
    assert_eq!(running.max(), Some(2));
}

fn is_running(process: &str) -> bool {
    let asked = Command::new("kill").args(["-0", process.trim()]).output();
    asked.unwrap().status.success()
}

async fn ended(process: &str) {
    let ended = timeout(Duration::from_secs(10), async {
        while is_running(process) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    ended.await.expect("ffprobe still runs");
}

#[tokio::test]
async fn an_ffprobe_that_hangs_is_ended_in_time_and_with_the_server() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add("Media/hangs.mkv");
    shelf.add("Media/fine.mkv");
    let script =
        r#"case "$*" in *hangs*) echo $$ >> "$here/count"; exec sleep 600 ;; esac; echo '{}'"#;
    let options = |probe_limit| Options {
        ffprobe: stand_in(&shelf, script),
        probe_limit,
        ..quick()
    };
    let processes = || std::fs::read_to_string(shelf.path("count")).unwrap_or_default();
    let started = async |n| {
        let started = timeout(Duration::from_secs(10), async {
            while processes().lines().count() < n {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        started.await.expect("it wasn't started");
        processes().lines().last().unwrap().to_owned()
    };

    let library = shelf.open_with(options(Duration::from_secs(600))).await;
    let process = started(1).await;
    assert!(is_running(&process));
    read(&library, "Media/fine.mkv").await;
    library.close().await;
    ended(&process).await;

    let library = shelf.open_with(options(Duration::from_millis(500))).await;
    let process = started(2).await;
    ended(&process).await;
    assert!(at(&library, "Media/hangs.mkv").is_some());
}

/// Files that couldn't be read for no fault of theirs are read later.
#[tokio::test]
async fn a_missing_ffprobe_or_permission_is_made_up_for() {
    let shelf = Shelf::new(&["Media"]);
    shelf.write(FILM, &samples().full);
    shelf.write("Media/Closed.mkv", &samples().full);
    let options = Options {
        ffprobe: shelf.path("ffprobe.sh"),
        ..quick()
    };
    let library = shelf.open_with(options).await;
    assert_eq!(library.films().len(), 2);
    assert!(library.films().iter().all(|film| !film.probed));
    // Installed while the server runs.
    counted(&shelf);
    library.rescan().await;
    read(&library, FILM).await;
    library.close().await;
    shelf.forget_database();

    let allow = |mode| {
        let path = shelf.path("Media/Closed.mkv");
        std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
    };
    allow(0o000);
    let library = shelf.open_with(real()).await;
    read(&library, FILM).await;
    allow(0o644);
    library.rescan().await;
    read(&library, "Media/Closed.mkv").await;
}

/// Such as after a disk that hung for a while. A film that never ends well isn't tried for ever.
#[tokio::test]
async fn a_read_that_did_not_finish_is_tried_again_a_few_times() {
    let result = r#"echo '{"streams": [], "format": {"duration": "7.0"}}'"#;
    for (failure, times, is_read) in [
        ("sleep 100", 1, true),
        ("kill -9 $$", 2, true),
        ("kill -9 $$", 99, false),
    ] {
        let shelf = Shelf::new(&["Media"]);
        shelf.add(FILM);
        let script = format!(
            "echo start >> \"$here/count\"\n\
             if [ $(wc -l < \"$here/count\") -gt {times} ]; then {result}; else exec {failure}; fi",
        );
        let script = script.replace("exec kill", "kill");
        let options = Options {
            ffprobe: stand_in(&shelf, &script),
            probe_limit: Duration::from_millis(500),
            ..quick()
        };
        let library = shelf.open_with(options).await;
        let probed = async || {
            while !at(&library, FILM).unwrap().probed {
                library.rescan().await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(Duration::from_secs(20), probed()).await.unwrap();
        assert_eq!(at(&library, FILM).unwrap().technical.is_some(), is_read);
        let starts = std::fs::read_to_string(shelf.path("count")).unwrap();
        assert!(starts.lines().count() <= 3, "{failure}: {starts}");
    }
}
