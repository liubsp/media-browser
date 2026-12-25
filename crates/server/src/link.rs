//! The permanent link of a video. Players remember where a video stopped by its link, so everything here, down to
//! which characters are percent-encoded, may never change.

use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;

/// Names a video for good. A new video gets the id of its root's name and its path inside that root, so that the same
/// files have the same ids after a lost database or a move of the whole root. It keeps this id when it is moved or
/// renamed.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct MediaId(u64);

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidMediaId;

impl MediaId {
    /// `inside` is the file's path relative to its root.
    pub fn new(root: &str, inside: &Path) -> Self {
        Self::nth(root, inside, 0)
    }

    /// Another id of the same path for every `n`, for when a video that moved away still has the first.
    pub fn nth(root: &str, inside: &Path, n: u32) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(root.as_bytes());
        for component in inside.components() {
            if let Component::Normal(name) = component {
                hasher.update(b"/").update(name.as_encoded_bytes());
            }
        }
        if n > 0 {
            // No path holds a zero byte.
            hasher.update(b"\0").update(&n.to_be_bytes());
        }
        let mut first = [0; 8];
        hasher.finalize_xof().fill(&mut first);
        Self(u64::from_be_bytes(first))
    }
}

impl fmt::Display for MediaId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:016x}", self.0)
    }
}

impl FromStr for MediaId {
    type Err = InvalidMediaId;

    fn from_str(text: &str) -> Result<Self, InvalidMediaId> {
        let is_digit = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
        if text.len() != 16 || !text.bytes().all(is_digit) {
            return Err(InvalidMediaId);
        }
        u64::from_str_radix(text, 16)
            .map(Self)
            .map_err(|_| InvalidMediaId)
    }
}

/// Everything but the characters RFC 3986 calls unreserved.
const ENCODED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The link a player opens. The file name at its end only gives the player a title and a format.
pub fn media_url(public_url: &Url, id: &MediaId, file_name: &str) -> String {
    let base = public_url.as_str().trim_end_matches('/');
    let name = utf8_percent_encode(file_name, ENCODED);
    format!("{base}/media/{id}/{name}")
}
