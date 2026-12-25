//! What was played on this device: the ids of its videos, the last one first, in a cookie of its browser.

use media_browser_api::MOST_TILES;
use topcoat::context::Cx;
use topcoat::cookie::{Cookie, Cookies, SameSite, cookies, time::Duration};

const COOKIE: &str = "played";
const BETWEEN: char = '.';

/// The longest that browsers keep a cookie.
const KEPT: Duration = Duration::days(400);

/// Whatever the cookie holds, these can stand in an address.
pub fn played(cx: &Cx) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Some(cookie) = cookies(cx).get(COOKIE) {
        for id in cookie.value().split(BETWEEN) {
            if is_id(id) && !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        }
    }
    ids.truncate(MOST_TILES);
    ids
}

/// Puts a video first, with this answer.
pub fn remember(cx: &Cx, id: &str) {
    let mut ids = played(cx);
    ids.retain(|known| known != id);
    ids.insert(0, id.to_owned());
    ids.truncate(MOST_TILES);
    keep(cx, COOKIE, ids.join(&BETWEEN.to_string()));
}

/// Keeps a choice or a list in this browser. The pages may come over plain HTTP, so the cookie isn't `Secure`.
pub fn keep(cx: &Cx, name: &'static str, value: String) {
    cookies(cx).add(
        Cookie::build((name, value))
            .path("/")
            .max_age(KEPT)
            .http_only(true)
            .same_site(SameSite::Lax),
    );
}

fn is_id(text: &str) -> bool {
    (1..=32).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric())
}
