//! Videos that go through the web program, for players that don't reach the server.

use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::Request;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use media_browser_web::relay::Relay;
use reqwest::{Client, Method, StatusCode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::{sleep, timeout};

use crate::site::{Browser, MAC, TV, pages_over, pages_with};
use crate::stand_in::StandIn;
use crate::stand_in::library::Library;

const PAGES: &str = "http://192.168.1.20:8080";
const FILM: &str = "/media/3/A%20film;%20100%25%20(1).mkv";
const LIMIT: Duration = Duration::from_secs(20);

/// Serves the stand-in's answers for the pages, and `answer` for everything else.
async fn server_with<F>(answer: impl Fn(Request) -> F + Clone + Send + Sync + 'static) -> String
where
    F: Future<Output = Response> + Send + 'static,
{
    let router: Router = StandIn::new(Library::new(5)).router().fallback(answer);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{address}")
}

#[tokio::test]
async fn the_players_link_names_the_pages_only_where_they_pass_the_videos_on() {
    let server = server_with(async |_| "the film".into_response()).await;
    let passing = pages_with(&server, Some(PAGES)).await;
    let link = Browser::new(&passing, TV).play("3").await;
    let intent = format!("intent://192.168.1.20:8080{FILM}#Intent;scheme=http;");
    assert!(link.starts_with(&intent), "{link}");
    let playlist = Browser::new(&passing, MAC).open("/play/3.xspf").await.body;
    assert!(playlist.contains(&format!("{PAGES}{FILM}")), "{playlist}");

    let other = pages_over(&server).await;
    let link = Browser::new(&other, TV).play("3").await;
    let intent = format!("intent://films.example{FILM}#Intent;scheme=https;");
    assert!(link.starts_with(&intent), "{link}");
    let film = reqwest::get(format!("{other}{FILM}")).await.unwrap();
    assert_eq!(film.status(), StatusCode::NOT_FOUND);
}

#[test]
fn the_link_keeps_all_but_the_address() {
    let relay = Relay::at(&format!("{PAGES}/").parse().unwrap());
    // The server's own address may hold the same word, and the file's name something like it.
    let link = relay.link("https://nas.example/media/media/0a1b/media%2F%C3%84rger.mkv");
    assert_eq!(link, format!("{PAGES}/media/0a1b/media%2F%C3%84rger.mkv"));
}

#[tokio::test]
async fn a_player_gets_what_the_server_answers() {
    // Says what it was asked, too.
    let server = server_with(async |request: Request| {
        let said = |name| {
            let value = request.headers().get(name);
            value.map_or("-", |value| value.to_str().unwrap())
        };
        let asked = [
            &request.uri().to_string(),
            said("range"),
            said("if-range"),
            said("accept-encoding"),
        ]
        .join(" ");
        let (status, range) = match said("range") {
            "bytes=2-5" => (StatusCode::PARTIAL_CONTENT, "bytes 2-5/10"),
            "bytes=99-" => (StatusCode::RANGE_NOT_SATISFIABLE, "bytes */10"),
            _ => (StatusCode::OK, "-"),
        };
        let headers = [
            ("content-type", "video/x-matroska"),
            ("content-range", range),
            ("accept-ranges", "bytes"),
            ("etag", "\"1\""),
        ];
        (status, headers, asked).into_response()
    })
    .await;
    let film = format!("{}{FILM}", pages_with(&server, Some(PAGES)).await);
    for (range, status) in [
        ("bytes=2-5", StatusCode::PARTIAL_CONTENT),
        ("bytes=99-", StatusCode::RANGE_NOT_SATISFIABLE),
        ("bytes=0-", StatusCode::OK),
    ] {
        for method in [Method::GET, Method::HEAD] {
            let ask = |url: String| {
                let request = Client::new().request(method.clone(), url);
                request.header("range", range).header("if-range", "\"1\"")
            };
            let passed = ask(film.clone()).send().await.unwrap();
            let own = ask(format!("{server}{FILM}")).header("accept-encoding", "identity");
            let own = own.send().await.unwrap();
            assert_eq!(passed.status(), status);
            for name in [
                "content-type",
                "content-length",
                "content-range",
                "accept-ranges",
                "etag",
            ] {
                assert!(own.headers().contains_key(name), "{name}");
                assert_eq!(passed.headers().get(name), own.headers().get(name));
            }
            assert_eq!(passed.text().await.unwrap(), own.text().await.unwrap());
        }
    }
}

#[tokio::test]
async fn nothing_but_videos_is_passed_on() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let server = server_with(move |request: Request| {
        noted.lock().unwrap().push(request.uri().to_string());
        async { "passed on".into_response() }
    })
    .await;
    let pages = pages_with(&server, Some(PAGES)).await;
    let address = pages.strip_prefix("http://").unwrap();
    for path in [
        "/media/3/../../api/films",
        "/media/3/%2e%2e/%2E./secret",
        "/media/3/..",
        "/media/../secret",
        "/media/%2e%2e/secret",
        "/media/3/..\\..\\secret",
        "/media//secret",
        "/media/3",
        "/media/",
    ] {
        // By hand, for a client would tidy the path up.
        let mut stream = TcpStream::connect(address).await.unwrap();
        let request =
            format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        let read = timeout(LIMIT, stream.read_to_end(&mut answer)).await;
        read.expect("an answer comes").unwrap();
        let answer = String::from_utf8_lossy(&answer);
        let is_refused = ["400", "404"].contains(&&answer[9..12]);
        assert!(is_refused, "{path}: {answer}");
    }
    let changed = Client::new().post(format!("{pages}{FILM}"));
    let changed = changed.header("origin", &pages).send().await.unwrap();
    assert!(changed.status().is_client_error());
    assert_eq!(*asked.lock().unwrap(), Vec::<String>::new());
}

/// A film of 100 GB must neither gather here while the player pauses, nor be read on once the player is gone.
#[tokio::test]
async fn the_server_is_read_only_as_fast_and_as_long_as_the_player_reads() {
    const PIECE: usize = 64 * 1024;
    let sent = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&sent);
    let server = server_with(move |_| {
        let counted = Arc::clone(&counted);
        async move {
            let pieces = std::iter::repeat_with(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                Ok::<_, Infallible>(Bytes::from_static(&[7; PIECE]))
            });
            Body::from_stream(futures_util::stream::iter(pieces)).into_response()
        }
    })
    .await;
    let film = format!("{}{FILM}", pages_with(&server, Some(PAGES)).await);
    // The server holds one more for every film it sends.
    let holders = Arc::strong_count(&sent);
    let mut player = reqwest::get(film).await.unwrap();
    player.chunk().await.unwrap().unwrap();
    let count = || sent.load(Ordering::Relaxed);
    let settled = async {
        let mut before = 0;
        while before != count() {
            before = count();
            sleep(Duration::from_millis(500)).await;
        }
    };
    timeout(LIMIT, settled).await.expect("it pauses, too");
    // What fits into the buffers of the connections.
    let ahead = count();
    assert!(ahead * PIECE < 64 << 20, "{ahead} pieces");
    let mut taken = 0;
    while taken < 2 * ahead * PIECE {
        taken += player.chunk().await.unwrap().unwrap().len();
    }
    assert!(count() > ahead && Arc::strong_count(&sent) > holders);
    drop(player);
    let is_let_go = async {
        while Arc::strong_count(&sent) > holders {
            sleep(Duration::from_millis(20)).await;
        }
    };
    timeout(LIMIT, is_let_go)
        .await
        .expect("the server is let go");
}

/// A player that took the part for the whole film would begin it anew the next time.
#[tokio::test]
async fn a_film_that_breaks_off_does_not_look_finished() {
    let server = server_with(async |_| {
        let pieces = [
            Ok(Bytes::from_static(&[7; 1000])),
            Err(std::io::Error::other("the disk is gone")),
        ];
        // The first one is on its way before the second is due.
        let sent = futures_util::stream::iter(pieces).then(|piece| async {
            sleep(Duration::from_millis(100)).await;
            piece
        });
        let body = Body::from_stream(sent);
        ([("content-length", "5000")], body).into_response()
    })
    .await;
    let pages = pages_with(&server, Some(PAGES)).await;
    let film = reqwest::get(format!("{pages}{FILM}")).await.unwrap();
    assert_eq!(film.content_length(), Some(5000));
    assert!(film.bytes().await.is_err());
}

#[tokio::test]
async fn a_player_is_told_to_come_back_while_the_server_is_away() {
    // Nobody listens on port 1.
    let pages = pages_with("http://127.0.0.1:1", Some(PAGES)).await;
    let film = reqwest::get(format!("{pages}{FILM}")).await.unwrap();
    assert_eq!(film.status(), StatusCode::SERVICE_UNAVAILABLE);
}
