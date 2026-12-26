//! Asks the server.

use std::fmt;
use std::time::Duration;

use bytes::Bytes;
use media_browser_api::{
    API_HEADER, API_VERSION, About, Folder, Found, Home, Item, Refreshed, Removal, Removed, Series,
    Tile,
};
use reqwest::header::{ACCEPT_ENCODING, CACHE_CONTROL, HeaderMap, HeaderValue};
use reqwest::{Method, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use tokio::time::timeout;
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
    /// Nobody answers, or something else in the server's place.
    Unreachable,
    /// The server is of another version than these pages.
    OtherVersion,
    /// The server's answer makes no sense here.
    Unclear,
}

impl Problem {
    /// Whether the server may have done what it was asked all the same.
    pub fn leaves_open(self) -> bool {
        matches!(self, Self::Unreachable | Self::OtherVersion | Self::Unclear)
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "it isn't there",
            Self::Refused => "the server refuses",
            Self::Changed => "the files changed",
            Self::Unreachable => "the server can't be reached",
            Self::OtherVersion => "the server is of another version",
            Self::Unclear => "the server's answer can't be understood",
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

    /// Whether the server answers as these pages need it, and if not, why.
    pub async fn try_out(&self) -> Result<(), String> {
        let asked = self.request(Method::GET, "about").send().await;
        let answer = asked.map_err(|error| told(&error))?;
        let answer = from_server(answer).map_err(|(_, why)| why)?;
        answer
            .error_for_status()
            .map(drop)
            .map_err(|error| told(&error))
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

    /// A video, or a file with subtitles beside it, by the path of its link: the server's answer as it is, whose content
    /// may take hours.
    pub async fn video(
        &self,
        method: Method,
        path: &str,
        mut headers: HeaderMap,
    ) -> Answer<Response> {
        let (id, _) = path
            .strip_prefix("/media/")
            .and_then(|rest| rest.split_once('/'))
            .ok_or(Problem::Missing)?;
        let folder = format!("{}/media/{}/", self.base, segment(id)?);
        // Dots in it, written in whatever way, must not lead to anything else of the server.
        let url = Url::parse(&format!("{}{path}", self.base)).map_err(|_| Problem::Missing)?;
        if !url.as_str().starts_with(&folder) {
            return Err(Problem::Missing);
        }
        // Packed by a proxy, it would have no length and no parts.
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        let asked = self.http.request(method, url).headers(headers).send();
        let answer = timeout(ANSWER_LIMIT, asked).await.map_err(|_| {
            tracing::warn!("the server doesn't answer for {path}");
            Problem::Unreachable
        })?;
        answer.map_err(|error| lost(&error))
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
        tracing::warn!("the answer of {address} can't be understood: {error}");
        Problem::Unclear
    })
}

async fn send(request: RequestBuilder) -> Answer<Response> {
    let answer = request.send().await.map_err(|error| lost(&error))?;
    // Before the status: a proxy whose server is away says that by any.
    let answer = from_server(answer).map_err(|(problem, why)| {
        tracing::warn!("{why}");
        problem
    })?;
    match answer.status() {
        status if status.is_success() => Ok(answer),
        StatusCode::NOT_FOUND => Err(Problem::Missing),
        StatusCode::FORBIDDEN => Err(Problem::Refused),
        StatusCode::CONFLICT => Err(Problem::Changed),
        status => {
            tracing::warn!("{} answers {status}", answer.url());
            Err(Problem::Unclear)
        }
    }
}

/// The answer, if it is one of a server that these pages understand, else what is wrong with it, in words too.
fn from_server(answer: Response) -> Result<Response, (Problem, String)> {
    match answer.headers().get(API_HEADER) {
        Some(version) if version == API_VERSION => Ok(answer),
        Some(version) => {
            let why = format!(
                "the server speaks version {version:?} of the interface and these pages speak \"{API_VERSION}\": update \
                 both, media-browser-server and media-browser-web"
            );
            Err((Problem::OtherVersion, why))
        }
        None => {
            let (address, status) = (answer.url(), answer.status());
            let why = format!(
                "something else answers {status} at {address} in the server's place, such as a proxy that doesn't reach it"
            );
            Err((Problem::Unreachable, why))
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
