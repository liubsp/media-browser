use std::collections::BTreeSet;

use media_browser_api::{API_VERSION, Item};
use reqwest::header::{
    ACCEPT, CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, HeaderMap, IF_NONE_MATCH,
    ORIGIN,
};
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};

use crate::site::{Browser, IPHONE, MAC, PHONE, Page, Site, TV};
use crate::stand_in::StandIn;
use crate::stand_in::library::{Library, UNREAD, series};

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
        "/more",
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
    let tv = site.browser(TV);
    tv.play("e26").await;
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

/// Every page and picture that needs the server.
const ASKING: [&str; 14] = [
    "/",
    "/films",
    "/film/0",
    "/film/none",
    "/series",
    "/series/s1",
    "/episode/e25",
    "/folders",
    "/search?q=a",
    "/play/0",
    "/play/0.xspf",
    "/art/0/wide",
    "/series/s1/delete",
    "/delete?item=0",
];

/// As the script on the page More does.
async fn refresh(site: &Site, browser: &Browser) -> Page {
    let headers = HeaderMap::from_iter([
        (ORIGIN, site.address.parse().unwrap()),
        (ACCEPT, "application/json".parse().unwrap()),
    ]);
    browser
        .send(Method::POST, "/refresh", headers, String::new())
        .await
}

/// A proxy says by any status that it has no server behind it, and may lead to another web program in its place.
#[tokio::test]
async fn while_the_server_is_away_every_page_says_so_whatever_a_proxy_answers() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let order = |order: Value| site.server.order(serde_json::from_value(order).unwrap());
    for status in [404, 403, 409, 502, 200] {
        order(json!({ "away": true, "proxy": status }));
        for path in ASKING {
            let page = tv.open(path).await;
            assert_eq!(
                (page.status, page.header("x-media-browser")),
                (StatusCode::SERVICE_UNAVAILABLE, "1"),
                "{path} for {status}"
            );
            assert!(
                page.main().contains("data-retry") && page.main().contains("can't be reached"),
                "{path} for {status}"
            );
        }
        assert_eq!(
            refresh(&site, &tv).await.status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            tv.open("/more").await.status,
            StatusCode::OK,
            "it needs no server"
        );
        order(json!({ "away": false }));
        assert_eq!(tv.open("/").await.status, StatusCode::OK);
    }
}

