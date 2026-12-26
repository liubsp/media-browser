//! What TMDB told stays while TMDB can't be asked, whatever happens to the files and the databases beside it.

use std::time::Duration;

use media_browser_api::*;
use serde_json::json;
use tokio::time::sleep;

use crate::shelf::Shelf;
use crate::site::{Site, titles};
use crate::tmdb::Tmdb;

const FILM: &str = "Media/Shrek.3.mkv";
const COUNTED: &str = "Media/Garden/Garden 3.mkv";
const FIRST: &str = "Media/Night Shift/Season 1/Night Shift S01E01.mkv";
const SECOND: &str = "Media/Nachtdienst (2015)/Nachtdienst S02E01.mkv";

const FILMS: [&str; 2] = ["A Third Garden", "Shrek the Third"];

/// Long enough for a lookup to have been made, if there were one.
async fn a_while() {
    sleep(Duration::from_millis(700)).await;
}

/// A film, one that is only counted, and a series under two names, all of them found.
async fn found(shelf: &mut Shelf, tmdb: &Tmdb) -> Site {
    shelf.video(FILM, 93);
    shelf.video(COUNTED, 95);
    shelf.video(FIRST, 45);
    shelf.video(SECOND, 45);
    let named = |name: &str| json!({ "alternative_titles": { "titles": [{ "title": name }] } });
    tmdb.film(810, "Shrek the Third", 2007, 93, named("Shrek 3"));
    tmdb.film(12, "A Third Garden", 1994, 95, named("Garden 3"));
    let more = json!({ "original_name": "Nachtdienst" });
    tmdb.series(7, "Night Shift", 2015, 45, &[3, 3], more);
    let site = Site::with_tmdb(shelf, tmdb).await;
    site.shows("/api/films", &FILMS).await;
    let series = site.shows("/api/series", &["Night Shift"]).await;
    // Of the first episode that has one, so the series' own changes until all are there.
    let have_pictures = |series: &Series| {
        let mut episodes = series.seasons.iter().flat_map(|season| &season.episodes);
        episodes.all(|episode| episode.art.wide.is_some())
    };
    let address = format!("/api/series/{}", series[0].id);
    site.until(&address, have_pictures).await;
    a_while().await;
    site
}

#[tokio::test]
async fn another_spelling_costs_nothing_that_was_found() {
    let mut shelf = Shelf::new(&["Media"]);
    let tmdb = Tmdb::new().await;
    let site = found(&mut shelf, &tmdb).await;

    tmdb.fails(Some(500));
    // It is the first of the series by its path.
    shelf.video("Media/NIGHT.SHIFT.S01/NIGHT.SHIFT.S01E02.mkv", 45);
    shelf.rename(FILM, "Media/shrek 3.mkv");
    let is_there = |folder: &Folder| folder.videos.iter().any(|v| v.name == "shrek 3.mkv");
    site.until("/api/folders?path=Media", is_there).await;
    let has_all = |tiles: &Vec<Tile>| tiles.iter().any(|t| t.title.as_deref() == Some("Tale 1.2"));
    let is_found = |found: &Found| has_all(&found.episodes);
    site.until("/api/search?q=tale", is_found).await;
    a_while().await;
    let series: Vec<Tile> = site.json("/api/series").await;
    assert_eq!(titles(&series), ["Night Shift"]);
    let series: Series = site.json(&format!("/api/series/{}", series[0].id)).await;
    assert!(series.text.is_some());
    let numbers = series.seasons.iter().map(|s| (s.number, s.episodes.len()));
    assert_eq!(numbers.collect::<Vec<_>>(), [(1, 2), (2, 1)]);
    assert_eq!(site.titles("/api/films").await, FILMS);
}

/// As an update does whose server keeps more of what it read.
#[tokio::test]
async fn reading_every_video_anew_costs_nothing_that_was_found() {
    let mut shelf = Shelf::new(&["Media"]);
    let tmdb = Tmdb::new().await;
    let site = found(&mut shelf, &tmdb).await;
    let films: Vec<Tile> = site.json("/api/films").await;
    site.close().await;

    tmdb.fails(Some(500));
    for file in std::fs::read_dir(shelf.path("data")).unwrap() {
        let file = file.unwrap();
        if file.file_name().to_string_lossy().starts_with("readings") {
            std::fs::remove_file(file.path()).unwrap();
        }
    }
    let site = Site::with_tmdb(&mut shelf, &tmdb).await;
    assert_eq!(site.shows("/api/films", &FILMS).await, films);
    a_while().await;
    assert_eq!(site.json::<Vec<Tile>>("/api/films").await, films);
    let series: Vec<Tile> = site.json("/api/series").await;
    assert_eq!(titles(&series), ["Night Shift"]);
    assert!(series[0].text.is_some());
}

#[tokio::test]
async fn a_disk_that_was_away_comes_back_with_what_was_found_and_nothing_is_new() {
    let mut shelf = Shelf::new(&["Media"]);
    let tmdb = Tmdb::new().await;
    let site = found(&mut shelf, &tmdb).await;
    let films: Vec<Tile> = site.json("/api/films").await;
    let series: Vec<Tile> = site.json("/api/series").await;
    let refresh = async || -> Refreshed {
        let reply = site.server.post("/api/refresh").await;
        serde_json::from_slice(&reply.body).unwrap()
    };
    tmdb.take_asked();
    tmdb.fails(Some(500));

    shelf.rename("Media", "away");
    let away = refresh().await;
    assert_eq!((away.added, away.gone, away.silent.len()), (0, 0, 1));
    a_while().await;
    let tiles = site.shows("/api/films", &FILMS).await;
    assert!(tiles.iter().all(|tile| !tile.available));

    shelf.rename("away", "Media");
    let back = refresh().await;
    assert_eq!((back.added, back.gone, back.silent.len()), (0, 0, 0));
    a_while().await;
    assert_eq!(site.json::<Vec<Tile>>("/api/films").await, films);
    assert_eq!(site.json::<Vec<Tile>>("/api/series").await, series);
    assert_eq!(tmdb.take_asked(), Vec::<String>::new());
}
