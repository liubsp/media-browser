//! What a request tells of the device it comes from.

use topcoat::context::Cx;
use topcoat::cookie::{Cookies, cookies};
use topcoat::router::header::USER_AGENT;
use topcoat::router::request::headers;

use crate::player::Player;

/// By how a player is opened on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    Android,
    Ios,
    Mac,
    Windows,
    /// And everything unknown.
    Linux,
}

/// Set by `open.js` on tablets that call themselves computers.
const TOUCH_COOKIE: &str = "touch";
pub const PLAYER_COOKIE: &str = "player";

/// The app names itself with it, before its version.
const APP: &str = "MediaBrowserApp/";
/// The first version of the app that opens trailers.
const OPENS_TRAILERS: [u32; 3] = [0, 1, 6];

/// Whoever looks at a page.
#[derive(Clone, Copy, Debug)]
pub struct Visitor {
    pub device: Device,
    /// The Android app, on whatever it runs.
    pub is_app: bool,
    /// Whether the address of a trailer opens there. In the app of an earlier version nothing comes of it.
    pub opens_trailers: bool,
    /// Taken for a TV; `open.js` corrects that where the screen is touched with a finger.
    pub is_tv: bool,
    pub player: Player,
}

impl Visitor {
    pub fn of(cx: &Cx) -> Self {
        let agent = headers(cx)
            .get(USER_AGENT)
            .and_then(|agent| agent.to_str().ok())
            .unwrap_or_default();
        let cookies = cookies(cx);
        let device = Device::of(agent, cookies.get(TOUCH_COOKIE).is_some());
        let app = agent.split_once(APP).map(|(_, version)| numbers(version));
        let is_app = app.is_some();
        let chosen = cookies
            .get(PLAYER_COOKIE)
            .and_then(|player| Player::from_key(player.value()));
        let player = match device {
            Device::Android => chosen.unwrap_or(Player::JustPlayer),
            _ => Player::Vlc,
        };
        Self {
            device,
            is_app,
            opens_trailers: app.is_none_or(|version| version[..] >= OPENS_TRAILERS[..]),
            is_tv: is_app
                || ["TV", "BRAVIA", "Chromecast"]
                    .iter()
                    .any(|name| agent.contains(name)),
            player,
        }
    }
}

/// Those of a version such as `0.1.6`.
fn numbers(version: &str) -> Vec<u32> {
    let end = version.find(|c: char| !c.is_ascii_digit() && c != '.');
    let version = &version[..end.unwrap_or(version.len())];
    version.split('.').map_while(|n| n.parse().ok()).collect()
}

impl Device {
    pub fn of(agent: &str, is_touched: bool) -> Self {
        let says = |name| agent.contains(name);
        if says("Android") {
            Self::Android
        } else if says("iPhone") || says("iPad") {
            Self::Ios
        } else if says("Macintosh") {
            if is_touched { Self::Ios } else { Self::Mac }
        } else if says("Windows") {
            Self::Windows
        } else if is_touched {
            // Chrome on an Android tablet asks for the pages of a computer.
            Self::Android
        } else {
            Self::Linux
        }
    }

    /// For `<body data-device>`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Android => "android",
            Self::Ios => "ios",
            Self::Mac => "mac",
            Self::Windows => "windows",
            Self::Linux => "linux",
        }
    }
}
