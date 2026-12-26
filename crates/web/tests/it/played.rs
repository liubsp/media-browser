use media_browser_api::MOST_TILES;
use reqwest::StatusCode;
use reqwest::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION, SET_COOKIE};

use crate::site::{IPHONE, MAC, PHONE, Site, TV, pages_over};
use crate::stand_in::library::file;

#[tokio::test]
async fn what_was_played_last_comes_first_on_this_device_alone() {
    let site = Site::new().await;
    let (tv, phone) = (site.browser(TV), site.browser(PHONE));
    assert!(!tv.open("/").await.body.contains("Recently played"));
    // Of a series only the episode played last stands there.
    for id in ["3", "e24", "e25", "4", "3"] {
        tv.play(id).await;
    }
    phone.play("9").await;
    assert_eq!(
        tv.open("/").await.links_in("played"),
        ["/film/3", "/film/4", "/episode/e25"]
    );
    assert_eq!(phone.open("/").await.links_in("played"), ["/film/9"]);

    // A series goes on where one stopped.
    tv.play("e31").await;
    let series = tv.open("/series/s1").await;
    let start = series.body.split("data-start").next().unwrap();
    assert!(
        start
            .rsplit("<a ")
            .next()
            .unwrap()
            .contains("href=\"/episode/e31\"")
    );
    // On another device it begins with the first episode.
    let series = phone.open("/series/s1").await;
    let start = series.body.split("data-start").next().unwrap();
    assert!(
        start
            .rsplit("<a ")
            .next()
            .unwrap()
            .contains("href=\"/episode/e11\"")
    );

    // What is gone is left out, and so is nothing else.
    site.server.library(|library| library.take("4"));
    assert_eq!(
        tv.open("/").await.links_in("played"),
        ["/episode/e31", "/film/3"]
    );
}

#[tokio::test]
async fn the_list_lasts_a_browser_s_longest_time_and_holds_forty() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    for id in 0..MOST_TILES + 5 {
        tv.play(&id.to_string()).await;
    }
    let played = tv.open("/").await.links_in("played");
    assert_eq!((played.len(), &*played[0]), (MOST_TILES, "/film/44"));
    // Without the script the browser is led to the player, and the list is kept just the same.
    let answer = tv.open("/play/7").await;
    assert_eq!(answer.status, StatusCode::SEE_OTHER);
    let cookie = answer.header(SET_COOKIE);
    for part in ["HttpOnly", "SameSite=Lax", "Path=/", "Max-Age=34560000"] {
        assert!(cookie.contains(part), "{cookie}");
    }
    // The pages may come over plain HTTP.
    assert!(!cookie.contains("Secure"));
    assert_eq!(tv.open("/").await.links_in("played")[0], "/film/7");
}

#[tokio::test]
async fn a_long_series_leaves_the_films_in_the_list() {
    let site = Site::new().await;
    site.server.library(|library| {
        let episodes = &mut library.series[0].seasons[1].episodes;
        for number in 9..=60 {
            let mut episode = episodes[0].clone();
            episode.file.id = format!("e2x{number}");
            episode.place.episodes = vec![number];
            episodes.push(episode);
        }
    });
    let tv = site.browser(TV);
    tv.play("3").await;
    tv.play("4").await;
    for number in 9..=60 {
        tv.play(&format!("e2x{number}")).await;
    }
    assert_eq!(
        tv.open("/").await.links_in("played"),
        ["/episode/e2x60", "/film/4", "/film/3"]
    );
    let start = async || {
        let series = tv.open("/series/s1").await.body;
        let before = series.split_once("data-start=\"last\"").unwrap().0;
        let link = before.rsplit_once("href=\"").unwrap().1;
        link.split('"').next().unwrap().to_owned()
    };
    assert_eq!(start().await, "/episode/e2x60");
    // When the last one is deleted, the one before is.
    site.server.library(|library| library.take("e2x60"));
    assert_eq!(start().await, "/episode/e2x59");
}

#[tokio::test]
async fn a_broken_cookie_breaks_no_page() {
    let site = Site::new().await;
    for broken in [
        "",
        "...",
        "%",
        "\"",
        "../../about.3",
        "3,4",
        "none.3.3.\u{e9}",
        "3; played=4",
        "a&ids=5",
        "3-.4-s1-s1.-.-5.e25-s1",
        &"9".repeat(4000),
        &"3.".repeat(1500),
    ] {
        let tv = site.browser(TV);
        for cookie in ["played", "player", "touch", "asked-again"] {
            tv.cookies
                .borrow_mut()
                .insert(cookie.to_owned(), broken.to_owned());
        }
        for path in ["/", "/series/s1", "/more", "/delete?item=0", "/film/0"] {
            assert_eq!(
                tv.open(path).await.status,
                StatusCode::OK,
                "{path} with {broken:.50}"
            );
        }
        // The list begins anew, whatever was in it.
        tv.cookies.borrow_mut().retain(|name, _| name == "played");
        tv.play("5").await;
        assert_eq!(
            tv.open("/").await.links_in("played")[0],
            "/film/5",
            "with {broken:.50}"
        );
    }
}

