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
    site.shows("/api/series", &["Night Shift"]).await;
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
    let added = |home: &Home| has_all(&home.recently_added);
    site.until("/api/home", added).await;
    a_while().await;
    let series: Vec<Tile> = site.json("/api/series").await;
    assert_eq!(titles(&series), ["Night Shift"]);
    let series: Series = site.json(&format!("/api/series/{}", series[0].id)).await;
    assert!(series.text.is_some());
    let numbers = series.seasons.iter().map(|s| (s.number, s.episodes.len()));
    assert_eq!(numbers.collect::<Vec<_>>(), [(1, 2), (2, 1)]);
    assert_eq!(site.titles("/api/films").await, FILMS);
}
