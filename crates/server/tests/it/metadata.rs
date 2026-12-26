//! What TMDB tells arrives in the pages, and never changes a link.

use std::time::Duration;

use axum::http::StatusCode;
use media_browser_api::*;
use serde_json::json;
use tokio::time::sleep;

use crate::ignored::log;
use crate::shelf::Shelf;
use crate::site::{KEY, Site, titles};
use crate::tmdb::Tmdb;

const HARBOUR: &str = "Media/Tikhaya.Gavan.1988.mkv";

fn harbour(tmdb: &Tmdb) {
    let more = json!({
        "original_title": "Тихая гавань", "genres": [{ "id": 18, "name": "Drama" }],
        "alternative_titles": { "titles": [{ "title": "Tikhaya Gavan" }, { "title": "Pôrto Calmo" }] },
    });
    tmdb.film(11, "The Silent Harbour", 1988, 104, more);
}

fn episode(item: Item) -> Episode {
    match item {
        Item::Episode(episode) => episode,
        other => panic!("{other:?}"),
    }
}

/// Long enough for a lookup to have been made, if there were one.
async fn a_while() {
    sleep(Duration::from_millis(700)).await;
}

#[tokio::test]
async fn a_film_gets_its_titles_and_text_and_is_found_by_each_name() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(HARBOUR, 104);
    let tmdb = Tmdb::new().await;
    harbour(&tmdb);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    let tiles = site.shows("/api/films", &["The Silent Harbour"]).await;
    assert_eq!((tiles[0].kind, tiles[0].year), (TileKind::Film, Some(1988)));
    assert_eq!(tiles[0].text.as_deref(), Some("About The Silent Harbour."));
    let Item::Film(film) = site.item(HARBOUR).await else {
        panic!("it is no film");
    };
    assert_eq!(film.original_title.as_deref(), Some("Тихая гавань"));
    assert_eq!(film.genres, ["Drama"]);
    assert_eq!(film.file.url, shelf.link(&site.library, HARBOUR));

    for (words, hits) in [
        ("silent", 1),
        ("%D0%A2%D0%98%D0%A5%D0%90%D0%AF", 1), // ТИХАЯ
        ("porto+CALMO", 1),
        ("gavan", 1),
        ("loud+harbour", 0),
    ] {
        let found: Found = site.json(&format!("/api/search?q={words}")).await;
        assert_eq!(found.films.len(), hits, "{words}");
    }

    // The next start knows it all, and asks nothing.
    let before = site.server.get("/api/films", &[]).await.body;
    tmdb.take_asked();
    site.close().await;
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    assert_eq!(site.server.get("/api/films", &[]).await.body, before);
    a_while().await;
    assert!(tmdb.take_asked().is_empty());

    // Another language does.
    site.close().await;
    shelf.settings.language = "de".to_owned();
    harbour(&tmdb);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &["The Silent Harbour"]).await;
    let asked = tmdb.take_asked();
    assert!(
        asked.iter().any(|path| path.contains("language=de")),
        "{asked:?}"
    );
}

/// European discs and television show 25 pictures a second of films that have 24, so these end sooner.
#[tokio::test]
async fn a_film_that_runs_faster_is_known_by_its_length_all_the_same() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video_at("Media/Heat.mkv", 163, 25);
    shelf.video_at("Media/Glass.mkv", 163, 24);
    let tmdb = Tmdb::new().await;
    for (id, title) in [(1, "Heat"), (2, "Glass")] {
        tmdb.film(id, title, 1995, 170, json!({}));
    }
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    let of = |tiles: &[Tile]| tiles.iter().map(|tile| tile.year).collect::<Vec<_>>();
    let tiles = site.until("/api/films", |tiles: &Vec<Tile>| {
        of(tiles).contains(&Some(1995))
    });
    tiles.await;
    a_while().await;
    let tiles: Vec<Tile> = site.json("/api/films").await;
    assert_eq!(
        (titles(&tiles), of(&tiles)),
        (vec!["Glass".into(), "Heat".into()], vec![None, Some(1995)])
    );
}

