use std::collections::BTreeSet;

use media_browser_api::Item;
use reqwest::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, HeaderMap, IF_NONE_MATCH,
    ORIGIN,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::site::{MAC, PHONE, Site, TV};
use crate::stand_in::StandIn;
use crate::stand_in::library::{Library, UNREAD};

#[tokio::test]
async fn every_page_opens_and_leads_nowhere_else() {
    let site = Site::with(Library::new(130)).await;
    let pages = site.browser(TV).all_pages().await;
    for begins in [
        "/films",
        "/film/",
        "/series",
        "/series/s1",
        "/series/s1/delete",
        "/episode/e25",
        "/video/v7",
        "/folders",
        "/folders/films/",
        "/search",
        "/settings",
        "/delete?item=0",
        "/delete?series=s1",
        "/delete?series=s1&season=2",
        "/style.css",
        "/focus.js",
        "/library.js",
        "/question.js",
        "/open.js",
        "/icon.png",
        "/manifest.webmanifest",
    ] {
        assert!(
            pages.keys().any(|path| path.starts_with(begins)),
            "nothing leads to {begins}"
        );
    }
    for (path, page) in &pages {
        assert_eq!(page.status, StatusCode::OK, "{path}");
        assert_eq!(page.header("x-media-browser"), "1", "{path}");
        let policy = page.header(CONTENT_SECURITY_POLICY);
        assert!(
            policy.contains("default-src 'self'") && !policy.contains("http"),
            "{policy}"
        );
        if !page.header(CONTENT_TYPE).starts_with("text/html") {
            continue;
        }
        let links = ["href", "src", "action", "srcset"]
            .iter()
            .flat_map(|name| page.all(name));
        for link in links.filter(|link| *link != "mediabrowser:change-address") {
            assert!(
                link.starts_with('/') && !link.starts_with("//") || link.starts_with('#'),
                "{link} on {path}"
            );
            assert!(
                !link.starts_with("/api") && !link.starts_with("/media"),
                "{link} on {path}"
            );
        }
        assert!(
            !page.body.contains("films.example"),
            "{path} tells of the server"
        );
        // The script finds places again by their ids, and tiles by their links.
        let ids = page.all("id");
        assert_eq!(
            ids.len(),
            ids.iter().collect::<BTreeSet<_>>().len(),
            "{path}: {ids:?}"
        );
    }
}

#[tokio::test]
async fn long_grids_come_in_parts_of_120() {
    let site = Site::with(Library::new(301)).await;
    let page = site.browser(MAC).open("/films").await;
    let parts = page.main().split("<div class=\"part\">").skip(1);
    let sizes: Vec<_> = parts
        .map(|part| part.matches("class=\"tile-art").count())
        .collect();
    assert_eq!(sizes, [120, 120, 61]);
}

#[tokio::test]
async fn the_letters_lead_to_the_first_title_with_each() {
    let mut library = Library::new(200);
    // The server sorts it among the signs, far from the letter A.
    library.film("3").title = "'Allo in the Attic".to_owned();
    library.films.sort_by_key(|item| match item {
        Item::Film(film) => film.title.clone(),
        _ => String::new(),
    });
    let site = Site::with(library).await;
    let page = site.browser(TV).open("/films").await;
    let (grid, letters) = page.main().split_once("class=\"letters\"").unwrap();
    assert!(letters.contains(">#<") && letters.contains(">A<") && letters.contains(">雪<"));
    let begins = |title: String, sign: &str| match sign {
        "#" => !title.starts_with(char::is_alphabetic),
        sign => title.starts_with(sign),
    };
    for link in letters.split("href=\"#").skip(1) {
        let (anchor, after) = link.split_once('"').unwrap();
        let sign = after.split(['>', '<']).nth(1).unwrap();
        let (before, tile) = grid.split_once(&format!("id=\"{anchor}\"")).unwrap();
        let title = |tile: &str| {
            let (_, title) = tile
                .split_once("class=\"tile-title\" dir=\"auto\">")
                .unwrap();
            title.split('<').next().unwrap().to_owned()
        };
        assert!(begins(title(tile), sign), "{sign} leads to {}", title(tile));
        if let Some((_, previous)) = before
            .rsplit_once("<a ")
            .and_then(|(before, _)| before.rsplit_once("<a "))
        {
            assert!(!begins(title(previous), sign), "{sign} isn't the first");
        }
    }
    // A short grid is quicker to walk through.
    let short = Site::with(Library::new(12)).await;
    assert!(
        !short
            .browser(TV)
            .open("/films")
            .await
            .body
            .contains("class=\"letters\"")
    );
}

