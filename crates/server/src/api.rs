//! The JSON for the web pages. No answer waits for a media disk, for TMDB or for ffmpeg: it tells what is known, and
//! opening a page asks for a look at the disks in the background. Only what is about deleting asks the disks itself.

mod answers;
mod removals;

use std::sync::{Arc, Mutex, PoisonError};

use axum::extract::{Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::map_response;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post};
use axum::{Json, Router};
use media_browser_api::{
    API_HEADER, API_VERSION, About, Found, Home, Item, MOST_TILES, Refreshed, Series, Source, Tile,
    WIDTHS,
};
use serde::Deserialize;
use tokio::sync::watch;
use tokio::task::spawn_blocking;
use url::Url;

use self::removals::Questions;
use crate::artwork::{Key, Stored, wide_enough};
use crate::library::Library;
use crate::metadata::Metadata;

/// What the answers are made from.
#[derive(Clone)]
pub struct Api {
    library: Library,
    metadata: Metadata,
    public_url: Url,
    /// The look at the disks under way that somebody asked for.
    look: Arc<Mutex<Option<watch::Receiver<Option<Refreshed>>>>>,
    questions: Arc<Questions>,
}

impl Api {
    pub fn new(library: Library, metadata: Metadata, public_url: Url) -> Self {
        Self {
            library,
            metadata,
            public_url,
            look: Arc::default(),
            questions: Arc::default(),
        }
    }

    pub fn router(self) -> Router {
        Router::new()
            .route("/api/home", get(home))
            .route("/api/films", get(films))
            .route("/api/series", get(all_series))
            .route("/api/series/{id}", get(series))
            .route("/api/items/{id}", get(item))
            .route("/api/folders", get(folder))
            .route("/api/search", get(search))
            .route("/api/tiles", get(tiles))
            .route("/api/art/{id}/{shape}", get(art))
            .route("/api/refresh", post(refresh))
            .route("/api/about", get(about))
            .route("/api/removals", get(removals::question))
            .route("/api/removals/{token}", delete(removals::answer))
            // Unknown addresses are answered here too, and not by the whole server, whose answers aren't marked.
            .route("/api/", any(StatusCode::NOT_FOUND))
            .route("/api/{*unknown}", any(StatusCode::NOT_FOUND))
            .route_layer(map_response(marked))
            .with_state(self)
    }
}

async fn marked(mut answer: Response) -> Response {
    let version = HeaderValue::from_static(API_VERSION);
    answer.headers_mut().insert(API_HEADER, version);
    answer
}

async fn home(State(api): State<Api>) -> Json<Home> {
    api.library.look_soon();
    let mut films = api.library.films();
    films.truncate(MOST_TILES);
    let mut series = api.library.series();
    let added = api.library.recently_added(MOST_TILES);
    let added = added.iter().map(|item| {
        let of = item
            .series
            .and_then(|id| series.iter().find(|s| s.id == id));
        of.map_or_else(|| api.tile(item), |series| api.series_tile(series))
    });
    let recently_added = added.collect();
    series.truncate(MOST_TILES);
    Json(Home {
        recently_added,
        films: api.tiles_of(&films),
        series: api.tiles_of_series(&series),
    })
}

async fn films(State(api): State<Api>) -> Json<Vec<Tile>> {
    api.library.look_soon();
    Json(api.tiles_of(&api.library.films()))
}

async fn all_series(State(api): State<Api>) -> Json<Vec<Tile>> {
    api.library.look_soon();
    Json(api.tiles_of_series(&api.library.series()))
}

async fn series(
    State(api): State<Api>,
    Path(id): Path<String>,
) -> Result<Json<Series>, StatusCode> {
    api.library.look_soon();
    let id = id.parse().map_err(|_| StatusCode::NOT_FOUND)?;
    let series = api.library.series_by_id(&id).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(api.series(&series)))
}

async fn item(State(api): State<Api>, Path(id): Path<String>) -> Result<Json<Item>, StatusCode> {
    api.library.look_soon();
    let id = id.parse().map_err(|_| StatusCode::NOT_FOUND)?;
    let item = api.library.item(&id).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(api.item(&item)))
}

#[derive(Deserialize)]
struct AtPath {
    #[serde(default)]
    path: String,
}

