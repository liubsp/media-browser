//! Opening a video in the player of the device.

use media_browser_api::Item;
use serde_json::json;
use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::content::Json;
use topcoat::router::header::{ACCEPT, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION};
use topcoat::router::request::headers;
use topcoat::router::response::{IntoResponse, Response};
use topcoat::router::{StatusCode, path_param, route};

use super::{Web, words};
use crate::device::Visitor;
use crate::{played, player};

path_param!(id);

/// Remembers the video as played before anything opens. `open.js` asks for the link as JSON and stays on the page;
/// without it the browser is led to the player. On a computer that link is this same address with the ending of a playlist,
/// which then holds the video's own link.
#[route(GET "/play/{id}")]
pub async fn play_route(cx: &Cx) -> Result<Response> {
    let web: &Web = context(cx);
    let id = id(cx);
    let playlist_of = id.strip_suffix(player::PLAYLIST); // Topcoat's routes know no endings
    let item = web.client.item(playlist_of.unwrap_or(id)).await?;
    let mut file = words::file(&item).clone();
    if let Some(relay) = &web.relay {
        file.url = relay.link(&file.url);
    }
    let title = words::player_title(&item);
    let caching = (CACHE_CONTROL, "no-store".to_owned());
    if playlist_of.is_some() {
        let kind = (CONTENT_TYPE, "application/xspf+xml".to_owned());
        let name = (CONTENT_DISPOSITION, player::saved_as(&title));
        return ([caching, kind, name], player::playlist(&file.url, &title)).into_response(cx);
    }
    let visitor = Visitor::of(cx);
    let link = player::link(visitor.device, visitor.player, &file, &title);
    let series = match &item {
        Item::Episode(episode) => Some(&*episode.place.series_id),
        _ => None,
    };
    played::remember(cx, &file.id, series);
    if wants_json(cx) {
        return ([caching], Json(json!({ "link": link }))).into_response(cx);
    }
    // Not by `see_other`, which may write a link differently.
    (StatusCode::SEE_OTHER, [caching, (LOCATION, link)]).into_response(cx)
}

/// Whether one of our scripts asks, not the browser itself.
pub fn wants_json(cx: &Cx) -> bool {
    let accepted = headers(cx)
        .get(ACCEPT)
        .and_then(|kinds| kinds.to_str().ok());
    accepted.is_some_and(|kinds| kinds.contains("application/json"))
}
