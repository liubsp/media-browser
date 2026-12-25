//! Asks the server.

use std::fmt;
use std::time::Duration;

use bytes::Bytes;
use media_browser_api::{
    About, Folder, Found, Home, Item, Refreshed, Removal, Removed, Series, Tile,
};
use reqwest::header::CACHE_CONTROL;
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use url::Url;

/// A server that is there accepts a connection at once.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);

/// The server answers at once, but videos may be filling the line.
const ANSWER_LIMIT: Duration = Duration::from_secs(30);

/// How soon a connection counts as dead while no answer comes, which for a look at the disks may take long.
const ALIVE: Duration = Duration::from_secs(20);

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
}

/// Why there is no answer to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    /// What was asked for isn't there, or no longer.
    Missing,
    /// It can't be deleted, for its disk is away or read-only.
    Refused,
    /// The files aren't those of the question any more, or the question is too old.
    Changed,
    Unreachable,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "it isn't there",
            Self::Refused => "the server refuses",
            Self::Changed => "the files changed",
            Self::Unreachable => "the server can't be reached",
        })
    }
}

impl std::error::Error for Problem {}

type Answer<T> = Result<T, Problem>;

pub struct Picture {
    pub jpeg: Bytes,
    /// Whether its address will never lead to another picture.
    pub is_lasting: bool,
}

/// What to delete.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A film, an episode or a video.
    Item(String),
    Season(String, u16),
    Series(String),
}

impl Target {
    pub fn query(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::Item(id) => vec![("item", id.clone())],
            Self::Season(id, season) => {
                vec![("series", id.clone()), ("season", season.to_string())]
            }
            Self::Series(id) => vec![("series", id.clone())],
        }
    }
}

impl Client {
    pub fn new(server_url: &Url) -> reqwest::Result<Self> {
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_LIMIT)
            .tcp_keepalive(ALIVE)
            .tcp_keepalive_interval(ALIVE)
            .tcp_keepalive_retries(3)
            .build()?;
        let base = server_url.as_str().trim_end_matches('/').to_owned();
        Ok(Self { http, base })
    }

    pub fn address(&self) -> &str {
        &self.base
    }

    /// Whether the server answers, and if not, why.
    pub async fn try_out(&self) -> Result<(), String> {
        let asked = self.request(Method::GET, "about").send().await;
        let answer = asked.and_then(Response::error_for_status);
        answer.map(drop).map_err(|error| told(&error))
    }

    pub async fn home(&self) -> Answer<Home> {
        self.get("home", &[]).await
    }

    pub async fn films(&self) -> Answer<Vec<Tile>> {
        self.get("films", &[]).await
    }

    pub async fn all_series(&self) -> Answer<Vec<Tile>> {
        self.get("series", &[]).await
    }

    pub async fn series(&self, id: &str) -> Answer<Series> {
        self.get(&format!("series/{}", segment(id)?), &[]).await
    }

    pub async fn item(&self, id: &str) -> Answer<Item> {
        self.get(&format!("items/{}", segment(id)?), &[]).await
    }

    pub async fn folder(&self, path: &str) -> Answer<Folder> {
        self.get("folders", &[("path", path.to_owned())]).await
    }

    pub async fn search(&self, words: &str) -> Answer<Found> {
        self.get("search", &[("q", words.to_owned())]).await
    }

    pub async fn tiles(&self, ids: &[String]) -> Answer<Vec<Tile>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.get("tiles", &[("ids", ids.join(","))]).await
    }

    pub async fn about(&self) -> Answer<About> {
        self.get("about", &[]).await
    }

    /// Has the disks looked at, however long that takes. A look under way goes on without us, and the server joins those
    /// who ask meanwhile.
    pub async fn refresh(&self) -> Answer<Refreshed> {
        json(self.request(Method::POST, "refresh")).await
    }

    pub async fn removal(&self, target: &Target) -> Answer<Removal> {
        self.get("removals", &target.query()).await
    }

    /// Without a limit of time: a disk may take long, and the answer must tell what came of it.
    pub async fn remove(&self, target: &Target, token: &str) -> Answer<Removed> {
        let path = format!("removals/{}", segment(token)?);
        json(self.request(Method::DELETE, &path).query(&target.query())).await
    }

    /// `query` as the page's own address has it.
    pub async fn picture(&self, id: &str, shape: &str, query: &str) -> Answer<Picture> {
        let path = format!("art/{}/{}?{query}", segment(id)?, segment(shape)?);
        let answer = send(self.request(Method::GET, &path).timeout(ANSWER_LIMIT)).await?;
        let caching = answer.headers().get(CACHE_CONTROL);
        let is_lasting = caching
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("immutable"));
        let jpeg = answer.bytes().await.map_err(|error| lost(&error))?;
        Ok(Picture { jpeg, is_lasting })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> Answer<T> {
        let request = self.request(Method::GET, path).query(query);
        json(request.timeout(ANSWER_LIMIT)).await
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}/api/{path}", self.base))
    }
}

/// Every id, shape and token is made of these signs. Anything else can't be one, and must not lead to another address.
fn segment(text: &str) -> Answer<&str> {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    let is_one = !text.is_empty() && text.bytes().all(is_plain);
    is_one.then_some(text).ok_or(Problem::Missing)
}

async fn json<T: DeserializeOwned>(request: RequestBuilder) -> Answer<T> {
    let answer = send(request).await?;
    let address = answer.url().clone();
    let bytes = answer.bytes().await.map_err(|error| lost(&error))?;
    serde_json::from_slice(&bytes).map_err(|error| {
        tracing::warn!(
            "the answer of {address} can't be read, is the server of this version? {error}"
        );
        Problem::Unreachable
    })
}

async fn send(request: RequestBuilder) -> Answer<Response> {
    let answer = request.send().await.map_err(|error| lost(&error))?;
    match answer.status() {
        status if status.is_success() => Ok(answer),
        StatusCode::NOT_FOUND => Err(Problem::Missing),
        StatusCode::FORBIDDEN => Err(Problem::Refused),
        StatusCode::CONFLICT => Err(Problem::Changed),
        status => {
            tracing::warn!("{} answers {status}", answer.url());
            Err(Problem::Unreachable)
        }
    }
}

fn lost(error: &reqwest::Error) -> Problem {
    tracing::warn!("the server can't be reached: {}", told(error));
    Problem::Unreachable
}

/// With the causes, the last of which says what is wrong.
fn told(error: &reqwest::Error) -> String {
    let mut words = error.to_string();
    let mut cause = std::error::Error::source(error);
    while let Some(error) = cause {
        words = format!("{words}: {error}");
        cause = error.source();
    }
    words
}