async fn folder(
    State(api): State<Api>,
    Query(asked): Query<AtPath>,
) -> Result<Json<media_browser_api::Folder>, StatusCode> {
    api.library.look_soon();
    let folder = api.library.folder(&asked.path);
    Ok(Json(api.folder(folder.ok_or(StatusCode::NOT_FOUND)?)))
}

#[derive(Deserialize)]
struct Words {
    #[serde(default)]
    q: String,
}

async fn search(State(api): State<Api>, Query(asked): Query<Words>) -> Json<Found> {
    api.library.look_soon();
    let found = api.library.search(&asked.q);
    Json(Found {
        films: api.tiles_of(&found.films),
        series: api.tiles_of_series(&found.series),
        episodes: api.tiles_of(&found.episodes),
    })
}

#[derive(Deserialize)]
struct Ids {
    #[serde(default)]
    ids: String,
}

async fn tiles(State(api): State<Api>, Query(asked): Query<Ids>) -> Json<Vec<Tile>> {
    let mut tiles: Vec<Tile> = Vec::new();
    for id in asked.ids.split(',').take(MOST_TILES) {
        // An old id leads to the same tile as the present one, which a list holds once.
        if let Some(tile) = api.tile_by_id(id.trim())
            && !tiles.iter().any(|known| known.id == tile.id)
        {
            tiles.push(tile);
        }
    }
    Json(tiles)
}

#[derive(Deserialize)]
struct Size {
    w: Option<u32>,
    v: Option<String>,
}

async fn art(
    State(api): State<Api>,
    Path((id, shape)): Path<(String, String)>,
    Query(asked): Query<Size>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let art = api.art_by_id(&id).ok_or(StatusCode::NOT_FOUND)?;
    let chosen = match shape.as_str() {
        "poster" => art.poster,
        "wide" => art.wide,
        _ => None,
    };
    let (key, stored) = chosen.ok_or(StatusCode::NOT_FOUND)?;
    let [.., widest] = WIDTHS;
    let width = wide_enough(asked.w.unwrap_or(widest));
    let tag = format!("\"{}-{width}\"", stored.version);
    // The address of this very picture, which never becomes another.
    let caching = if asked.v.as_deref() == Some(&stored.version) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let about = [(ETAG, tag.clone()), (CACHE_CONTROL, caching.to_owned())];
    let known = headers.get_all(IF_NONE_MATCH).iter();
    let mut known = known.filter_map(|tags| tags.to_str().ok());
    if known.any(|tags| tags == "*" || tags.contains(&tag)) {
        return Ok((StatusCode::NOT_MODIFIED, about).into_response());
    }
    let bytes = api.read(key, stored, width).await.map_err(|error| {
        tracing::warn!("a picture can't be read: {error}");
        StatusCode::NOT_FOUND
    })?;
    Ok((about, [(CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

impl Api {
    async fn read(&self, key: Key, stored: Stored, width: u32) -> std::io::Result<Vec<u8>> {
        let artwork = Arc::clone(self.metadata.artwork());
        spawn_blocking(move || artwork.read(&key, &stored, width)).await?
    }
}

async fn refresh(State(api): State<Api>) -> Result<Json<Refreshed>, StatusCode> {
    let mut look = {
        let mut look = api.look.lock().unwrap_or_else(PoisonError::into_inner);
        let running = look
            .as_ref()
            .filter(|running| running.has_changed().is_ok());
        match running {
            Some(running) => running.clone(),
            None => {
                let (done, running) = watch::channel(None);
                *look = Some(running.clone());
                let looked = api.library.look_now();
                // Goes on if whoever asked goes away, for those who joined.
                tokio::spawn(async move {
                    let looked = looked.await;
                    done.send_replace(Some(Refreshed {
                        added: looked.came,
                        gone: looked.went,
                        silent: looked.silent,
                    }));
                });
                running
            }
        }
    };
    let done = look.wait_for(Option::is_some).await;
    let done = done.map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let refreshed = done.clone().ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(refreshed))
}

/// TMDB's terms of use ask for these words and a link.
async fn about(State(api): State<Api>) -> Json<About> {
    let tmdb = api.metadata.has_provider().then(|| Source {
        name: "TMDB".to_owned(),
        url: "https://www.themoviedb.org".to_owned(),
        notice: "This product uses the TMDB API but is not endorsed or certified by TMDB."
            .to_owned(),
    });
    Json(About {
        sources: tmdb.into_iter().collect(),
    })
}