#[tokio::test]
async fn an_empty_library_says_so_everywhere_without_a_button() {
    let site = Site::with(Library::empty()).await;
    let tv = site.browser(TV);
    for path in ["/", "/films", "/series"] {
        let page = tv.open(path).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(
            page.main().contains("appear here by themselves") && !page.main().contains("<button"),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_page_the_browser_has_is_not_sent_again_until_it_changes() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    for path in [
        "/",
        "/films",
        "/folders",
        "/search?q=light",
        "/series/s1",
        "/film/0",
    ] {
        let page = tv.open(path).await;
        assert!(page.header(CACHE_CONTROL).contains("no-cache"), "{path}");
        assert_eq!(
            tv.open(path).await.body,
            page.body,
            "{path} differs each time"
        );
        let known = || HeaderMap::from_iter([(IF_NONE_MATCH, page.headers[ETAG].clone())]);
        let again = tv.send(Method::GET, path, known(), String::new()).await;
        assert_eq!(
            (again.status, again.body.len()),
            (StatusCode::NOT_MODIFIED, 0),
            "{path}"
        );
        assert_eq!(again.header("x-media-browser"), "1");
    }
    let old = tv.open("/films").await;
    site.server
        .library(|library| library.film("3").title = "Ninety-One Metres Down".to_owned());
    let known = HeaderMap::from_iter([(IF_NONE_MATCH, old.headers[ETAG].clone())]);
    let new = tv.send(Method::GET, "/films", known, String::new()).await;
    assert_eq!(new.status, StatusCode::OK);
    assert!(new.body.contains("Ninety-One Metres Down"));
}

#[tokio::test]
async fn an_episode_without_a_title_goes_by_its_numbers() {
    let site = Site::new().await;
    site.server
        .library(|library| library.added.insert(0, "e26".to_owned()));
    let tv = site.browser(TV);
    let home = tv.open("/").await;
    let tile = home.main().split("href=\"/episode/e26\"").nth(1).unwrap();
    let tile = tile.split("</a>").next().unwrap();
    assert!(
        tile.contains(">Harbour Lights<") && tile.contains(">Season 2 · Episode 6<"),
        "{tile}"
    );
    let series = tv.open("/series/s1").await;
    assert!(
        series.main().contains(">Episode 6<")
            && series.main().contains(">5. A Visitor from the Mainland<")
    );
    let name = "Harbour.Lights.S02E06.mkv";
    assert!(!home.body.contains(name) && !series.body.contains(name));
    assert!(tv.open("/episode/e26").await.main().contains(name));
}

#[tokio::test]
async fn an_old_address_leads_to_the_present_page() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let page = tv.open("/video/v7").await;
    assert!(page.body.contains(UNREAD) && page.body.contains("can't be read yet"));
    assert!(!page.body.contains("/play/"), "it can't be played");
    // Once it can be read, it turns out to be a film.
    site.server.library(Library::read);
    assert_eq!(tv.open("/video/v7").await.leads_to(), "/film/v7");
    assert_eq!(tv.open("/film/v7").await.status, StatusCode::OK);
    assert_eq!(tv.open("/episode/0").await.leads_to(), "/film/0");
}

#[tokio::test]
async fn what_is_not_there_has_a_page_that_says_so() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    for path in [
        "/film/none",
        "/film/..%2F..%2Fabout",
        "/series/none",
        "/folders/films/none",
        "/play/none",
        "/delete?item=none",
        "/delete?series=s1&season=9",
        "/delete/left?item=0",
        "/art/0/none",
        "/nowhere",
        "/films/1/2",
    ] {
        let page = tv.open(path).await;
        assert_eq!(
            (page.status, page.header("x-media-browser")),
            (StatusCode::NOT_FOUND, "1"),
            "{path}"
        );
        assert!(page.main().contains("<h1"), "{path}");
    }
    for path in [
        "/delete",
        "/delete?item=1&series=2",
        "/delete?season=1",
        "/delete?series=s1&season=x",
    ] {
        assert_eq!(
            tv.open(path).await.status,
            StatusCode::BAD_REQUEST,
            "{path}"
        );
    }
}

