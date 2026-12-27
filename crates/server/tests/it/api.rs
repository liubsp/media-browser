//! What the pages ask for, over HTTP.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use axum::http::{Method, StatusCode};
use media_browser_api::*;
use media_browser_server::library::Options;
use tokio::join;
use tokio::time::timeout;

use crate::probing::stand_in;
use crate::shelf::{Shelf, at, quick};
use crate::site::{Site, no_pictures, titles};
use crate::support::{collect, send};
use crate::waiting::{Freed, Silence, counting, soon};

const FILM: &str = "Media/Films/Alien (1979).mkv";
const UNKNOWN: &str = "Media/07.mp4";
const EPISODES: [&str; 3] = [
    "Media/Dark/Season 1/Dark S01E01 - Secrets.mkv",
    "Media/Dark/Season 1/Dark S01E02.mkv",
    "Media/Dark/Season 2/Dark S02E01.mkv",
];

fn shelf() -> Shelf {
    let shelf = Shelf::new(&["Media", "More"]);
    shelf.video(FILM, 117);
    shelf.video(UNKNOWN, 12);
    for path in EPISODES {
        shelf.video(path, 50);
    }
    shelf.video("Media/Films/Alien (1979)-trailer.mkv", 2);
    shelf
}

#[tokio::test]
async fn every_page_tells_what_there_is_and_every_video_its_permanent_link() {
    let shelf = shelf();
    let site = Site::plain(&shelf).await;
    let films = site.shows("/api/films", &["07", "Alien"]).await;
    assert_eq!(
        films.iter().map(|film| film.kind).collect::<Vec<_>>(),
        [TileKind::Video, TileKind::Film]
    );
    assert_eq!(
        (films[1].year, films[1].duration_seconds),
        (Some(1979), Some(117 * 60))
    );

    let is_whole = |series: &Series| series.seasons.iter().map(|s| s.episodes.len()).eq([2, 1]);
    let tiles = site.shows("/api/series", &["Dark"]).await;
    let series: Series = site
        .until(&format!("/api/series/{}", tiles[0].id), is_whole)
        .await;
    let first = &series.seasons[0].episodes[0];
    assert_eq!(first.title.as_deref(), Some("Secrets"));
    assert_eq!(
        (&first.place.series_id, first.place.season),
        (&series.id, 1)
    );

    // Each kind of page gives the link the library gives, and nothing makes another.
    for (path, kind, mime) in [
        (FILM, "film", "video/x-matroska"),
        (UNKNOWN, "video", "video/mp4"),
        (EPISODES[0], "episode", "video/x-matroska"),
        (EPISODES[2], "episode", "video/x-matroska"),
    ] {
        let id = site.file(path).await.unwrap().id;
        let item: serde_json::Value = site.json(&format!("/api/items/{id}")).await;
        assert_eq!(
            (item["kind"].as_str(), item["mime"].as_str()),
            (Some(kind), Some(mime))
        );
        assert_eq!(item["url"], shelf.link(&site.library, path));
        assert_eq!(item["folder"], path.rsplit_once('/').unwrap().0);
        let link = item["url"].as_str().unwrap();
        let reply = site
            .server
            .get(link.strip_prefix("https://media.example").unwrap(), &[])
            .await;
        assert_eq!(
            (reply.status, reply.header("content-type")),
            (StatusCode::OK, mime)
        );
    }
    let urls = series.seasons.iter().flat_map(|season| &season.episodes);
    let urls: Vec<&str> = urls.map(|episode| &*episode.file.url).collect();
    assert_eq!(urls, EPISODES.map(|path| shelf.link(&site.library, path)));

    let home = site.home().await;
    assert_eq!((&home.films, &home.series), (&films, &tiles));

    // An episode without a title says so, and its file's name isn't given out as one.
    let second = &series.seasons[0].episodes[1];
    assert_eq!(second.title, None);
    let ids = [&first.file.id, &second.file.id, &films[0].id].map(String::as_str);
    let tiles: Vec<Tile> = site
        .json(&format!("/api/tiles?ids={}", ids.join(",")))
        .await;
    let titles_told: Vec<_> = tiles.iter().map(|tile| tile.title.as_deref()).collect();
    assert_eq!(titles_told, [Some("Secrets"), None, Some("07")]);

    let found: Found = site.json("/api/search?q=secret").await;
    assert_eq!(
        (found.films.len(), titles(&found.episodes)),
        (0, vec!["Secrets".to_owned()])
    );
}