/// Only the owner can end that, so no page promises to go on by itself.
#[tokio::test]
async fn a_server_that_does_not_fit_is_told_from_one_that_is_away() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let order = |order: Value| site.server.order(serde_json::from_value(order).unwrap());
    for (wrong, right, words) in [
        (
            json!({ "version": "another" }),
            json!({ "version": API_VERSION }),
            "Update both",
        ),
        (
            json!({ "garbled": true }),
            json!({ "garbled": false }),
            "can't be understood",
        ),
    ] {
        order(wrong);
        for path in ASKING.into_iter().filter(|path| !path.starts_with("/art/")) {
            let page = tv.open(path).await;
            assert_eq!(page.status, StatusCode::INTERNAL_SERVER_ERROR, "{path}");
            let main = page.main();
            assert!(main.contains(words), "{path}: {main}");
            assert!(
                !main.contains("data-retry") && !main.contains("by itself"),
                "{path}: {main}"
            );
        }
        let refreshed = refresh(&site, &tv).await;
        assert!(refreshed.main().contains(words));
        order(right);
        assert_eq!(tv.open("/").await.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn a_player_can_be_chosen_only_on_android() {
    let site = Site::new().await;
    let (tv, phone, mac) = (site.browser(TV), site.browser(PHONE), site.browser(MAC));
    assert!(!mac.open("/more").await.body.contains("Player"));

    let pressed = |body: &str| {
        let buttons = body
            .split("<button")
            .filter(|button| button.contains("aria-pressed=\"true\""));
        buttons
            .map(|button| button.split(['>', '<']).nth(1).unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let more = phone.open("/more").await;
    assert_eq!(pressed(&more.body), ["Just Player"]);
    assert!(more.body.contains("VLC may start from the beginning"));
    assert!(
        phone
            .play("0")
            .await
            .contains("package=com.brouken.player;")
    );
    assert_eq!(phone.post("/more", "player=vlc").await.leads_to(), "/more");
    assert_eq!(pressed(&phone.open("/more").await.body), ["VLC"]);
    assert!(phone.play("0").await.contains("package=org.videolan.vlc;"));
    assert!(
        tv.play("0").await.contains("package=com.brouken.player;"),
        "each device has its own"
    );
    assert_eq!(
        phone.post("/more", "player=other").await.status,
        StatusCode::BAD_REQUEST
    );

    // Only the app can change where it finds the pages.
    assert!(
        tv.open("/more")
            .await
            .body
            .contains("href=\"mediabrowser:change-address\"")
    );
    assert!(!more.body.contains("mediabrowser:"));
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
async fn the_menu_is_the_same_everywhere() {
    let site = Site::new().await;
    for agent in [TV, PHONE, IPHONE, MAC] {
        let page = site.browser(agent).open("/more").await;
        let menu = page.body.split("</nav>").next().unwrap();
        let (_, menu) = menu.split_once("id=\"menu\"").unwrap();
        let links: Vec<_> = menu
            .split("href=\"")
            .skip(1)
            .map(|link| link.split('"').next().unwrap())
            .collect();
        assert_eq!(links, ["/", "/films", "/series", "/search", "/more"]);
        let (refresh, folders) = page.main().split_once("href=\"/folders\"").unwrap();
        assert!(refresh.contains("Refresh library"));
        assert_eq!(
            folders.contains("Just Player"),
            [TV, PHONE].contains(&agent)
        );
    }
}

#[tokio::test]
async fn refreshing_tells_the_script_what_came_and_leads_a_plain_form_back() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let order = |order: Value| site.server.order(serde_json::from_value(order).unwrap());
    order(json!({ "look": 0, "finds": "all" }));
    let answer = refresh(&site, &tv).await;
    assert_eq!(answer.status, StatusCode::OK);
    let answer: Value = serde_json::from_str(&answer.body).unwrap();
    assert_eq!(
        answer,
        json!({ "added": 2, "gone": 1, "silent": ["Attic"] })
    );
    assert_eq!(tv.post("/refresh", "").await.leads_to(), "/more");

    order(json!({ "finds": "broken" }));
    let answer = refresh(&site, &tv).await;
    assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(tv.post("/refresh", "").await.leads_to(), "/more");
}

#[tokio::test]
async fn an_episode_leads_on_to_the_next_one() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    let next = async |path: &str| {
        let page = tv.open(path).await;
        let (_, next) = page.main().split_once("data-next=\"\" href=\"")?;
        Some(next.split('"').next().unwrap().to_owned())
    };
    let is = |id: &str| Some(format!("/episode/{id}"));
    assert_eq!(next("/episode/e25").await, is("e26"));
    assert_eq!(
        next("/episode/e28").await,
        is("e31"),
        "over the end of a season"
    );
    assert_eq!(next("/episode/e38").await, None, "the last one");
    assert_eq!(next("/film/0").await, None);

    site.server.library(|library| {
        let seasons = &mut library.series[0].seasons;
        // A file with episodes 5 and 6, beside one of episode 6 alone.
        seasons[1].episodes[4].place.episodes = vec![5, 6];
        // Two files of episode 7, the first of them on a disk that is away.
        let mut other = seasons[1].episodes[6].clone();
        other.file.id = "e27x".to_owned();
        seasons[1].episodes[6].file.available = false;
        seasons[1].episodes.insert(7, other);
        // And the first season's episodes are specials.
        for episode in &mut seasons[0].episodes {
            episode.place.season = 0;
        }
        seasons[0].number = 0;
    });
    assert_eq!(next("/episode/e24").await, is("e25"));
    assert_eq!(next("/episode/e25").await, is("e27x"));
    assert_eq!(next("/episode/e27").await, is("e28"));
    assert_eq!(next("/episode/e11").await, is("e12"));
    assert_eq!(
        next("/episode/e18").await,
        None,
        "no season follows the specials"
    );
}

#[tokio::test]
async fn no_episode_is_passed_over_for_the_file_it_is_in() {
    let site = Site::new().await;
    let tv = site.browser(TV);
    // What each file of season 2 holds, and the way through them from the first one on.
    let ways: [(&[&[u16]], &[&str]); 6] = [
        (&[&[5], &[5, 6], &[7]], &["e22", "e23"]),
        (&[&[5], &[5, 6], &[6], &[7]], &["e23", "e24"]),
        (&[&[5, 6], &[6], &[7]], &["e23"]),
        (&[&[5], &[7], &[6, 7, 8], &[9]], &["e23", "e24"]),
        (&[&[5], &[4, 5], &[6]], &["e23"]),
        (&[&[5], &[5, 6], &[6, 7]], &["e23"]),
    ];
    for (files, way) in ways {
        site.server.library(|library| {
            let mut one = series(1);
            one.seasons.truncate(2);
            one.seasons[1].episodes.truncate(files.len());
            for (episode, numbers) in one.seasons[1].episodes.iter_mut().zip(files) {
                episode.place.episodes = numbers.to_vec();
            }
            library.series[0] = one;
        });
        let mut taken = Vec::new();
        let mut path = "/episode/e21".to_owned();
        while let Some((_, next)) = tv
            .open(&path)
            .await
            .main()
            .split_once("data-next=\"\" href=\"")
        {
            path = next.split('"').next().unwrap().to_owned();
            taken.push(path.replace("/episode/", ""));
            assert!(taken.len() < 9, "{taken:?} goes round in {files:?}");
        }
        assert_eq!(taken, way, "{files:?}");
    }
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
        ("/refresh", String::new()),
        ("/more", "player=vlc".to_owned()),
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
