use std::fs::File;
use std::os::unix::fs::{FileExt, MetadataExt, symlink};
use std::path::Path;
use std::time::{Duration, SystemTime};

use axum::http::{Method, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use tokio::time::{sleep, timeout};

use crate::support::{
    Media, Server, collect, link_path, make_pipe, path_named, pattern, release_pipe, send,
};

const FILM: &str = "Alien (1979)/Alien (1979).mkv";
const MIB: usize = 1024 * 1024;

#[tokio::test]
async fn the_server_says_it_is_up() {
    let server = Media::new().serve().await;
    assert_eq!(server.get("/health", &[]).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_film_arrives_whole() {
    let media = Media::new();
    let content = pattern(5 * MIB + 123);
    media.add(FILM, &content);
    let server = media.serve().await;

    let reply = server.get(&link_path(FILM), &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.header("content-length"), content.len().to_string());
    assert_eq!(reply.header("accept-ranges"), "bytes");
    let etag = reply.header("etag");
    assert!(
        etag.len() > 2 && etag.starts_with('"') && etag.ends_with('"'),
        "not a strong ETag: {etag}"
    );
    assert!(reply.body == content);
}

#[tokio::test]
async fn an_empty_file_arrives_empty() {
    let media = Media::new();
    media.add(FILM, "");
    let server = media.serve().await;
    let reply = server.get(&link_path(FILM), &[]).await;
    assert_eq!((reply.status, reply.body.len()), (StatusCode::OK, 0));
}

#[tokio::test]
async fn a_range_brings_that_part() {
    let media = Media::new();
    let content = pattern(3 * MIB);
    media.add(FILM, &content);
    let server = media.serve().await;
    let len = content.len();

    for (range, from, to) in [
        ("bytes=0-99", 0, 100),
        ("bytes=100-", 100, len),
        ("bytes=-100", len - 100, len),
        ("bytes=0-0", 0, 1),
        ("bytes=1048570-1048590", 1_048_570, 1_048_591),
        // More than there is: up to the end.
        ("bytes=3145000-99999999", 3_145_000, len),
        ("bytes=-99999999", 0, len),
        ("bytes=5-99999999999999999999999", 5, len),
        ("Bytes=0-99", 0, 100),
    ] {
        let reply = server.get(&link_path(FILM), &[("range", range)]).await;
        assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT, "{range}");
        assert_eq!(
            reply.header("content-range"),
            format!("bytes {from}-{}/{len}", to - 1)
        );
        assert_eq!(reply.header("content-length"), (to - from).to_string());
        assert_eq!(reply.header("accept-ranges"), "bytes");
        assert!(reply.body == content[from..to], "{range}: wrong bytes");
    }
}

#[tokio::test]
async fn a_range_past_the_end_is_refused_with_the_length() {
    let media = Media::new();
    media.add(FILM, pattern(1000));
    let server = media.serve().await;
    for range in [
        "bytes=1000-",
        "bytes=5000-6000",
        "bytes=-0",
        "bytes=99999999999999999999999-",
    ] {
        let reply = server.get(&link_path(FILM), &[("range", range)]).await;
        assert_eq!(reply.status, StatusCode::RANGE_NOT_SATISFIABLE, "{range}");
        assert_eq!(reply.header("content-range"), "bytes */1000", "{range}");
    }
}

#[tokio::test]
async fn an_empty_film_has_no_range() {
    let media = Media::new();
    media.add(FILM, "");
    let server = media.serve().await;
    for range in ["bytes=0-", "bytes=0-0", "bytes=-100"] {
        let reply = server.get(&link_path(FILM), &[("range", range)]).await;
        assert_eq!(reply.status, StatusCode::RANGE_NOT_SATISFIABLE, "{range}");
        assert_eq!(reply.header("content-range"), "bytes */0", "{range}");
    }
}

/// Else nginx would write a film to its own disk first.
#[tokio::test]
async fn every_answer_asks_a_proxy_not_to_buffer_it() {
    let media = Media::new();
    media.add(FILM, "the film");
    let server = media.serve().await;
    let film = link_path(FILM);
    for (path, range, status) in [
        (film.as_str(), "", StatusCode::OK),
        (&film, "bytes=0-3", StatusCode::PARTIAL_CONTENT),
        (&film, "bytes=99-", StatusCode::RANGE_NOT_SATISFIABLE),
        ("/media/0000000000000000/x.mkv", "", StatusCode::NOT_FOUND),
    ] {
        let reply = server.get(path, &[("range", range)]).await;
        assert_eq!(reply.status, status);
        assert_eq!(reply.header("x-accel-buffering"), "no", "{status}");
    }
}

#[tokio::test]
async fn several_or_senseless_ranges_bring_the_whole_film() {
    let media = Media::new();
    let content = pattern(1000);
    media.add(FILM, &content);
    let server = media.serve().await;
    for range in [
        "bytes=0-99,200-299",
        "bytes=99-0",
        "bytes=-",
        "bytes=+1-5",
        "bytes",
        "seconds=0-99",
    ] {
        let reply = server.get(&link_path(FILM), &[("range", range)]).await;
        assert_eq!(reply.status, StatusCode::OK, "{range}");
        assert!(reply.body == content, "{range}");
    }
}

#[tokio::test]
async fn a_resumed_film_that_changed_starts_over() {
    let media = Media::new();
    let path = media.add(FILM, pattern(1000));
    let server = media.serve().await;
    let link = link_path(FILM);
    let etag = server.get(&link, &[]).await.header("etag").to_owned();

    let resume = [("range", "bytes=900-"), ("if-range", etag.as_str())];
    let reply = server.get(&link, &resume).await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(reply.body.len(), 100);

    let weak = format!("W/{etag}");
    let reply = server
        .get(&link, &[("range", "bytes=900-"), ("if-range", &weak)])
        .await;
    assert_eq!(reply.status, StatusCode::OK, "a weak ETag proves nothing");

    // The same length, only newer.
    let newer = vec![7; 1000];
    std::fs::write(&path, &newer).unwrap();
    let file = File::options().write(true).open(&path).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(1))
        .unwrap();
    let reply = server.get(&link, &resume).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_ne!(reply.header("etag"), etag);
    assert!(reply.body == newer);
}

/// As players open an MKV: ask what the file is, read its start, then the index at its end, on one connection.
#[tokio::test]
async fn one_connection_serves_the_requests_that_open_a_film() {
    let media = Media::new();
    let content = pattern(3 * MIB);
    media.add(FILM, &content);
    let server = media.serve().await;
    let link = link_path(FILM);
    let mut connection = server.connect().await;

    let head = collect(send(&mut connection, Method::HEAD, &link, &[]).await).await;
    assert_eq!(head.status, StatusCode::OK);
    assert!(head.body.is_empty());
    let whole = server.get(&link, &[]).await;
    for name in ["content-length", "content-type", "etag", "accept-ranges"] {
        assert_eq!(head.header(name), whole.header(name), "{name}");
    }

    for (range, part) in [
        ("bytes=0-4095", &content[..4096]),
        ("bytes=-4096", &content[content.len() - 4096..]),
    ] {
        let response = send(&mut connection, Method::GET, &link, &[("range", range)]).await;
        assert!(collect(response).await.body == part, "{range}");
    }
}

#[tokio::test]
async fn every_format_has_its_content_type() {
    let formats = [
        ("mkv", "video/x-matroska"),
        ("mp4", "video/mp4"),
        ("m4v", "video/mp4"),
        ("webm", "video/webm"),
        ("avi", "video/x-msvideo"),
        ("mov", "video/quicktime"),
        ("ts", "video/mp2t"),
        ("m2ts", "video/mp2t"),
        ("MKV", "video/x-matroska"),
    ];
    let media = Media::new();
    for (index, (extension, _)) in formats.iter().enumerate() {
        media.add(&format!("{index}/film.{extension}"), "film");
    }
    let server = media.serve().await;
    for (index, (extension, expected)) in formats.iter().enumerate() {
        let link = link_path(&format!("{index}/film.{extension}"));
        let reply = server.get(&link, &[]).await;
        assert_eq!(reply.header("content-type"), *expected, "{extension}");
    }
}

#[tokio::test]
async fn only_the_id_chooses_the_film() {
    let media = Media::new();
    media.add(FILM, "the film");
    let server = media.serve().await;

    for name in ["Renamed.mkv", "x", "%FF%FE.mkv", "a%25b"] {
        let reply = server.get(&path_named(FILM, name), &[]).await;
        assert_eq!(reply.body, b"the film", "{name}");
    }
    for path in [
        "/media/0000000000000000/Alien%20%281979%29.mkv",
        "/media/none/Alien%20%281979%29.mkv",
        "/media/../Cargo.toml",
    ] {
        let reply = server.get(path, &[]).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn a_film_removed_from_the_disk_is_not_found() {
    let media = Media::new();
    let path = media.add(FILM, "the film");
    let server = media.serve().await;
    assert_eq!(
        server.get(&link_path(FILM), &[]).await.status,
        StatusCode::OK
    );
    std::fs::remove_file(path).unwrap();
    let reply = server.get(&link_path(FILM), &[]).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn any_file_name_plays_through_its_link() {
    let names = [
        "#1 Hit.mkv",
        "Who? What?.mkv",
        "100% Wolf.mkv",
        "50%25.mkv",
        "a;b&c=d+e.mkv",
        "It's \"Quoted\".mkv",
        "  spaces  .mkv",
        "🎬 Film 👩‍🚀.mkv",
        "Сталкер (1979).mkv",
        "千と千尋の神隠し.mkv",
        "Amélie.mkv",
        "back\\slash.mkv",
        "Und dann....mkv",
    ];
    let media = Media::new();
    for name in names {
        media.add(&format!("{name}.folder/{name}"), name);
    }
    let server = media.serve().await;
    for name in names {
        let link = link_path(&format!("{name}.folder/{name}"));
        let reply = server.get(&link, &[]).await;
        assert_eq!(reply.status, StatusCode::OK, "{name} at {link}");
        assert_eq!(reply.body, name.as_bytes(), "{name} at {link}");
    }
}

#[tokio::test]
async fn hidden_files_have_no_link_and_linked_folders_do() {
    let elsewhere = Media::new();
    elsewhere.add("Series/S01E01.mkv", "episode");
    let media = Media::new();
    media.add("._Alien.mkv", "resource fork");
    media.add(".trash/Old.mkv", "deleted");
    media.add("notes.txt", "text");
    symlink(elsewhere.path("Series"), media.path("Linked")).unwrap();
    // A link back to its own folder must not trap the walk.
    symlink(media.path(""), media.path("Loop")).unwrap();
    let server = media.serve().await;

    for inside in ["._Alien.mkv", ".trash/Old.mkv", "notes.txt"] {
        let reply = server.get(&link_path(inside), &[]).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{inside}");
    }
    let reply = server.get(&link_path("Linked/S01E01.mkv"), &[]).await;
    assert_eq!(reply.body, b"episode");
}

#[tokio::test]
async fn subtitles_beside_the_film_are_served_by_its_id() {
    let media = Media::new();
    media.add(FILM, "the film");
    let types = [
        (".srt", "application/x-subrip"),
        (".en.srt", "application/x-subrip"),
        (".de.forced.ASS", "text/x-ssa"),
        (".ssa", "text/x-ssa"),
        (" – русский.vtt", "text/vtt"),
    ];
    for (suffix, _) in types {
        media.add(&format!("Alien (1979)/Alien (1979){suffix}"), suffix);
    }
    let server = media.serve().await;
    for (suffix, content_type) in types {
        let link = link_path(&format!("Alien (1979){suffix}"));
        let name = link.rsplit('/').next().unwrap();
        let reply = server.get(&path_named(FILM, name), &[]).await;
        assert_eq!(reply.status, StatusCode::OK, "{suffix}");
        assert_eq!(reply.body, suffix.as_bytes());
        assert_eq!(reply.header("content-type"), content_type, "{suffix}");
        assert_eq!(reply.header("accept-ranges"), "bytes");
    }
}

#[tokio::test]
async fn nothing_else_is_reached_through_a_film() {
    let media = Media::new();
    media.add(FILM, "the film");
    media.add("Alien (1979)/Other.srt", "another film's");
    media.add("Alien (1979)/Alien (1979)s.srt", "another film's");
    media.add("Alien (1979)/Alien (1979)2.en.srt", "another film's");
    media.add("Alien (1979)/Alien (1979)я.srt", "another film's");
    media.add("Alien (1979)/Alien (1979)/deep.srt", "in a folder");
    media.add("Alien (1979)/Alien (1979).dir.srt/file", "in a folder");
    media.add("secret.srt", "outside the folder");
    let server = media.serve().await;
    for name in [
        "Other.srt",
        "Alien%20(1979)s.srt",
        "Alien%20(1979)2.en.srt",
        "Alien%20(1979)%D1%8F.srt",
        "Alien%20(1979).fr.srt",
        "Alien%20(1979).dir.srt",
        "Alien%20(1979)%2Fdeep.srt",
        "Alien%20(1979)%2F..%2F..%2Fsecret.srt",
        "Alien%20(1979)/../../secret.srt",
        "..%2Fsecret.srt",
        "%2E%2E%2Fsecret.srt",
        "../secret.srt",
        "..",
        "%2e%2e",
        "Alien%20(1979)%00.srt",
        ".srt",
        "a%2Fb.mkv",
        "",
    ] {
        let reply = server.get(&path_named(FILM, name), &[]).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{name}");
    }
}

/// Players ask for the subtitles of every name that begins like the film's.
#[tokio::test]
async fn subtitles_belong_to_the_film_whose_name_they_share_most_of() {
    let media = Media::new();
    for name in ["Alien.mkv", "Alien 2.mkv", "Alien 2.en.srt", "Alien 3.srt"] {
        media.add(name, name);
    }
    let server = media.serve().await;
    for (film, name, expected) in [
        ("Alien.mkv", "Alien%202.en.srt", StatusCode::NOT_FOUND),
        ("Alien 2.mkv", "Alien%202.en.srt", StatusCode::OK),
        ("Alien.mkv", "Alien%203.srt", StatusCode::OK),
    ] {
        let reply = server.get(&path_named(film, name), &[]).await;
        assert_eq!(reply.status, expected, "{name} of {film}");
    }
}

/// Opening a pipe waits for its other end, which never comes.
#[tokio::test]
async fn a_pipe_named_like_subtitles_is_not_opened() {
    let media = Media::new();
    media.add(FILM, "the film");
    let pipe = make_pipe(&media, "Alien (1979)/Alien (1979).srt");
    let server = media.serve().await;
    let name = path_named(FILM, "Alien%20(1979).srt");
    let reply = timeout(Duration::from_secs(3), server.get(&name, &[])).await;
    release_pipe(&pipe);
    assert!(reply.is_ok_and(|reply| reply.status == StatusCode::NOT_FOUND));
}

#[tokio::test]
async fn a_film_of_101_gib_plays_near_its_end() {
    let media = Media::new();
    let path = media.add(FILM, "");
    let len = 101u64 << 30;
    let file = File::options().write(true).open(&path).unwrap();
    file.set_len(len).unwrap();
    let marker = pattern(4096);
    let at = len - 10_000;
    file.write_all_at(&marker, at).unwrap();
    file.sync_all().unwrap();
    let on_disk = file.metadata().unwrap().blocks() * 512;
    assert!(on_disk < 1 << 30, "not sparse: {on_disk} bytes on disk");
    let server = media.serve().await;

    let range = format!("bytes={at}-{}", at + 4095);
    let reply = server.get(&link_path(FILM), &[("range", &range)]).await;
    assert_eq!(reply.status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        reply.header("content-range"),
        format!("bytes {at}-{}/{len}", at + 4095)
    );
    assert!(reply.body == marker);

    let last = [("range", "bytes=-10000")];
    let reply = server.get(&link_path(FILM), &last).await;
    assert!(reply.body.len() == 10_000 && reply.body.starts_with(&marker));
}

/// Asks for the film and pauses after its first MiB, long enough for the server to read as far ahead as it will.
async fn pause(server: &Server) -> (Vec<u8>, Incoming) {
    let mut connection = server.connect().await;
    let response = send(&mut connection, Method::GET, &link_path(FILM), &[]).await;
    let mut body = response.into_body();
    let mut received = Vec::new();
    while received.len() < MIB {
        let frame = body.frame().await.unwrap().unwrap();
        received.extend_from_slice(&frame.into_data().unwrap());
    }
    sleep(Duration::from_secs(1)).await;
    (received, body)
}

/// Receives the rest, and tells whether the stream came to its proper end.
async fn go_on((mut received, mut body): (Vec<u8>, Incoming)) -> (Vec<u8>, bool) {
    while let Some(frame) = body.frame().await {
        match frame {
            Ok(frame) => received.extend_from_slice(&frame.into_data().unwrap()),
            Err(_) => return (received, false),
        }
    }
    (received, true)
}

/// The film changes behind the paused player's back, with its time put back so that the server can't tell; what the
/// player gets afterwards shows how far ahead the server had read, which bounds the memory a paused stream holds.
#[tokio::test]
async fn a_paused_player_gets_the_rest_and_little_was_read_ahead() {
    let media = Media::new();
    let mut content = pattern(64 * MIB);
    let path = media.add(FILM, &content);
    let paused = pause(&media.serve().await).await;

    // Beyond what the server may hold (4 MiB) and what the sockets hold (a few MiB more).
    let changed_from = 24 * MIB;
    content[changed_from..].fill(7);
    let file = File::options().write(true).open(path).unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    file.write_all_at(&content[changed_from..], changed_from as u64)
        .unwrap();
    file.set_modified(modified).unwrap();

    let (received, complete) = go_on(paused).await;
    assert!(complete && received == content);
}

#[tokio::test]
async fn a_film_that_changes_ends_its_streams_and_mixes_no_bytes() {
    let old = pattern(64 * MIB);
    let overwrite = |file: &File| file.write_all_at(&vec![7; old.len()], 0).unwrap();
    let cut_short = |file: &File| file.set_len(32 * MIB as u64).unwrap();
    for change in [&overwrite as &dyn Fn(&File), &cut_short] {
        let media = Media::new();
        let path = media.add(FILM, &old);
        let paused = pause(&media.serve().await).await;
        change(&File::options().write(true).open(path).unwrap());

        let (received, complete) = go_on(paused).await;
        assert!(!complete, "the stream ended as if nothing had happened");
        assert!(old.starts_with(&received), "bytes of two films");
    }
}

#[tokio::test]
async fn a_player_that_vanishes_leaves_no_file_open() {
    let media = Media::new();
    let path = media.add(FILM, pattern(64 * MIB));
    let server = media.serve().await;

    let mut connection = server.connect().await;
    let response = send(&mut connection, Method::GET, &link_path(FILM), &[]).await;
    let mut body = response.into_body();
    body.frame().await.unwrap().unwrap();
    assert!(is_open(&path), "the stream's file isn't seen as open");

    drop((body, connection));
    let closed = async {
        while is_open(&path) {
            sleep(Duration::from_millis(100)).await;
        }
    };
    let closed = timeout(Duration::from_secs(10), closed).await;
    assert!(closed.is_ok(), "the file is still open");
}

/// Whether this process, which the server runs in, has the file open.
fn is_open(path: &Path) -> bool {
    let path = path.canonicalize().unwrap();
    if cfg!(target_os = "linux") {
        std::fs::read_dir("/proc/self/fd")
            .unwrap()
            .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok())
            .any(|target| target == path)
    } else {
        let output = std::process::Command::new("lsof")
            .args(["-t", "--"])
            .arg(&path)
            .output()
            .unwrap();
        !output.stdout.is_empty()
    }
}
