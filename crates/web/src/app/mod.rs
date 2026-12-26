//! The pages, and what goes with every answer.

mod assets;
mod delete;
mod folders;
mod letters;
mod listing;
mod more;
mod parts;
mod play;
mod refresh;
mod series;
mod video;
mod words;

use std::convert::Infallible;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::{Request, Response as HttpResponse};
use media_browser_api::Removed;
use media_browser_program::serve::Answers;
use moka::sync::Cache;
use topcoat::Result;
use topcoat::context::{ContextMap, Cx};
use topcoat::cookie::CookieLayer;
use topcoat::router::error::{BadRequestError, MethodNotAllowedError, NotFoundError};
use topcoat::router::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, ETAG, HeaderName, HeaderValue,
    IF_NONE_MATCH, ORIGIN, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use topcoat::router::request::{headers, method};
use topcoat::router::response::{IntoResponse, Response};
use topcoat::router::{Body, Layer, LayerFuture, Method, Next, Path, Router, StatusCode, to_bytes};
use topcoat::view::{ViewExt, view};

use self::parts::{message, page, up};
use crate::artwork_cache::ArtworkCache;
use crate::client::{Client, Problem};
use crate::relay::{self, Relay};

/// What all pages share.
pub struct Web {
    client: Client,
    artwork: ArtworkCache,
    relay: Option<Relay>,
    /// Of deletions the disk refused in part, by the query of their question.
    outcomes: Cache<String, Outcome>,
}

#[derive(Clone)]
struct Outcome {
    removed: Removed,
    /// The page to go on to.
    after: String,
}

impl Web {
    pub fn new(client: Client, relay: Option<Relay>) -> Self {
        let outcomes = Cache::builder().max_capacity(100);
        Self {
            client,
            artwork: ArtworkCache::new(),
            relay,
            outcomes: outcomes.time_to_live(Duration::from_secs(3600)).build(),
        }
    }
}

/// The TV app takes an answer without it for one of something else, such as a proxy whose web program is gone.
const OURS: HeaderName = HeaderName::from_static("x-media-browser");

/// Browsers load from this program alone. The icons are pictures inside the stylesheet.
const POLICY: &str = "default-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'self'; \
                      frame-ancestors 'none'; object-src 'none'";

pub fn service(web: Web) -> impl Answers {
    let videos = web.relay.is_some().then(|| web.client.clone());
    let router = router(web);
    tower::service_fn(move |request: Request<Incoming>| {
        let router = router.clone();
        let videos = videos.clone().filter(|_| relay::is_video(&request));
        async move {
            let mut answer: HttpResponse<Body> = if is_unasked(&request) {
                let mut answer =
                    HttpResponse::new(Body::from("Only the pages here may send this.\n"));
                *answer.status_mut() = StatusCode::FORBIDDEN;
                answer
            } else if let Some(client) = videos {
                relay::pass_on(&client, &request).await.map(Body::new)
            } else {
                router.handle(request.map(Body::new)).await
            };
            for (name, value) in [
                (OURS, "1"),
                (CONTENT_SECURITY_POLICY, POLICY),
                // `focus.js` goes by the page before, and other sites learn nothing.
                (REFERRER_POLICY, "same-origin"),
                (X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ] {
                answer
                    .headers_mut()
                    .insert(name, HeaderValue::from_static(value));
            }
            Ok::<_, Infallible>(answer)
        }
    })
}

/// Whether it changes something without saying where it comes from. Every browser says so, and Topcoat refuses those that
/// come from elsewhere, but not those that say nothing.
fn is_unasked(request: &Request<Incoming>) -> bool {
    let is_safe = matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    let says = |name| request.headers().contains_key(name);
    !is_safe && !says(ORIGIN) && !says(HeaderName::from_static("sec-fetch-site"))
}

fn router(web: Web) -> Router {
    Router::builder()
        .page(listing::home_page)
        .page(listing::films_page)
        .page(listing::all_series_page)
        .page(listing::search_page)
        .page(series::series_page)
        .page(video::film_page)
        .page(video::episode_page)
        .page(video::other_page)
        .page(folders::roots_page)
        .page(folders::folder_page)
        .page(more::more_page)
        .route(more::choose_route)
        .page(delete::choice_page)
        .page(delete::question_page)
        .route(delete::delete_route)
        .page(delete::left_page)
        .route(play::play_route)
        .route(refresh::refresh_route)
        .route(assets::style_route)
        .route(assets::open_route)
        .route(assets::focus_route)
        .route(assets::library_route)
        .route(assets::question_route)
        .route(assets::icon_route)
        .route(assets::icon_for_ios_route)
        .route(assets::manifest_route)
        .route(assets::art_route)
        // The last one is the outermost.
        .layer(Pages)
        .layer(CookiesEverywhere)
        .with(web)
        .build()
}

/// Topcoat's own runs only where there is a page, but the page that says there is none reads cookies too.
struct CookiesEverywhere;

impl Layer for CookiesEverywhere {
    fn path(&self) -> Option<&Path> {
        None
    }

    fn context(&self) -> ContextMap {
        CookieLayer.context()
    }

    fn handle<'a>(&'a self, cx: &'a Cx, body: Body, next: Next<'a>) -> LayerFuture<'a> {
        CookieLayer.handle(cx, body, next)
    }
}