#[tokio::test]
async fn while_the_server_is_away_every_page_says_so() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    site.server
        .order(serde_json::from_value(json!({ "away": true })).unwrap());
    for path in [
        "/",
        "/films",
        "/film/0",
        "/series/s1",
        "/folders",
        "/search?q=a",
        "/delete?item=0",
    ] {
        let page = tv.open(path).await;
        assert_eq!(
            (page.status, page.header("x-media-browser")),
            (StatusCode::SERVICE_UNAVAILABLE, "1")
        );
        assert!(
            page.main().contains("data-retry") && page.main().contains("can't be reached"),
            "{path}"
        );
    }
    assert_eq!(
        tv.open("/settings").await.status,
        StatusCode::OK,
        "it needs no server"
    );
    site.server
        .order(serde_json::from_value(json!({ "away": false })).unwrap());
    assert_eq!(tv.open("/").await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_player_can_be_chosen_only_on_android() {
    let site = Site::new().await;
    let (tv, phone, mac) = (site.browser(TV), site.browser(PHONE), site.browser(MAC));
    assert!(!mac.open("/").await.body.contains("href=\"/settings\""));
    assert_eq!(mac.open("/settings").await.status, StatusCode::NOT_FOUND);
    assert!(phone.open("/").await.body.contains("href=\"/settings\""));

    let pressed = |body: &str| {
        let buttons = body
            .split("<button")
            .filter(|button| button.contains("aria-pressed=\"true\""));
        buttons
            .map(|button| button.split(['>', '<']).nth(1).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let settings = phone.open("/settings").await;
    assert_eq!(pressed(&settings.body), ["Just Player"]);
    assert!(settings.body.contains("VLC may start from the beginning"));
    assert!(
        phone
            .play("0")
            .await
            .contains("package=com.brouken.player;")
    );
    assert_eq!(
        phone.post("/settings", "player=vlc").await.leads_to(),
        "/settings"
    );
    assert_eq!(pressed(&phone.open("/settings").await.body), ["VLC"]);
    assert!(phone.play("0").await.contains("package=org.videolan.vlc;"));
    assert!(
        tv.play("0").await.contains("package=com.brouken.player;"),
        "each device has its own"
    );
    assert_eq!(
        phone.post("/settings", "player=other").await.status,
        StatusCode::BAD_REQUEST
    );

    // Only the app can change where it finds the pages.
    assert!(
        tv.open("/settings")
            .await
            .body
            .contains("href=\"mediabrowser:change-address\"")
    );
    assert!(!settings.body.contains("mediabrowser:"));
}

#[tokio::test]
async fn a_tv_is_told_from_a_phone() {
    let site = Site::new().await;
    for (agent, is_tv) in [(TV, true), (PHONE, false), (MAC, false)] {
        let page = site.browser(agent).open("/").await;
        assert_eq!(
            page.body.contains("<html lang=\"en\" data-screen=\"tv\""),
            is_tv,
            "{agent}"
        );
    }
    assert!(
        site.browser(PHONE)
            .open("/")
            .await
            .body
            .contains("<body data-device=\"android\"")
    );
}

#[tokio::test]
async fn refreshing_tells_the_script_what_came_and_leads_a_plain_form_back() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let asks = || {
        HeaderMap::from_iter([
            (ORIGIN, site.address.parse().unwrap()),
            (ACCEPT, "application/json".parse().unwrap()),
        ])
    };
    let order = |order: Value| site.server.order(serde_json::from_value(order).unwrap());
    order(json!({ "look": 0, "finds": "all" }));
    let answer = tv
        .send(Method::POST, "/refresh", asks(), "page=%2F".to_owned())
        .await;
    assert_eq!(answer.status, StatusCode::OK);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(
        answer,
        json!({ "added": 2, "gone": 1, "silent": ["Attic"] })
    );

    order(json!({ "finds": "nothing" }));
    let sent = format!("page={}", "%2Fsearch%3Fq%3Dlow%2520tide");
    assert_eq!(
        tv.post("/refresh", &sent).await.leads_to(),
        "/search?q=low%20tide"
    );
    for elsewhere in [
        "https%3A%2F%2Fevil.example%2F",
        "%2F%2Fevil.example",
        "%2F%5Cevil.example",
        "%5C%5Cevil.example",
        "%2F%09%2Fevil.example",
        "%2F.%2F%2Fevil.example",
        "evil",
        "",
        "javascript%3Aalert(1)",
    ] {
        assert_eq!(
            tv.post("/refresh", &format!("page={elsewhere}"))
                .await
                .leads_to(),
            "/",
            "{elsewhere}"
        );
    }

    order(json!({ "finds": "broken" }));
    let answer = tv
        .send(Method::POST, "/refresh", asks(), "page=%2F".to_owned())
        .await;
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn only_our_own_pages_change_anything() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let token = tv.open("/delete?item=0").await.all("value")[0].clone();
    let site_header = |value: &str| {
        HeaderMap::from_iter([("sec-fetch-site".parse().unwrap(), value.parse().unwrap())])
    };
    let origin = |value: &str| HeaderMap::from_iter([(ORIGIN, value.parse().unwrap())]);
    for (path, form) in [
        ("/delete?item=0", format!("shown={token}")),
        ("/refresh", "page=%2F".to_owned()),
        ("/settings", "player=vlc".to_owned()),
    ] {
        for headers in [
            HeaderMap::new(),
            origin("https://evil.example"),
            origin("null"),
            site_header("cross-site"),
            site_header("same-site"),
        ] {
            let answer = tv
                .send(Method::POST, path, headers.clone(), form.clone())
                .await;
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path} {headers:?}");
            assert_eq!(answer.header("x-media-browser"), "1");
        }
    }
    let seen = site.server.seen();
    assert_eq!(
        (seen.deleted.len(), seen.refused, seen.refreshes),
        (0, 0, 0)
    );
    assert!(tv.cookies.borrow().is_empty());
}

#[tokio::test]
async fn folders_show_the_place_inside_the_root_and_lead_back_up() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    // There is one root folder, so its content comes at once.
    let top = tv.open("/folders").await;
    assert!(
        top.body.contains(">films <small>")
            && top.body.contains("Disk offline")
            && top.body.contains("Can't be read yet")
    );
    assert_eq!(tv.open("/folders/films").await.leads_to(), "/folders");
    let inside = "/folders/films/The%20Cartographer%27s%20Daughter%20%281978%29";
    assert!(
        top.all("href").contains(&inside.to_owned()),
        "{:?}",
        top.all("href")
    );
    let page = tv.open(inside).await;
    assert!(page.body.contains("films / The Cartographer"));
    assert!(
        page.all("href").contains(&"/folders".to_owned())
            && page.all("href").contains(&"/film/1".to_owned())
    );
}

