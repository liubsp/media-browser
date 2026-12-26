//! Passes the videos on, for players that reach this program but not the server.

use hyper::header::{
    ACCEPT_RANGES, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap,
    HeaderName, IF_RANGE, RANGE,
};
use hyper::{Method, Request, Response, StatusCode};
use reqwest::Body;
use url::Url;

use crate::client::{Client, Problem};

/// What the server goes by when a player asks.
const ASKED: [HeaderName; 2] = [RANGE, IF_RANGE];

/// What a player goes by in the answer.
const ANSWERED: [HeaderName; 6] = [
    CONTENT_TYPE,
    // Not asked for, but a proxy may pack all the same.
    CONTENT_ENCODING,
    CONTENT_LENGTH,
    CONTENT_RANGE,
    ACCEPT_RANGES,
    ETAG,
];

/// The address the players know this program by.
pub struct Relay {
    base: String,
}

impl Relay {
    pub fn at(url: &Url) -> Self {
        let base = url.as_str().trim_end_matches('/').to_owned();
        Self { base }
    }

    /// The same video by this program's address. It is as lasting as the server's own link: all but the address stays.
    pub fn link(&self, url: &str) -> String {
        // The file's name can't hold it, for its slashes would be written in another way.
        let path = url.rfind("/media/").map_or("", |at| &url[at..]);
        format!("{}{path}", self.base)
    }
}

pub fn is_video<B>(request: &Request<B>) -> bool {
    matches!(*request.method(), Method::GET | Method::HEAD)
        && request.uri().path().starts_with("/media/")
}

/// The server is read only as fast as the player takes the data, and no longer than the player is there.
pub async fn pass_on<B>(client: &Client, request: &Request<B>) -> Response<Body> {
    let asked = only(&ASKED, request.headers());
    let path = request.uri().path();
    let (status, headers, content) = match client.video(request.method().clone(), path, asked).await
    {
        Ok(answer) => (
            answer.status(),
            only(&ANSWERED, answer.headers()),
            answer.into(),
        ),
        Err(Problem::Missing) => (StatusCode::NOT_FOUND, HeaderMap::new(), Body::default()),
        // It will be back.
        Err(_) => (
            StatusCode::SERVICE_UNAVAILABLE,
            HeaderMap::new(),
            Body::default(),
        ),
    };
    let mut passed = Response::new(content);
    *passed.status_mut() = status;
    *passed.headers_mut() = headers;
    passed
}

fn only(names: &[HeaderName], headers: &HeaderMap) -> HeaderMap {
    let kept = |name: &HeaderName| Some((name.clone(), headers.get(name)?.clone()));
    names.iter().filter_map(kept).collect()
}
