//! Home, all films, all series, and what a search finds.

use std::collections::HashSet;

use media_browser_api::{MOST_TILES, Tile};
use tokio::try_join;
use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::{page as route_page, query_params};
use topcoat::view::{View, component, view};

use super::Web;
use super::letters::{letters, mark_letters};
use super::parts::{
    Card, Entry, Heading, Shape, grid, menu, message, page, page_heading, row, tile_heading,
};
use super::words;
use crate::played::played;

#[route_page("/")]
pub async fn home_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let played = played(cx);
    let (home, played, about) = try_join!(
        web.client.home(),
        web.client.tiles(&played),
        web.client.about()
    )?;
    // Of a series only the episode opened last: those of one evening would fill the row.
    let mut known = HashSet::new();
    let is_first = |tile: &Tile| match &tile.episode {
        Some(place) => known.insert(place.series_id.clone()),
        None => true,
    };
    let played = played.into_iter().filter(is_first).collect();
    let more = |tiles: &Vec<Tile>, all| (tiles.len() == MOST_TILES).then_some(all);
    let all_films = more(&home.films, ("/films", "All films"));
    let all_series = more(&home.series, ("/series", "All series"));
    let rows = [
        ("played", "Recently played", Shape::Wide, played, None),
        (
            "added",
            "Recently added",
            Shape::Wide,
            home.recently_added,
            None,
        ),
        ("films", "Films", Shape::Poster, home.films, all_films),
        ("series", "Series", Shape::Poster, home.series, all_series),
    ];
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|(_, _, _, tiles, _)| !tiles.is_empty())
        .map(|(id, title, shape, tiles, all)| {
            let cards: Vec<Card> = tiles.into_iter().map(Card::new).collect();
            (id, title, shape, cards, all)
        })
        .collect();
    let notices: Vec<String> = about
        .sources
        .into_iter()
        .map(|source| source.notice)
        .collect();
    let first = rows.first().and_then(|(_, _, _, cards, _)| cards.first());
    let first = first.map(Card::heading);
    Ok(view! {
        page(
            title: "Home",
            menu(at: Entry::Home)
            if let Some(first) = first {
                tile_heading(first: first)
                <main>
                    for (id, title, shape, cards, all) in rows {
                        row(id: id, title: title, shape: shape, cards: cards, all: all)
                    }
                    if !notices.is_empty() {
                        <p class="source">(notices.join(" "))</p>
                    }
                </main>
            } else {
                nothing_yet(what: "videos")
            }
        )
    })
}

#[component]
async fn nothing_yet(cx: &Cx, what: &str) -> Result<impl View> {
    Ok(view! {
        message(
            title: format!("No {what} yet"),
            text: "Add a folder with videos on the server, and they appear here by themselves.",
        )
    })
}

#[route_page("/films")]
pub async fn films_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let films = web.client.films().await?;
    // Some may be videos of unknown kind.
    let has_others = films
        .iter()
        .any(|tile| tile.kind != media_browser_api::TileKind::Film);
    let meta = if has_others {
        words::count(films.len(), "video", "videos")
    } else {
        words::count(films.len(), "film", "films")
    };
    Ok(view! {
        all(at: Entry::Films, title: "Films", what: "films", meta: meta, tiles: films)
    })
}

#[route_page("/series")]
pub async fn all_series_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let series = web.client.all_series().await?;
    let meta = words::count(series.len(), "series", "series");
    Ok(view! {
        all(at: Entry::Series, title: "Series", what: "series", meta: meta, tiles: series)
    })
}

#[component]
async fn all(
    cx: &Cx,
    at: Entry,
    title: &str,
    what: &str,
    meta: String,
    tiles: Vec<Tile>,
) -> Result<impl View> {
    let mut cards: Vec<Card> = tiles.into_iter().map(Card::new).collect();
    let jumps = mark_letters(&mut cards);
    let own = Heading {
        title: title.to_owned(),
        meta,
        ..Heading::default()
    };
    Ok(view! {
        page(
            title: title,
            menu(at: at)
            if cards.is_empty() {
                nothing_yet(what: what)
            } else {
                page_heading(own: own)
                <main class=((!jumps.is_empty()).then_some("lettered"))>
                    grid(id: "grid", cards: cards)
                    letters(jumps: jumps)
                </main>
            }
        )
    })
}

#[query_params]
struct Asked {
    q: Option<String>,
}

#[route_page("/search")]
pub async fn search_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let asked = query_params::<Asked>(cx)
        .ok()
        .and_then(|asked| asked.q.clone());
    let words = asked.unwrap_or_default().trim().to_owned();
    let found = if words.is_empty() {
        Default::default()
    } else {
        web.client.search(&words).await?
    };
    let plain = found.films.into_iter().chain(found.series).map(Card::new);
    let mut cards: Vec<Card> = plain
        .chain(found.episodes.into_iter().map(Card::found))
        .collect();
    if let Some(first) = cards.first_mut() {
        first.start = Some("");
    }
    let is_empty = cards.is_empty() && !words.is_empty();
    Ok(view! {
        page(
            title: "Search",
            menu(at: Entry::Search)
            <main>
                <form class="search" data-row="" role="search" id="search">
                    <input type="search" name="q" aria-label="Search" value=(words.clone()) autocomplete="off">
                    <button class="button">"Search"</button>
                </form>
                if is_empty {
                    <p class="nothing">"Nothing found for “" (words) "”"</p>
                }
                grid(id: "found", cards: cards)
            </main>
        )
    })
}
