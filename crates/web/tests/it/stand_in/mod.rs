//! Stands in for the server: answers like it from an invented library, and does what a test tells it to.
//!
//! It has no removal of its own to test: a token is good once, for whatever the question was about, until the files are
//! said to have changed. Other programs steer it by `POST /test` with an [`Order`], and read [`Seen`] by `GET /test`.

pub mod library;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::extract::{Path, Query, RawQuery, Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use axum::http::{Method, StatusCode};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use media_browser_api::{
    API_HEADER, API_VERSION, About, File, Item, Refreshed, Removal, Removed, Source,
};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use self::library::{Library, file};

/// What the next looks at the disks find.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finds {
    /// Two videos, the first time.
    #[default]
    New,
    Nothing,
    /// That film 20 went.
    Gone,
    /// A disk that doesn't answer.
    Attic,
    /// Two of them.
    Disks,
    /// Something new, something gone and a silent disk.
    All,
    /// Fails.
    Broken,
}

/// Everything named is set, the rest stays.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Order {
    pub finds: Option<Finds>,
    /// How long a look takes, in milliseconds.
    look: Option<u64>,
    /// Ends the look that is under way.
    finish: bool,
    /// How many of the next refreshes get no answer at all.
    deaf: Option<usize>,
    /// How long a deletion takes, in milliseconds.
    answer: Option<u64>,
    /// The disk refuses to delete some files.
    refuses: Option<bool>,
    /// As if the server were off: the proxy before it answers in its place.
    away: Option<bool>,
    /// The status of the proxy's answers. With 200 it shows a page of its own.
    proxy: Option<u16>,
    /// Deletes what it is asked to, but the proxy answers, as when the server ends right after.
    lost_deletion: Option<bool>,
    /// As if the server were of this version of the interface.
    version: Option<String>,
    /// Answers something else than what was asked for.
    garbled: Option<bool>,
    /// Takes every request and answers none, until this is over.
    hangs: Option<bool>,
    /// Fails at every deletion.
    breaks: Option<bool>,
    /// From now on it knows no folder, not even the root folders.
    folderless: bool,
    /// The files are others than those a question showed.
    changed: bool,
    /// Another program took one of whatever is asked about, and the library doesn't know yet.
    taken: bool,
    /// Finds this film by itself.
    add: Option<u32>,
    take: Option<String>,
    /// Puts this film, episode or series first among what is new.
    added: Option<String>,
    /// Makes the film with this id another one.
    film: Option<Changes>,
    /// Whether films have pictures.
    art: Option<bool>,
    empty: bool,
    /// Lists the films by title, as the server does; without it they stand in the order of their numbers.
    sort: bool,
    /// The file that can't be read turns out to be a film.
    read: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Changes {
    id: String,
    title: Option<String>,
    text: Option<String>,
    /// Whether its disk is there.
    available: Option<bool>,
}

/// What it was asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Seen {
    /// The query of every deletion that was asked for with a good token.
    pub deleted: Vec<String>,
    /// How many deletions were refused for their token.
    pub refused: usize,
    pub refreshes: usize,
    /// How many looks there were at the disks; refreshes that come meanwhile share one.
    pub looks: usize,
}

struct Inner {
    library: Library,
    seen: Seen,
    finds: Finds,
    look: Duration,
    deaf: usize,
    answer: Duration,
    refuses: bool,
    away: bool,
    proxy: StatusCode,
    lost_deletion: bool,
    version: String,
    garbled: bool,
    hangs: bool,
    breaks: bool,
    folderless: bool,
    taken: bool,
    /// The tokens that are still good, and how many there were.
    tokens: Vec<String>,
    given: usize,
    /// Gives what the look under way found, once it ended.
    looking: Option<watch::Receiver<Option<Refreshed>>>,
    finish: watch::Sender<()>,
}

#[derive(Clone)]
pub struct StandIn {
    inner: Arc<Mutex<Inner>>,
    /// Pictures to show: `wide-0.jpg` and `poster-0.jpg` and so on.
    pictures: Option<PathBuf>,
}

type Answer<T> = Result<Json<T>, StatusCode>;