#[tokio::test]
async fn a_search_finds_each_kind_and_begins_on_the_first() {
    let site = Site::new().await;
    let page = site.browser(TV).open("/search?q=%20LIGHT%20").await;
    let kinds: BTreeSet<_> = page
        .links_in("found")
        .iter()
        .map(|link| link[..5].to_owned())
        .collect();
    assert_eq!(
        kinds,
        BTreeSet::from(["/film".to_owned(), "/seri".to_owned()])
    );
    assert_eq!(page.body.matches("data-start").count(), 1);
    let found = site.browser(TV).open("/search?q=lamp").await;
    assert!(
        found.main().contains(">The Lamp<")
            && found
                .main()
                .contains("Harbour Lights · Season 1 · Episode 7")
    );
    assert!(
        site.browser(TV)
            .open("/search?q=%3Cb%3Ex")
            .await
            .main()
            .contains("Nothing found for “&lt;b&gt;x”")
    );
}

#[tokio::test]
async fn a_picture_is_kept_as_long_as_its_address_names_it() {
    let folder = tempfile::TempDir::new().unwrap();
    std::fs::write(folder.path().join("wide-0.jpg"), "a picture").unwrap();
    let server = StandIn::new(Library::new(3)).with_pictures(folder.path().to_owned());
    let site = Site::over(server).await;
    let tv = site.browser(TV);
    let film = tv.open("/film/0").await;
    let address = film
        .all("src")
        .into_iter()
        .find(|address| address.starts_with("/art/"))
        .unwrap();
    let picture = tv.open(&address).await;
    assert_eq!(
        (picture.status, &*picture.body),
        (StatusCode::OK, "a picture")
    );
    assert_eq!(picture.header(CONTENT_TYPE), "image/jpeg");
    assert!(picture.header(CACHE_CONTROL).contains("immutable"));
    let without_version = address.split("&v=").next().unwrap();
    assert!(
        !tv.open(without_version)
            .await
            .header(CACHE_CONTROL)
            .contains("immutable")
    );
    // It then needs no server.
    site.server
        .order(serde_json::from_value(json!({ "away": true })).unwrap());
    assert_eq!(tv.open(&address).await.body, "a picture");
    assert_eq!(
        tv.open(without_version).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
}