#[tokio::test]
async fn two_names_of_one_series_become_one_and_every_episode_keeps_its_link() {
    const FIRST: &str = "Media/Night Shift/Season 1/Night Shift S01E01.mkv";
    const SECOND: &str = "Media/Nachtdienst (2015)/Nachtdienst S02E01-E02.mkv";
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(FIRST, 45);
    shelf.video(SECOND, 90);
    let plain = Site::plain(&shelf).await;
    let apart = plain
        .shows("/api/series", &["Nachtdienst", "Night Shift"])
        .await;
    let links = [plain.url(FIRST).await, plain.url(SECOND).await];
    plain.close().await;

    let tmdb = Tmdb::new().await;
    tmdb.series(
        7,
        "Night Shift",
        2015,
        45,
        &[3, 3],
        json!({ "original_name": "Nachtdienst" }),
    );
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    let tiles = site.shows("/api/series", &["Night Shift"]).await;
    assert_eq!(tiles[0].year, Some(2015));
    // Bookmarks of both lead to it.
    for tile in &apart {
        let series: Series = site.json(&format!("/api/series/{}", tile.id)).await;
        assert_eq!(series.id, tiles[0].id);
        assert_eq!(series.original_title.as_deref(), Some("Nachtdienst"));
        let numbers: Vec<_> = series
            .seasons
            .iter()
            .map(|s| (s.number, s.episodes.len()))
            .collect();
        assert_eq!(numbers, [(1, 1), (2, 1)]);
        let urls = series
            .seasons
            .iter()
            .map(|season| &season.episodes[0].file.url);
        assert!(urls.eq(&links));
    }
    let both = episode(site.item(SECOND).await);
    assert_eq!(both.title.as_deref(), Some("Tale 2.1 / Tale 2.2"));
    assert_eq!(
        both.text.unwrap(),
        "What happens in 2.1.\n\nWhat happens in 2.2."
    );
    assert_eq!((both.place.season, both.place.episodes), (2, vec![1, 2]));
    let found: Found = site.json("/api/search?q=nachtdienst").await;
    assert_eq!(titles(&found.series), ["Night Shift"]);
}

#[tokio::test]
async fn an_episode_keeps_the_title_in_its_name_where_tmdb_only_counts() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Murk/Season 1/Murk S01E01 - Secrets.mkv", 50);
    shelf.video("Media/Murk/Season 1/Murk S01E02.mkv", 50);
    let tmdb = Tmdb::new().await;
    let counted = json!({ "season/1": { "season_number": 1, "episodes": [
        { "episode_number": 1, "name": "Episode 1" }, { "episode_number": 2, "name": "Episode 2" },
    ] } });
    tmdb.series(5, "The Murk", 2017, 50, &[2], counted);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    let id = site.shows("/api/series", &["The Murk"]).await[0].id.clone();
    let series: Series = site.json(&format!("/api/series/{id}")).await;
    let episodes = series.seasons[0].episodes.iter();
    let titles: Vec<_> = episodes.map(|e| e.title.as_deref().unwrap()).collect();
    assert_eq!(titles, ["Secrets", "Episode 2"]);
}

/// The folder may hold the fifth season of "Babylon" just as well.
#[tokio::test]
async fn a_number_at_the_end_of_a_series_is_no_season_when_only_that_series_exists() {
    const FILE: &str = "Media/Babylon 5/05.mkv";
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(FILE, 44);
    let plain = Site::plain(&shelf).await;
    plain.shows("/api/series", &["Babylon"]).await;
    let before = episode(plain.item(FILE).await);
    assert_eq!((&*before.place.series, before.place.season), ("Babylon", 5));
    plain.close().await;

    let tmdb = Tmdb::new().await;
    tmdb.series(3, "Babylon 5", 1993, 44, &[22, 22, 22, 22, 22], json!({}));
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/series", &["Babylon 5"]).await;
    let after = episode(site.item(FILE).await);
    assert_eq!(
        (after.place.season, &after.place.episodes[..]),
        (1, &[5][..])
    );
    assert_eq!(after.title.as_deref(), Some("Tale 1.5"));
    assert_eq!(after.file.url, before.file.url);
}

#[tokio::test]
async fn a_counted_file_becomes_a_film_when_a_film_fits_and_no_series() {
    const SEQUEL: &str = "Media/Rocky/Rocky 2.mkv";
    const UNKNOWN: &str = "Media/Garden/Garden 3.mkv";
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(SEQUEL, 119);
    shelf.video(UNKNOWN, 95);
    let plain = Site::plain(&shelf).await;
    plain.shows("/api/series", &["Garden", "Rocky"]).await;
    let link = plain.url(SEQUEL).await;
    plain.close().await;

    let tmdb = Tmdb::new().await;
    let names = json!({ "alternative_titles": { "titles": [{ "title": "Rocky 2" }] } });
    tmdb.film(1367, "Rocky II", 1979, 119, names);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    let films = site.shows("/api/films", &["Rocky II"]).await;
    assert_eq!(films[0].kind, TileKind::Film);
    assert_eq!(site.url(SEQUEL).await, link);
    assert_eq!(site.titles("/api/series").await, ["Garden"]);
}

