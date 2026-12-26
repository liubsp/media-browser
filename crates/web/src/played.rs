//! What was played on this device: the ids of its videos, the last one first, in a cookie of its browser. With an episode
//! stands its series.

use media_browser_api::MOST_TILES;
use topcoat::context::Cx;
use topcoat::cookie::{Cookie, Cookies, SameSite, cookies, time::Duration};

const COOKIE: &str = "played";
const BETWEEN: char = '.';
/// Between an episode and its series.
const OF: char = '-';

/// The longest that browsers keep a cookie.
const KEPT: Duration = Duration::days(400);

/// How many episodes of one series are kept: the last one, and those before it, should that be deleted. With all of them, a
/// long series would soon leave no room for the films.
const OF_A_SERIES: usize = 3;

struct Played {
    id: String,
    /// The id of the series, for an episode.
    series: Option<String>,
}

impl Played {
    fn read(text: &str) -> Option<Self> {
        let (id, series) = match text.split_once(OF) {
            Some((id, series)) => (id, Some(series)),
            None => (text, None),
        };
        (is_id(id) && series.is_none_or(is_id)).then(|| Self {
            id: id.to_owned(),
            series: series.map(str::to_owned),
        })
    }

    fn write(&self) -> String {
        match &self.series {
            Some(series) => format!("{}{OF}{series}", self.id),
            None => self.id.clone(),
        }
    }
}

/// Whatever the cookie holds, these can stand in an address.
pub fn played(cx: &Cx) -> Vec<String> {
    read(cx).into_iter().map(|video| video.id).collect()
}

fn read(cx: &Cx) -> Vec<Played> {
    let mut all: Vec<Played> = Vec::new();
    if let Some(cookie) = cookies(cx).get(COOKIE) {
        for video in cookie.value().split(BETWEEN).filter_map(Played::read) {
            if !all.iter().any(|known| known.id == video.id) {
                all.push(video);
            }
        }
    }
    all.truncate(MOST_TILES);
    all
}

/// Puts a video first, with this answer. `series` is the id of an episode's.
pub fn remember(cx: &Cx, id: &str, series: Option<&str>) {
    let new = Played {
        id: id.to_owned(),
        series: series.map(str::to_owned),
    };
    let mut others = read(cx);
    others.retain(|known| known.id != new.id);
    let mut room = OF_A_SERIES - 1;
    others.retain(|known| {
        if known.series.is_none() || known.series != new.series {
            return true;
        }
        let is_kept = room > 0;
        room = room.saturating_sub(1);
        is_kept
    });
    let all = std::iter::once(new).chain(others).take(MOST_TILES);
    let all: Vec<_> = all.map(|video| video.write()).collect();
    keep(cx, COOKIE, all.join(&BETWEEN.to_string()));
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
