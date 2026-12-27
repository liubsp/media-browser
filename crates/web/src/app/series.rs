//! The page of a series.

use std::cmp::Reverse;

use media_browser_api::{Episode, Place, Season, Series, TileKind};
use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::error::redirect;
use topcoat::router::{page as route_page, path_param};
use topcoat::view::{View, view};

use super::parts::{Card, Heading, Shape, about, address, page, page_heading, row, up};
use super::{Web, words};
use crate::played::played;

path_param!(pub id);

#[route_page("/series/{id}")]
pub async fn series_page(cx: &Cx) -> Result<impl View> {
    let web: &Web = context(cx);
    let series = web.client.series(id(cx)).await?;
    if series.id != id(cx) {
        return Err(redirect(address(TileKind::Series, &series.id)).into());
    }
    let episodes = || series.seasons.iter().flat_map(|season| &season.episodes);
    // The one opened last on this device, else the first one, before which the specials stand.
    let last = played(cx)
        .into_iter()
        .find(|id| episodes().any(|episode| episode.file.id == *id));
    let start = last.map(|id| (id, "last")).or_else(|| {
        let first = episodes().find(|episode| episode.place.season > 0);
        let first = first.or_else(|| episodes().next())?;
        Some((first.file.id.clone(), ""))
    });
    let number = episodes().count();
    let heading = Heading {
        title: series.title.clone(),
        meta: meta(&series, number),
        text: String::new(),
    };
    let delete = series
        .deletable
        .then(|| format!("/series/{}/delete", series.id));
    let title = series.title.clone();
    let more = more(&series);
    let rows = series.seasons.into_iter().map(|season| {
        let id = format!("season-{}", season.number);
        (id, season_title(&season), cards(season, start.as_ref()))
    });
    let rows: Vec<_> = rows.collect();
    Ok(view! {
        page(
            title: title.clone(),
            up(address: "/series", name: "Series", delete: delete)
            page_heading(own: heading, over: title)
            <main>
                about(text: series.text, more: more)
                for (id, title, cards) in rows {
                    row(id: id, title: title, shape: Shape::Wide, cards: cards)
                }
            </main>
        )
    })
}

/// The episode that comes after this one, over the end of a season too; one of the specials after a special only.
pub fn after<'a>(series: &'a Series, episode: &Episode) -> Option<&'a Episode> {
    let numbers = |place: &Place| {
        let season = place.season;
        let all = place.episodes.iter().map(move |number| (season, *number));
        all.collect::<Vec<_>>()
    };
    let is_special = |place: &Place| place.season == 0;
    let end = numbers(&episode.place).into_iter().max()?;
    let episodes = series.seasons.iter().flat_map(|season| &season.episodes);
    let later = episodes.filter_map(|other| {
        let numbers = numbers(&other.place);
        let new = numbers
            .iter()
            .copied()
            .filter(|number| *number > end)
            .min()?;
        let is_alike = is_special(&other.place) == is_special(&episode.place);
        is_alike.then(|| (new, numbers.into_iter().min(), other))
    });
    // Of several files with that episode, rather one whose disk is there, then the one that repeats least.
    let order =
        |(new, begin, other): &(_, _, &Episode)| (*new, !other.file.available, Reverse(*begin));
    later.min_by_key(order).map(|(_, _, other)| other)
}

fn meta(series: &Series, episodes: usize) -> String {
    let parts = [
        series.year.map(|year| year.to_string()),
        Some(words::count(series.seasons.len(), "season", "seasons")),
        Some(words::count(episodes, "episode", "episodes")),
        (!series.badges.is_empty()).then(|| series.badges.join(" ")),
        series.rating.map(words::rating),
        (!series.genres.is_empty()).then(|| series.genres.join(", ")),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// How it goes on, and who made it.
fn more(series: &Series) -> Option<String> {
    let next = series.next_aired.as_deref().and_then(words::date_to_come);
    let next = next.map(|date| format!("Next episode on {date}"));
    let parts = [
        next.or_else(|| series.has_ended.then(|| "Ended".to_owned())),
        words::people("Created by", &series.creators, &series.actors),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// With the name a season has of its own, which often is just "Season 2" in some language.
fn season_title(season: &Season) -> String {
    let plain = words::season(season.number);
    match &season.title {
        Some(title) if season.number == 0 || title.contains(&season.number.to_string()) => {
            title.clone()
        }
        Some(title) => format!("{plain} · {title}"),
        None => plain,
    }
}

fn cards(season: Season, start: Option<&(String, &'static str)>) -> Vec<Card> {
    let cards = season.episodes.into_iter().map(|episode| Card {
        address: address(TileKind::Episode, &episode.file.id),
        title: words::titled(&episode.place, episode.title.as_deref()),
        time: episode
            .file
            .duration_seconds
            .map(words::duration)
            .unwrap_or_default(),
        badges: episode.file.badges,
        is_away: !episode.file.available,
        text: episode.text.unwrap_or_default(),
        start: start.and_then(|(id, how)| (*id == episode.file.id).then_some(*how)),
        id: episode.file.id,
        art: episode.art,
        ..Card::default()
    });
    cards.collect()
}
