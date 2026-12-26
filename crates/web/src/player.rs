//! The links that open a video in a player on the device.
//!
//! Players remember by a video's link where it stopped. So the link the server gives goes into these as it is: it may be
//! wrapped, where a player takes its link in a parameter, and is then the same again once unwrapped.

use media_browser_api::File;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

use crate::device::Device;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Player {
    JustPlayer,
    Vlc,
}

impl Player {
    pub const ALL: [Self; 2] = [Self::JustPlayer, Self::Vlc];

    pub fn name(self) -> &'static str {
        match self {
            Self::JustPlayer => "Just Player",
            Self::Vlc => "VLC",
        }
    }

    /// Its name in the cookie and in forms.
    pub fn key(self) -> &'static str {
        match self {
            Self::JustPlayer => "just-player",
            Self::Vlc => "vlc",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|player| player.key() == key)
    }
}

/// Everything but the characters RFC 3986 calls unreserved.
pub const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The link that opens the video. Which player it names counts only on Android; elsewhere it is VLC. A page on a computer
/// can't open VLC, which registers no links there, so the link gives a playlist that VLC opens as a file.
pub fn link(device: Device, player: Player, file: &File, title: &str) -> String {
    match device {
        Device::Android => intent(player, &file.url, &file.mime, title),
        Device::Ios => {
            let url = utf8_percent_encode(&file.url, ENCODED);
            format!("vlc-x-callback://x-callback-url/stream?url={url}")
        }
        Device::Mac | Device::Windows | Device::Linux => format!("/play/{}{PLAYLIST}", file.id),
    }
}

/// The end of a playlist's address and of its name as a file.
pub const PLAYLIST: &str = ".xspf";

/// A playlist of one video.
pub fn playlist(url: &str, title: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<playlist version="1" xmlns="http://xspf.org/ns/0/">
<trackList><track><location>{}</location><title>{}</title></track></trackList>
</playlist>
"#,
        in_xml(url),
        in_xml(title)
    )
}

/// The value of `Content-Disposition` that saves the playlist under the video's title.
pub fn saved_as(title: &str) -> String {
    let title = utf8_percent_encode(title, ENCODED);
    format!("attachment; filename*=UTF-8''{title}{PLAYLIST}")
}

fn in_xml(text: &str) -> String {
    // XML can't hold these at all; no link has any.
    let text = text.replace(
        |sign: char| sign.is_control() || matches!(sign, '\u{fffe}' | '\u{ffff}'),
        " ",
    );
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Only the address, type and title: given anything more, such as a position, Just Player no longer remembers where the
/// video stopped.
fn intent(player: Player, url: &str, mime: &str, title: &str) -> String {
    let package = match player {
        Player::JustPlayer => "com.brouken.player",
        Player::Vlc => "org.videolan.vlc",
    };
    let (scheme, address) = url.split_once("://").unwrap_or(("https", url));
    let title = utf8_percent_encode(title, ENCODED);
    format!(
        "intent://{address}#Intent;scheme={scheme};action=android.intent.action.VIEW;type={mime};package={package};\
         S.title={title};end"
    )
}
