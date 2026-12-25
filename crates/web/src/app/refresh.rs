//! Has the disks looked at again.

use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::content::{Form, Json};
use topcoat::router::error::see_other;
use topcoat::router::response::{IntoResponse, Response};
use topcoat::router::route;
use url::Url;

use super::Web;
use super::play::wants_json;

#[derive(serde::Deserialize)]
pub struct Sent {
    #[serde(default)]
    page: String,
}

/// Answers once the look is done, however long it takes.
#[route(POST "/refresh")]
pub async fn refresh_route(cx: &Cx, Form(Sent { page }): Form<Sent>) -> Result<Response> {
    let web: &Web = context(cx);
    let refreshed = web.client.refresh().await;
    if wants_json(cx) {
        return Json(refreshed?).into_response(cx);
    }
    // If it failed, that page says so.
    Err(see_other(own_page(&page).unwrap_or_else(|| "/".to_owned())).into())
}

/// The path a browser would go to, if that is on this site.
fn own_page(page: &str) -> Option<String> {
    let site = Url::parse("http://pages.invalid/").ok()?;
    let wanted = site.join(page).ok()?;
    let path = &wanted[url::Position::BeforePath..url::Position::AfterQuery];
    let is_own =
        page.starts_with('/') && wanted.origin() == site.origin() && !path.starts_with("//");
    is_own.then(|| path.to_owned())
}
