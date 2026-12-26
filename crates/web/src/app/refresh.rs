//! Has the disks looked at again.

use topcoat::Result;
use topcoat::context::{Cx, context};
use topcoat::router::content::Json;
use topcoat::router::error::see_other;
use topcoat::router::response::{IntoResponse, Response};
use topcoat::router::route;

use super::Web;
use super::play::wants_json;

/// Answers once the look is done, however long it takes. Without the script the browser then shows the page again.
#[route(POST "/refresh")]
pub async fn refresh_route(cx: &Cx) -> Result<Response> {
    let web: &Web = context(cx);
    let refreshed = web.client.refresh().await;
    if wants_json(cx) {
        return Json(refreshed?).into_response(cx);
    }
    Err(see_other("/more").into())
}