impl StandIn {
    pub fn new(library: Library) -> Self {
        let inner = Inner {
            library,
            seen: Seen::default(),
            finds: Finds::default(),
            look: Duration::from_millis(300),
            deaf: 0,
            answer: Duration::ZERO,
            refuses: false,
            away: false,
            proxy: StatusCode::BAD_GATEWAY,
            lost_deletion: false,
            version: API_VERSION.to_owned(),
            garbled: false,
            hangs: false,
            breaks: false,
            folderless: false,
            taken: false,
            tokens: Vec::new(),
            given: 0,
            looking: None,
            finish: watch::Sender::new(()),
        };
        Self {
            inner: Arc::new(Mutex::new(inner)),
            pictures: None,
        }
    }

    pub fn with_pictures(mut self, folder: PathBuf) -> Self {
        self.pictures = Some(folder);
        self
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap()
    }

    /// Changes the library, or looks something up in it.
    pub fn library<T>(&self, with: impl FnOnce(&mut Library) -> T) -> T {
        with(&mut self.lock().library)
    }

    pub fn seen(&self) -> Seen {
        self.lock().seen.clone()
    }

    pub fn order(&self, order: Order) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let millis = |time: Option<u64>, now| time.map_or(now, Duration::from_millis);
        inner.finds = order.finds.unwrap_or(inner.finds);
        inner.look = millis(order.look, inner.look);
        inner.answer = millis(order.answer, inner.answer);
        inner.deaf = order.deaf.unwrap_or(inner.deaf);
        inner.refuses = order.refuses.unwrap_or(inner.refuses);
        inner.away = order.away.unwrap_or(inner.away);
        let proxy = order
            .proxy
            .map(|status| StatusCode::from_u16(status).unwrap());
        inner.proxy = proxy.unwrap_or(inner.proxy);
        inner.lost_deletion = order.lost_deletion.unwrap_or(inner.lost_deletion);
        inner.version = order.version.unwrap_or(inner.version.clone());
        inner.garbled = order.garbled.unwrap_or(inner.garbled);
        inner.hangs = order.hangs.unwrap_or(inner.hangs);
        inner.breaks = order.breaks.unwrap_or(inner.breaks);
        inner.folderless |= order.folderless;
        inner.taken |= order.taken;
        if order.finish {
            inner.finish.send_replace(());
        }
        if order.changed {
            inner.tokens.clear();
        }
        if order.empty {
            inner.library = Library::empty();
        }
        if order.sort {
            inner.library.films.sort_by_key(|item| match item {
                Item::Film(film) => film.title.to_lowercase(),
                _ => String::new(),
            });
        }
        if order.read {
            inner.library.read();
        }
        if let Some(number) = order.add {
            inner.library.add(number);
        }
        if let Some(id) = order.added {
            inner.library.added.insert(0, id);
        }
        if let Some(id) = &order.take {
            inner.library.take(id);
        }
        if let Some(Changes {
            id,
            title,
            text,
            available,
        }) = order.film
        {
            let film = inner.library.film(&id);
            film.title = title.unwrap_or_else(|| film.title.clone());
            film.text = text.or(film.text.take()).filter(|text| !text.is_empty());
            film.file.available = available.unwrap_or(film.file.available);
        }
        if let Some(has_art) = order.art {
            for item in &mut inner.library.films {
                if let Item::Film(film) = item {
                    let number = film.file.id.parse().unwrap_or_default();
                    film.art = if has_art {
                        library::film(number).art
                    } else {
                        Default::default()
                    };
                }
            }
        }
    }

    /// Answers there until the runtime ends.
    pub async fn start(&self) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = self.router();
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        address
    }

    pub fn router(&self) -> Router {
        let read = |answer: fn(&Library) -> Response| {
            get(async move |State(this): State<Self>| this.library(|library| answer(library)))
        };
        let api = Router::new()
            .route(
                "/home",
                read(|library| Json(library.home()).into_response()),
            )
            .route(
                "/films",
                read(|library| Json(library.tiles()).into_response()),
            )
            .route(
                "/series",
                read(|library| Json(library.series_tiles()).into_response()),
            )
            .route("/about", read(|_| Json(about()).into_response()))
            .route("/series/{id}", get(Self::series))
            .route("/items/{id}", get(Self::item))
            .route("/folders", get(Self::folder))
            .route("/search", get(Self::search))
            .route("/tiles", get(Self::tiles))
            .route("/art/{id}/{shape}", get(Self::picture))
            .route("/refresh", post(Self::refresh))
            .route("/removals", get(Self::removal))
            .route("/removals/{token}", delete(Self::remove))
            .layer(from_fn_with_state(self.clone(), Self::unless_away));
        Router::new()
            .nest("/api", api)
            .route("/test", get(Self::tell).post(Self::obey))
            .with_state(self.clone())
    }

    async fn unless_away(State(this): State<Self>, request: Request, next: Next) -> Response {
        // Another web program may be behind the proxy, which marks its answers with a header of its own.
        let proxy = || {
            let status = this.lock().proxy;
            (status, [("x-media-browser", "1")], "Not the server\n").into_response()
        };
        if this.lock().away {
            return proxy();
        }
        while this.lock().hangs {
            sleep(Duration::from_millis(20)).await;
        }
        let is_deletion = request.method() == Method::DELETE;
        let mut answer = next.run(request).await;
        if is_deletion && this.lock().lost_deletion {
            return proxy();
        }
        let inner = this.lock();
        if inner.garbled {
            answer = Json("something else").into_response();
        }
        let version = inner.version.parse().unwrap();
        answer.headers_mut().insert(API_HEADER, version);
        answer
    }

    async fn tell(State(this): State<Self>) -> Json<Seen> {
        Json(this.seen())
    }

    async fn obey(State(this): State<Self>, Json(order): Json<Order>) {
        this.order(order);
    }

    async fn series(State(this): State<Self>, Path(id): Path<String>) -> Response {
        let series = this.library(|library| {
            library
                .series
                .iter()
                .find(|series| series.id == id)
                .cloned()
        });
        or_missing(series)
    }

    async fn item(State(this): State<Self>, Path(id): Path<String>) -> Response {
        or_missing(this.library(|library| library.item(&id)))
    }

    async fn folder(State(this): State<Self>, Query(query): Query<Asked>) -> Response {
        if this.lock().folderless {
            return StatusCode::NOT_FOUND.into_response();
        }
        or_missing(this.library(|library| library.folder(&query.path)))
    }

    async fn search(State(this): State<Self>, Query(query): Query<Asked>) -> Response {
        Json(this.library(|library| library.search(&query.q))).into_response()
    }

    async fn tiles(State(this): State<Self>, Query(query): Query<Asked>) -> Response {
        Json(this.library(|library| library.tiles_of(&query.ids))).into_response()
    }

    async fn picture(
        State(this): State<Self>,
        Path((id, shape)): Path<(String, String)>,
        RawQuery(query): RawQuery,
    ) -> Response {
        let number: usize = id
            .trim_matches(|c: char| !c.is_ascii_digit())
            .parse()
            .unwrap_or_default();
        let folder = this.pictures.unwrap_or_default();
        let Ok(jpeg) = std::fs::read(folder.join(format!("{shape}-{}.jpg", number % 8))) else {
            return StatusCode::NOT_FOUND.into_response();
        };
        let is_lasting = query.is_some_and(|query| query.contains("v="));
        let caching = if is_lasting {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        (
            [(CONTENT_TYPE, "image/jpeg"), (CACHE_CONTROL, caching)],
            jpeg,
        )
            .into_response()
    }

    /// Joins the look that is under way, else begins one, which goes on when nobody waits for it any more.
    async fn refresh(State(this): State<Self>) -> Response {
        let ended = {
            let mut inner = this.lock();
            inner.seen.refreshes += 1;
            if inner.deaf > 0 {
                inner.deaf -= 1;
                None
            } else if inner.finds == Finds::Broken {
                return StatusCode::INTERNAL_SERVER_ERROR.into_response();
            } else if let Some(running) = &inner.looking {
                Some(running.clone())
            } else {
                inner.seen.looks += 1;
                let (done, ended) = watch::channel(None);
                inner.looking = Some(ended.clone());
                let (time, mut finish) = (inner.look, inner.finish.subscribe());
                let this = this.clone();
                tokio::spawn(async move {
                    _ = timeout(time, finish.changed()).await;
                    let mut inner = this.lock();
                    inner.looking = None;
                    done.send_replace(Some(inner.found()));
                });
                Some(ended)
            }
        };
        let Some(mut ended) = ended else {
            return std::future::pending().await;
        };
        let found = ended.wait_for(Option::is_some).await.unwrap().clone();
        Json(found).into_response()
    }

    async fn removal(State(this): State<Self>, Query(asked): Query<Asked>) -> Answer<Removal> {
        let mut inner = this.lock();
        let going = inner.going(&asked).ok_or(StatusCode::NOT_FOUND)?;
        if !going.iter().all(|going| going.deletable) {
            return Err(StatusCode::FORBIDDEN);
        }
        inner.given += 1;
        let token = format!("token-{}", inner.given);
        inner.tokens.push(token.clone());
        // A season has more than the question names.
        let names = [
            "notes.txt",
            "Harbour.Lights.S02.2160p.WEB-DL.DDP5.1.Atmos.DV.HDR10.H.265-GROUP (behind the scenes with the crew).jpg",
            "poster.jpg",
        ];
        let extras = if asked.season.is_some() { 5 } else { 2 };
        Ok(Json(Removal {
            title: None,
            videos: going.len() - usize::from(inner.taken),
            subtitles: 1,
            extras,
            extra_names: names
                .iter()
                .take(extras)
                .map(|name| (*name).to_owned())
                .collect(),
            bytes: going.iter().map(|going| going.size_bytes).sum(),
            others_stay: asked.season.is_none() && asked.series.is_some(),
            token,
        }))
    }

    async fn remove(
        State(this): State<Self>,
        Path(token): Path<String>,
        Query(asked): Query<Asked>,
        RawQuery(query): RawQuery,
    ) -> Answer<Removed> {
        let (going, answer, refuses) = {
            let mut inner = this.lock();
            if inner.breaks {
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
            let going = inner.going(&asked).ok_or(StatusCode::NOT_FOUND)?;
            let Some(at) = inner.tokens.iter().position(|known| *known == token) else {
                inner.seen.refused += 1;
                return Err(StatusCode::CONFLICT);
            };
            inner.tokens.remove(at);
            inner.seen.deleted.push(query.unwrap_or_default());
            (going, inner.answer, inner.refuses)
        };
        sleep(answer).await;
        // The disk keeps the last one, or half of what is more.
        let kept = if refuses { going.len().div_ceil(2) } else { 0 };
        let (gone, kept) = going.split_at(going.len() - kept);
        let mut inner = this.lock();
        for file in gone {
            inner.library.take(&file.id);
        }
        Ok(Json(Removed {
            deleted: gone.len(),
            refused: kept.iter().map(|file| file.name.clone()).collect(),
        }))
    }
}

impl Inner {
    fn found(&mut self) -> Refreshed {
        let (mut added, mut gone) = (0, 0);
        let library = &mut self.library;
        if matches!(self.finds, Finds::New | Finds::All) && library.item("3001").is_none() {
            library.add(3002);
            library.add(3001);
            added = 2;
        }
        if matches!(self.finds, Finds::Gone | Finds::All) && library.item("20").is_some() {
            library.take("20");
            gone = 1;
        }
        let silent: &[&str] = match self.finds {
            Finds::Attic | Finds::All => &["Attic"],
            Finds::Disks => &["Attic", "Cellar"],
            _ => &[],
        };
        Refreshed {
            added,
            gone,
            silent: silent.iter().map(|&name| name.to_owned()).collect(),
        }
    }

    /// The files a question is about.
    fn going(&self, asked: &Asked) -> Option<Vec<File>> {
        let going: Vec<_> = if let Some(id) = &asked.item {
            self.library.item(id).iter().map(file).cloned().collect()
        } else {
            let series = self
                .library
                .series
                .iter()
                .find(|series| Some(&series.id) == asked.series.as_ref())?;
            let seasons = series
                .seasons
                .iter()
                .filter(|season| asked.season.is_none_or(|number| season.number == number));
            seasons
                .flat_map(|season| &season.episodes)
                .map(|episode| episode.file.clone())
                .collect()
        };
        (!going.is_empty()).then_some(going)
    }
}

/// All queries there are.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Asked {
    path: String,
    q: String,
    ids: String,
    item: Option<String>,
    series: Option<String>,
    season: Option<u16>,
}

fn or_missing(found: Option<impl Serialize>) -> Response {
    found.map_or_else(
        || StatusCode::NOT_FOUND.into_response(),
        |found| Json(found).into_response(),
    )
}

fn about() -> About {
    About {
        sources: vec![Source {
            name: "TMDB".to_owned(),
            url: "https://www.themoviedb.org".to_owned(),
            notice: "This product uses the TMDB API but is not endorsed or certified by TMDB."
                .to_owned(),
        }],
    }
}
