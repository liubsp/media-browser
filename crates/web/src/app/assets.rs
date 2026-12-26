//! The files that never change while the program runs, and the pictures of the videos.

use std::sync::LazyLock;

use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::header::{CACHE_CONTROL, CONTENT_TYPE};
use topcoat::router::request::uri;
use topcoat::router::response::{IntoResponse, Response};
use topcoat::router::{path_param, route};

use super::Web;

/// A file under an address that names its content, which a browser therefore never has to ask for again.
pub struct Asset {
    path: &'static str,
    kind: &'static str,
    content: &'static str,
}

pub static STYLE: LazyLock<Addressed> = LazyLock::new(|| {
    Addressed::new(Asset {
        path: "/style.css",
        kind: "text/css; charset=utf-8",
        content: include_str!("../../assets/style.css"),
    })
});
pub static OPEN: LazyLock<Addressed> = LazyLock::new(|| {
    Addressed::new(Asset {
        path: "/open.js",
        kind: "text/javascript; charset=utf-8",
        content: include_str!("../../assets/open.js"),
    })
});
pub static FOCUS: LazyLock<Addressed> = LazyLock::new(|| {
    Addressed::new(Asset {
        path: "/focus.js",
        kind: "text/javascript; charset=utf-8",
        content: include_str!("../../assets/focus.js"),
    })
});

pub static LIBRARY: LazyLock<Addressed> = LazyLock::new(|| {
    Addressed::new(Asset {
        path: "/library.js",
        kind: "text/javascript; charset=utf-8",
        content: include_str!("../../assets/library.js"),
    })
});
pub static QUESTION: LazyLock<Addressed> = LazyLock::new(|| {
    Addressed::new(Asset {
        path: "/question.js",
        kind: "text/javascript; charset=utf-8",
        content: include_str!("../../assets/question.js"),
    })
});

pub struct Addressed {
    asset: Asset,
    address: String,
}

impl Addressed {
    fn new(asset: Asset) -> Self {
        let hash = blake3::hash(asset.content.as_bytes()).to_hex();
        let address = format!("{}?v={}", asset.path, &hash[..16]);
        Self { asset, address }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    fn answer(&self, cx: &Cx) -> Result<Response> {
        let is_current = uri(cx)
            .path_and_query()
            .is_some_and(|asked| asked == &*self.address);
        let caching = if is_current { FOR_EVER } else { "no-cache" };
        let about = [(CONTENT_TYPE, self.asset.kind), (CACHE_CONTROL, caching)];
        (about, self.asset.content).into_response(cx)
    }
}

const FOR_EVER: &str = "public, max-age=31536000, immutable";
const A_DAY: &str = "public, max-age=86400";

#[route(GET "/style.css")]
pub async fn style_route(cx: &Cx) -> Result<Response> {
    STYLE.answer(cx)
}

#[route(GET "/open.js")]
pub async fn open_route(cx: &Cx) -> Result<Response> {
    OPEN.answer(cx)
}

#[route(GET "/focus.js")]
pub async fn focus_route(cx: &Cx) -> Result<Response> {
    FOCUS.answer(cx)
}

#[route(GET "/library.js")]
pub async fn library_route(cx: &Cx) -> Result<Response> {
    LIBRARY.answer(cx)
}

#[route(GET "/question.js")]
pub async fn question_route(cx: &Cx) -> Result<Response> {
    QUESTION.answer(cx)
}

#[route(GET "/icon.svg")]
pub async fn icon_route(cx: &Cx) -> Result<Response> {
    let about = [(CONTENT_TYPE, "image/svg+xml"), (CACHE_CONTROL, A_DAY)];
    (about, include_str!("../../assets/icon.svg")).into_response(cx)
}

/// For the home screen of an iPhone or iPad, which takes no other kind.
#[route(GET "/icon.png")]
pub async fn icon_for_ios_route(cx: &Cx) -> Result<Response> {
    let about = [(CONTENT_TYPE, "image/png"), (CACHE_CONTROL, A_DAY)];
    (about, &include_bytes!("../../assets/icon.png")[..]).into_response(cx)
}

/// Lets the pages be put on a home screen, where they open without the browser around them.
#[route(GET "/manifest.webmanifest")]
pub async fn manifest_route(cx: &Cx) -> Result<Response> {
    let about = [
        (CONTENT_TYPE, "application/manifest+json"),
        (CACHE_CONTROL, A_DAY),
    ];
    (about, include_str!("../../assets/manifest.webmanifest")).into_response(cx)
}

path_param!(pub id);
path_param!(pub shape);

#[route(GET "/art/{id}/{shape}")]
pub async fn art_route(cx: &Cx) -> Result<Response> {
    let web: &Web = context(cx);
    let query = uri(cx).query().unwrap_or_default();
    let picture = web
        .artwork
        .get(&web.client, id(cx), shape(cx), query)
        .await?;
    let caching = if picture.is_lasting {
        FOR_EVER
    } else {
        "no-cache"
    };
    let about = [(CONTENT_TYPE, "image/jpeg"), (CACHE_CONTROL, caching)];
    (about, picture.jpeg).into_response(cx)
}