#[tokio::test]
async fn the_newest_come_first() {
    let shelf = Shelf::new(&["Media"]);
    let day = Duration::from_secs(24 * 60 * 60);
    let add = |path: &str, days: u32| {
        shelf.video(path, 50);
        shelf.set_modified(path, SystemTime::now() - days * day);
    };
    add("Media/Brazil (1985).mkv", 9);
    add("Media/Contact (1997).mkv", 5);
    add("Media/Dark/Dark S01E01.mkv", 5);
    // A series is as new as its newest episode.
    add("Media/Severance/Severance S01E01.mkv", 9);
    add("Media/Severance/Severance S01E02.mkv", 3);
    // Here a file shows only once it stayed the same for a while, which is after the first look.
    let settling = Options {
        settle: Duration::from_millis(300),
        ..shelf.lengths()
    };
    let site = Site::open(&shelf, settling, no_pictures()).await;
    let shows = async |site: &Site, films: &[&str]| {
        let is_so = |home: &Home| {
            titles(&home.films) == films && titles(&home.series) == ["Severance", "Dark"]
        };
        site.until("/api/home", is_so).await;
        assert_eq!(titles(&site.json::<Vec<Tile>>("/api/films").await), films);
        let series: Vec<Tile> = site.json("/api/series").await;
        assert_eq!(titles(&series), ["Severance", "Dark"]);
    };
    shows(&site, &["Contact", "Brazil"]).await;
    site.close().await;

    // From now on it counts when a film came, not how old its file is.
    // Of those that came together the newer file is first. So here one look finds and shows both.
    let at_once = || Options {
        settle: Duration::ZERO,
        ..shelf.lengths()
    };
    let site = Site::open(&shelf, at_once(), no_pictures()).await;
    add("Elsewhere/Solaris (1972).mkv", 20);
    add("Elsewhere/Tremors (1990).mkv", 15);
    shelf.rename("Elsewhere", "Media/New");
    site.library.rescan().await;
    let sorted = ["Tremors", "Solaris", "Contact", "Brazil"];
    shows(&site, &sorted).await;
    site.close().await;
    let site = Site::open(&shelf, at_once(), no_pictures()).await;
    shows(&site, &sorted).await;
}