/// Turns problems into pages, and lets browsers keep pages but ask each time whether they are still right.
struct Pages;

impl Layer for Pages {
    fn path(&self) -> Option<&Path> {
        None
    }

    fn handle<'a>(&'a self, cx: &'a Cx, body: Body, next: Next<'a>) -> LayerFuture<'a> {
        Box::pin(async move {
            match next.run(cx, body).await {
                Ok(answer) => unless_known(cx, answer).await,
                Err(error) => match Wrong::of(&error) {
                    Some(wrong) => wrong.page(cx).await,
                    None => Err(error),
                },
            }
        })
    }
}

/// Adds the page's fingerprint, and leaves the page out where the browser has it already.
async fn unless_known(cx: &Cx, answer: Response) -> Result<Response> {
    let is_page = answer.status() == StatusCode::OK
        && answer
            .headers()
            .get(CONTENT_TYPE)
            .is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"))
        && !answer.headers().contains_key(CACHE_CONTROL);
    if !is_page {
        return Ok(answer);
    }
    let (mut parts, body) = answer.into_parts();
    let html = to_bytes(body, usize::MAX).await?;
    let tag = format!("W/\"{}\"", &blake3::hash(&html).to_hex()[..32]);
    let is_known = headers(cx)
        .get(IF_NONE_MATCH)
        .is_some_and(|known| known == tag.as_str());
    parts.headers.insert(ETAG, HeaderValue::from_str(&tag)?);
    parts
        .headers
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    if is_known && matches!(*method(cx), Method::GET | Method::HEAD) {
        parts.status = StatusCode::NOT_MODIFIED;
        return Ok(Response::from_parts(parts, Body::empty()));
    }
    Ok(Response::from_parts(parts, Body::from(html)))
}

/// Why there is a message in place of a page.
#[derive(Clone, Copy)]
enum Wrong {
    Problem(Problem),
    /// No page has this address.
    Nowhere,
    /// The request itself makes no sense.
    Senseless(StatusCode),
}

impl Wrong {
    /// `None` for what isn't wrong, such as being led to another page.
    fn of(error: &topcoat::Error) -> Option<Self> {
        if let Some(problem) = error.downcast_ref::<Problem>() {
            Some(Self::Problem(*problem))
        } else if error.is::<NotFoundError>() {
            Some(Self::Nowhere)
        } else if error.is::<BadRequestError>() {
            Some(Self::Senseless(StatusCode::BAD_REQUEST))
        } else if error.is::<MethodNotAllowedError>() {
            Some(Self::Senseless(StatusCode::METHOD_NOT_ALLOWED))
        } else {
            None
        }
    }

    async fn page(self, cx: &Cx) -> Result<Response> {
        let (status, title, text) = match self {
            Self::Problem(Problem::Missing) => (
                StatusCode::NOT_FOUND,
                "It isn't there any more",
                "It was deleted or moved, or its disk was taken out of the library.",
            ),
            Self::Problem(Problem::Refused) => (
                StatusCode::FORBIDDEN,
                "This can't be deleted now",
                "Its disk is offline, or the server may only read from it.",
            ),
            Self::Problem(Problem::Changed) => (
                StatusCode::CONFLICT,
                "The files changed",
                "Nothing was done. Go back and look again.",
            ),
            Self::Problem(Problem::Unreachable) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "The library can't be reached",
                "The server with the videos doesn't answer. This page goes on by itself once it does.",
            ),
            // `open.js` asks on where the status says that the server is away, and shows these pages at any other.
            Self::Problem(Problem::OtherVersion) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "The server and these pages are of different versions",
                "Update both programs, media-browser-server and media-browser-web, to the same version.",
            ),
            Self::Problem(Problem::Unclear) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "The server's answer can't be understood",
                "Something is wrong with the server or with these pages. The logs of both programs say more.",
            ),
            Self::Nowhere => (
                StatusCode::NOT_FOUND,
                "There is no such page",
                "The address may be mistyped.",
            ),
            Self::Senseless(status) => (
                status,
                "That didn't work",
                "The page sent something that can't be understood. Go back and try again.",
            ),
        };
        let is_gone = matches!(self, Self::Problem(Problem::Missing));
        let is_retried = matches!(self, Self::Problem(Problem::Unreachable));
        let page = view! {
            page(
                title: title,
                is_gone: is_gone,
                up(address: "/", name: "Home")
                message(title: title, text: text, is_retried: is_retried)
            )
        };
        let mut answer = page.single().await?.into_response(cx)?;
        *answer.status_mut() = status;
        let caching = [(CACHE_CONTROL, "no-store")];
        (caching, answer).into_response(cx)
    }
}