#[tokio::test]
async fn a_counted_film_goes_back_to_its_series_once_that_is_found() {
    const SECOND: &str = "Media/Garden/Garden 2.mkv";
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(SECOND, 50);
    let tmdb = Tmdb::new().await;
    let names = json!({ "alternative_titles": { "titles": [{ "title": "Garden 2" }] } });
    tmdb.film(12, "Another Garden", 1994, 50, names);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &["Another Garden"]).await;
    let link = site.url(SECOND).await;
    // While it runs, it searches for no name again so soon.
    site.close().await;

    tmdb.series(7, "Garden", 2015, 50, &[3], json!({}));
    shelf.video("Media/Garden/Garden 3.mkv", 50);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &[]).await;
    let is_told = |tiles: &Vec<Tile>| tiles.len() == 1 && tiles[0].text.is_some();
    site.until("/api/series", is_told).await;
    let second = episode(site.item(SECOND).await);
    assert_eq!(second.title.as_deref(), Some("Tale 1.2"));
    assert_eq!(second.file.url, link);
}

#[tokio::test]
async fn counted_films_are_no_episodes_of_a_series_whose_length_nobody_knows() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Rocky/Rocky 2.mkv", 119);
    shelf.video("Media/Rocky/Rocky 3.mkv", 100);
    // Named as an episode, it is one whatever its length.
    shelf.video("Media/Long Nights/Long Nights S01E01.mkv", 100);
    let tmdb = Tmdb::new().await;
    let no_length = || json!({ "episode_run_time": [] });
    tmdb.series(8, "Rocky", 2015, 0, &[5], no_length());
    tmdb.series(9, "Long Nights", 2015, 0, &[5], no_length());
    for (id, title, name, minutes) in [
        (1367, "Rocky II", "Rocky 2", 119),
        (1371, "Rocky III", "Rocky 3", 100),
    ] {
        let names = json!({ "alternative_titles": { "titles": [{ "title": name }] } });
        tmdb.film(id, title, 1979, minutes, names);
    }
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &["Rocky II", "Rocky III"]).await;
    let is_told = |tiles: &Vec<Tile>| tiles.len() == 1 && tiles[0].text.is_some();
    let series = site.until("/api/series", is_told).await;
    assert_eq!(titles(&series), ["Long Nights"]);
}

#[tokio::test]
async fn jobs_follow_the_files() {
    const FIRST: &str = "Media/Night Shift/Night Shift S01E01.mkv";
    const NEXT: &str = "Media/Night Shift/Night Shift S01E02.mkv";
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video("Media/Tihy.Port.1988.mkv", 104);
    shelf.video(FIRST, 45);
    let tmdb = Tmdb::new().await;
    harbour(&tmdb);
    tmdb.series(7, "Night Shift", 2015, 45, &[1], json!({}));
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.until("/api/series", |tiles: &Vec<Tile>| {
        tiles.iter().any(|t| t.text.is_some())
    })
    .await;
    a_while().await;
    assert_eq!(site.titles("/api/films").await, ["Tihy Port"]);
    let link = site.url("Media/Tihy.Port.1988.mkv").await;

    // A name nobody knows gets another, and the lookup begins anew instead of a day later.
    shelf.rename("Media/Tihy.Port.1988.mkv", HARBOUR);
    site.shows("/api/films", &["The Silent Harbour"]).await;
    assert_eq!(site.url(HARBOUR).await, link);

    // The series is fetched again for an episode that wasn't there when it was found.
    tmdb.series(7, "Night Shift", 2015, 45, &[2], json!({}));
    shelf.video(NEXT, 45);
    let is_told = |tiles: &Vec<Tile>| titles(tiles) == ["Tale 1.2"];
    let id = site.until(
        "/api/folders?path=Media/Night%20Shift",
        |folder: &Folder| folder.videos.len() == 2,
    );
    let id = id.await.videos[1].id.clone();
    site.until(&format!("/api/tiles?ids={id}"), is_told).await;

    // Whatever it was taken for, it is no more, also while nobody can say what it is.
    tmdb.fails(Some(500));
    shelf.rename(HARBOUR, "Media/Another.Film.1999.mkv");
    site.shows("/api/films", &["Another Film"]).await;
}

#[tokio::test]
async fn a_lookup_outlives_a_restart_and_ends_with_its_file() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(HARBOUR, 104);
    shelf.video("Media/Heat.1995.mkv", 170);
    let tmdb = Tmdb::new().await;
    harbour(&tmdb);
    tmdb.fails(Some(401));
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &["Heat", "Tikhaya Gavan"]).await;
    shelf.remove("Media/Heat.1995.mkv");
    site.shows("/api/films", &["Tikhaya Gavan"]).await;
    a_while().await;
    site.close().await;

    tmdb.fails(None);
    tmdb.take_asked();
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &["The Silent Harbour"]).await;
    a_while().await;
    let asked = tmdb.take_asked();
    assert!(!asked.iter().any(|path| path.contains("Heat")), "{asked:?}");
}