#[tokio::test]
async fn folders_are_shown_as_they_lie_on_the_disk() {
    let shelf = shelf();
    let site = Site::plain(&shelf).await;
    site.shows("/api/films", &["07", "Alien"]).await;
    let entries = |folder: &Folder| -> Vec<(String, usize)> {
        folder
            .folders
            .iter()
            .map(|folder| (folder.name.clone(), folder.entries))
            .collect()
    };
    let roots: Folder = site.json("/api/folders").await;
    assert_eq!(
        entries(&roots),
        [("Media".to_owned(), 3), ("More".to_owned(), 0)]
    );
    let media: Folder = site.json("/api/folders?path=Media").await;
    assert_eq!(
        entries(&media),
        [("Dark".to_owned(), 2), ("Films".to_owned(), 2)]
    );
    assert_eq!(media.videos[0].name, "07.mp4");
    let films: Folder = site
        .json(&format!("/api/folders?path={}", media.folders[1].path))
        .await;
    let kinds: Vec<_> = films.videos.iter().map(|video| video.kind).collect();
    assert_eq!(
        kinds,
        [TileKind::Video, TileKind::Film],
        "the trailer comes first"
    );
    for path in ["Nowhere", "Media/Nothing", "Media/../data"] {
        let reply = site
            .server
            .get(&format!("/api/folders?path={path}"), &[])
            .await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn tiles_come_in_the_order_asked_for_without_those_that_are_gone() {
    let shelf = shelf();
    let site = Site::plain(&shelf).await;
    let films = site.shows("/api/films", &["07", "Alien"]).await;
    let series = site.shows("/api/series", &["Dark"]).await;
    let (film, video, series) = (&films[1].id, &films[0].id, &series[0].id);
    let gone = "0123456789abcdef";
    let path = format!("/api/tiles?ids={video},{gone},{series},nonsense,{film},{video}");
    assert_eq!(site.titles(&path).await, ["07", "Dark", "Alien"]);
    let many = [gone].repeat(MOST_TILES).join(",");
    assert!(
        site.titles(&format!("/api/tiles?ids={many},{film}"))
            .await
            .is_empty()
    );
    for path in ["/api/items/", "/api/series/"] {
        for id in [gone, "nonsense"] {
            let reply = site.server.get(&format!("{path}{id}"), &[]).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}{id}");
        }
    }
}

#[tokio::test]
async fn a_video_tells_its_tracks_and_what_is_special_about_its_picture() {
    let shelf = Shelf::new(&["Media"]);
    shelf.add(FILM);
    let told = r#"echo '{"streams": [
        {"codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 1600, "color_transfer": "smpte2084"},
        {"codec_type": "audio", "codec_name": "eac3", "channels": 6, "tags": {"language": "ger"}},
        {"codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "eng", "title": "Signs"}}],
        "format": {"duration": "7020.5"}}'"#;
    let options = Options {
        ffprobe: stand_in(&shelf, told),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let tile = site.shows("/api/films", &["Alien"]).await.remove(0);
    assert_eq!(tile.badges, ["4K", "HDR"]);
    let Item::Film(film) = site.item(FILM).await else {
        panic!("it is no film");
    };
    let file = film.file;
    assert_eq!(
        (file.width, file.height, file.hdr.as_deref()),
        (Some(3840), Some(1600), Some("HDR10"))
    );
    assert_eq!(
        (file.audio[0].language.as_deref(), file.audio[0].channels),
        (Some("ger"), Some(6))
    );
    assert_eq!(file.subtitles[0].title.as_deref(), Some("Signs"));
}

#[tokio::test]
async fn a_refresh_tells_what_came_and_went() {
    let shelf = shelf();
    let options = Options {
        // Nobody but the test asks for a look.
        gather: Duration::from_secs(60),
        ..shelf.lengths()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    shelf.remove(UNKNOWN);
    shelf.rename(FILM, "More/Alien.mkv");
    shelf.video("More/Brazil.1985.mkv", 130);
    shelf.video("More/Unfinished.mkv", 1);
    shelf.write("More/Unfinished.mkv", "not yet");
    let reply = site.server.post("/api/refresh").await;
    let refreshed: Refreshed = serde_json::from_slice(&reply.body).unwrap();
    // One that moved is neither, and one that can't be read yet is there.
    assert_eq!(
        refreshed,
        Refreshed {
            added: 2,
            gone: 1,
            silent: vec![]
        }
    );
    let none = site.server.post("/api/refresh").await;
    assert_eq!(none.body, br#"{"added":0,"gone":0,"silent":[]}"#);
}

#[tokio::test]
async fn a_refresh_ends_while_a_share_hangs_and_all_who_ask_share_it() {
    let shelf = shelf();
    shelf.video("More/Brazil.1985.mkv", 130);
    let silence = Silence::default();
    let _freed = Freed(silence.clone());
    let site = Site::open(&shelf, silence.options(&shelf.path("More")), no_pictures()).await;
    silence.begin();
    shelf.video("Media/Dune (2021).mkv", 155);
    let ask = || site.server.post("/api/refresh");
    let page = async {
        soon(|| silence.waiting() > 0).await;
        // No page waits for the disk.
        for path in [
            "/api/home",
            "/api/films",
            "/api/folders?path=More",
            "/api/search?q=brazil",
        ] {
            assert_eq!(site.server.get(path, &[]).await.status, StatusCode::OK);
        }
        ask().await
    };
    let (first, second, third) = join!(ask(), ask(), page);
    let refreshed: Refreshed = serde_json::from_slice(&first.body).unwrap();
    assert_eq!(refreshed.silent, ["More"]);
    assert_eq!(refreshed.gone, 0);
    assert_eq!([&second.body, &third.body], [&first.body; 2]);
    assert!(at(&site.library, "More/Brazil.1985.mkv").is_some());
}

/// By it the web program tells the server's answers from those of a proxy or of another program.
#[tokio::test]
async fn every_answer_names_the_version_of_the_interface() {
    let shelf = shelf();
    let site = Site::plain(&shelf).await;
    let film = site.file(FILM).await.unwrap().id;
    let question = format!("/api/removals?item={film}");
    for (method, path, status) in [
        (Method::GET, "/api/home", 200),
        (Method::GET, "/api/items/none", 404),
        (Method::GET, "/api/series/", 404),
        (Method::GET, "/api/art/none/wide", 404),
        (Method::GET, "/api/removals?series=1&season=x", 400),
        (Method::GET, "/api/no/such/address", 404),
        (Method::GET, "/api/", 404),
        (Method::GET, "/api/home/%ff", 404),
        (Method::GET, "/api/items/%ff", 400),
        (Method::POST, "/api/home", 405),
        (Method::POST, "/api/refresh", 200),
        (Method::DELETE, &question.replace('?', "/none?"), 409),
        (Method::DELETE, "/api/no/such/address", 404),
        (Method::GET, &question, 200),
    ] {
        let mut connection = site.server.connect().await;
        let reply = collect(send(&mut connection, method.clone(), path, &[]).await).await;
        assert_eq!(
            (reply.status.as_u16(), reply.header(API_HEADER)),
            (status, API_VERSION),
            "{method} {path}"
        );
    }
    // Nothing else is part of it.
    for path in ["/health", "/media/none/none.mkv", "/"] {
        assert_eq!(site.server.get(path, &[]).await.header(API_HEADER), "");
    }
}

#[tokio::test]
async fn opening_a_page_asks_for_a_look_at_the_disks() {
    let shelf = Shelf::new(&["Media"]);
    let looks = Arc::new(AtomicUsize::new(0));
    let looked = || looks.load(Ordering::Relaxed);
    let options = Options {
        between_visits: Duration::ZERO,
        ..counting(&shelf, &looks)
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    for path in [
        "/api/home",
        "/api/films",
        "/api/series",
        "/api/folders",
        "/api/search?q=a",
    ] {
        let before = looked();
        let opened = timeout(Duration::from_secs(5), async {
            // The disk rests a little after the last look.
            while looked() == before {
                site.server.get(path, &[]).await;
            }
        });
        opened.await.expect(path);
        // The look is over, or the next page would join it.
        site.library.rescan().await;
    }
}