/// Players remember by a video's link where it stopped.
#[tokio::test]
async fn a_video_keeps_its_link_on_every_web_program_and_under_every_name() {
    let site = Site::new().await;
    let other = pages_over(&format!("http://{}", site.server.start().await)).await;
    let url = site
        .server
        .library(|library| file(&library.item("3").unwrap()).url.clone());
    assert!(
        url.contains("%25") && url.contains(';'),
        "a link that shows every change: {url}"
    );
    let links = async |agent| {
        let here = site.browser(agent).play("3").await;
        assert_eq!(
            crate::site::Browser::new(&other, agent).play("3").await,
            here
        );
        here
    };
    let without_title = |link: String| link.split("S.title=").next().unwrap().to_owned();
    let (tv, iphone) = (links(TV).await, links(IPHONE).await);
    assert!(tv.contains(url.strip_prefix("https://").unwrap()));
    let wrapped = iphone
        .strip_prefix("vlc-x-callback://x-callback-url/stream?url=")
        .unwrap();
    let wrapped = percent_encoding::percent_decode_str(wrapped)
        .decode_utf8()
        .unwrap();
    assert_eq!(wrapped, url);

    site.server.library(|library| {
        let film = library.film("3");
        (film.title, film.file.name) = ("Another Name".to_owned(), "Another Name.mkv".to_owned());
    });
    let after = links(TV).await;
    assert!(after.contains("S.title=Another%20Name;end"));
    assert_eq!(without_title(after), without_title(tv));
    assert_eq!(links(IPHONE).await, iphone);
}

#[tokio::test]
async fn a_tablet_that_calls_itself_a_computer_gets_a_tablet_s_link() {
    let site = Site::new().await;
    let ipad = site.browser(MAC);
    ipad.cookies
        .borrow_mut()
        .insert("touch".to_owned(), "1".to_owned());
    assert!(ipad.play("0").await.starts_with("vlc-x-callback:"));
}

/// VLC on a computer opens the video from a file the browser saves. The addresses hold what a file's name may leave in one.
#[tokio::test]
async fn a_computer_gets_a_playlist_with_the_link_as_it_is() {
    let site = Site::new().await;
    let mac = site.browser(MAC);
    for (name, title) in [
        (
            "Tom%20&%20Jerry%20+%20[1992];%20100%25%20%231%3F.mkv",
            "Tom & Jerry + [1992]; 100% #1?",
        ),
        ("%E9%9B%AA%E3%81%AE%E7%81%AF%E5%8F%B0.mkv", "雪の灯台"),
        (
            "%F0%9F%8E%AC%20'It's'%20%22x%22%20&amp;%20%3Cb%3E.mkv",
            "🎬 'It's' \"x\" &amp; <b>",
        ),
        ("a%2Fb.mkv", "AC/DC ]]> <title>"),
    ] {
        let url = format!("https://films.example/media/3/{name}");
        site.server.library(|library| {
            let film = library.film("3");
            (film.title, film.file.url) = (title.to_owned(), url.clone());
        });
        let link = mac.play("3").await;
        let answer = mac.open(&link).await;
        assert_eq!(answer.status, StatusCode::OK);
        assert_eq!(answer.header(CONTENT_TYPE), "application/xspf+xml");
        assert_eq!(answer.header(CACHE_CONTROL), "no-store");
        let playlist = roxmltree::Document::parse(&answer.body).unwrap();
        let texts = |tag| {
            let found = playlist
                .descendants()
                .filter(|node| node.has_tag_name(("http://xspf.org/ns/0/", tag)));
            found
                .map(|node| node.text().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(texts("location"), [url]);
        assert_eq!(texts("title"), [title]);
        let name = answer.header(CONTENT_DISPOSITION);
        let name = name.strip_prefix("attachment; filename*=UTF-8''").unwrap();
        assert!(
            name.is_ascii() && !name.contains([' ', ';', '"', '/']),
            "{name}"
        );
        let name = percent_encoding::percent_decode_str(name)
            .decode_utf8()
            .unwrap();
        assert_eq!(name, format!("{title}.xspf"));
    }
    assert_eq!(mac.open("/").await.links_in("played"), ["/film/3"]);

    // Without the script the browser is led there.
    let answer = mac.open("/play/4").await;
    assert_eq!(
        (answer.status, answer.header(LOCATION)),
        (StatusCode::SEE_OTHER, "/play/4.xspf")
    );
    for gone in ["/play/none.xspf", "/play/.xspf"] {
        assert_eq!(mac.open(gone).await.status, StatusCode::NOT_FOUND, "{gone}");
    }
}

#[tokio::test]
async fn a_computer_s_page_tells_what_play_does_there() {
    let site = Site::new().await;
    let says = async |agent| site.browser(agent).open("/film/0").await.body;
    let mac = says(MAC).await;
    assert!(mac.contains("VLC must be installed") && mac.contains("starts from the beginning"));
    let linux = says("Mozilla/5.0 (X11; Linux x86_64)").await;
    assert!(
        linux.contains("VLC must be installed") && !linux.contains("starts from the beginning")
    );
    for agent in [TV, PHONE, IPHONE] {
        assert!(!says(agent).await.contains("VLC must be installed"));
    }
}