#[tokio::test]
async fn what_the_rules_leave_out_is_in_no_answer_and_comes_back_as_it_was() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(HARBOUR, 104);
    // One that nobody knows is asked for again a day later, and no sooner for having been away.
    shelf.video("Media/Unheard.Of.1950.mkv", 90);
    shelf.video("Media/Night Shift/Night Shift S01E01.mkv", 45);
    let tmdb = Tmdb::new().await;
    harbour(&tmdb);
    tmdb.series(7, "Night Shift", 2015, 45, &[1], json!({}));
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    let all = ["The Silent Harbour", "Unheard Of"];
    let tile = site.shows("/api/films", &all).await.remove(0);
    let is_told = |tiles: &Vec<Tile>| tiles.iter().any(|tile| tile.text.is_some());
    let series = site.until("/api/series", is_told).await;
    a_while().await;
    tmdb.take_asked();

    shelf.write("Media/.mediaignore", "*.mkv\n");
    site.library.rescan().await;
    site.shows("/api/films", &[]).await;
    let found: Found = site.json("/api/search?q=silent").await;
    assert_eq!(found, Found::default());
    assert!(site.home().await.recently_added.is_empty());
    assert!(
        site.json::<Vec<Tile>>(&format!("/api/tiles?ids={}", tile.id))
            .await
            .is_empty()
    );
    for path in ["/api/items/", "/api/art/"] {
        let path = format!(
            "{path}{}{}",
            tile.id,
            if path.contains("art") { "/wide" } else { "" }
        );
        assert_eq!(
            site.server.get(&path, &[]).await.status,
            StatusCode::NOT_FOUND,
            "{path}"
        );
    }

    shelf.remove("Media/.mediaignore");
    site.library.rescan().await;
    assert_eq!(site.shows("/api/films", &all).await.remove(0), tile);
    assert_eq!(site.json::<Vec<Tile>>("/api/series").await, series);
    a_while().await;
    assert!(tmdb.take_asked().is_empty());
}

/// An unfinished download may stay so for hours.
#[tokio::test]
async fn a_file_that_cannot_be_read_yet_is_only_in_its_folder_until_it_can() {
    let mut shelf = Shelf::new(&["Media"]);
    shelf.write(HARBOUR, "nothing yet");
    let tmdb = Tmdb::new().await;
    harbour(&tmdb);
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    a_while().await;
    let file = site.file(HARBOUR).await.unwrap();
    assert_eq!(
        (file.kind, file.readable, file.available),
        (TileKind::Video, false, true)
    );
    let Item::Video(video) = site.item(HARBOUR).await else {
        panic!("nobody knows what it is");
    };
    assert_eq!(
        (video.title, video.file.readable),
        ("Tikhaya.Gavan.1988.mkv".to_owned(), false)
    );
    assert!(site.titles("/api/films").await.is_empty());
    assert!(site.home().await.recently_added.is_empty());
    assert!(
        site.json::<Vec<Tile>>(&format!("/api/tiles?ids={}", file.id))
            .await
            .is_empty()
    );
    assert!(tmdb.take_asked().is_empty());

    shelf.video(HARBOUR, 104);
    let tile = site
        .shows("/api/films", &["The Silent Harbour"])
        .await
        .remove(0);
    assert_eq!(tile.id, file.id);
    assert!(site.file(HARBOUR).await.unwrap().readable);
}

#[tokio::test]
async fn tmdb_is_named_as_a_source_only_with_a_key() {
    let mut shelf = Shelf::new(&["Media"]);
    let site = Site::plain(&shelf).await;
    let about: About = site.json("/api/about").await;
    assert!(about.sources.is_empty());
    let site = Site::with_tmdb(&mut shelf, &Tmdb::new().await).await;
    let about: About = site.json("/api/about").await;
    assert!(about.sources[0].notice.contains("TMDB API"));
}

#[tokio::test]
async fn a_key_that_is_refused_is_told_without_the_key_and_every_page_works() {
    let log = log();
    let mut shelf = Shelf::new(&["Media"]);
    shelf.video(HARBOUR, 104);
    let tmdb = Tmdb::new().await;
    tmdb.fails(Some(401));
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    site.shows("/api/films", &["Tikhaya Gavan"]).await;
    a_while().await;
    assert_eq!(tmdb.take_asked().len(), 1, "one try is enough to know");
    assert!(!log.lines("TMDB refuses the key").is_empty());
    assert_eq!(log.lines(KEY), Vec::<String>::new());
    for path in ["/api/home", "/api/films", "/api/about"] {
        let reply = site.server.get(path, &[]).await;
        assert!(
            !String::from_utf8_lossy(&reply.body).contains(KEY),
            "{path}"
        );
    }
}
