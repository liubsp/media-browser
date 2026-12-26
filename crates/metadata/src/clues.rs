//! What is known about a video before it is looked up.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Film,
    Series,
    Unsure,
}

/// A name of the entry at a provider, found in a file's name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExternalId {
    /// `tt` and digits.
    Imdb(String),
    Tmdb(u64),
}

/// Everything a file's name, its folder and its content tell about the film or series it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clues {
    /// Likeliest first. They may hold leftovers of a release name, two names at once, or a name cut short.
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub kind: Kind,
    /// The real length of the film, or of a typical episode.
    pub running_time: Option<Duration>,
    /// Frames a second. At 25, as television and discs in Europe have it, a film made at 24 runs 4 % shorter or as long as
    /// ever, and nothing in the file tells which; without this, a length 4 % off speaks for another film of the name.
    pub frame_rate: Option<f32>,
    /// Season and episode of every file of a series, in any order, with gaps.
    pub episodes: Vec<(u16, u16)>,
    /// Whether the files are only counted and as long as films, such as `Rocky/Rocky 2.mkv`: then no series is taken whose
    /// length nobody knows.
    pub may_be_films: bool,
    /// A country that tells versions of a series apart, as in `The Office (US)`.
    pub country: Option<String>,
    pub ids: Vec<ExternalId>,
    pub other: Option<OtherReading>,
}

/// What the same name says if it is read differently, neither being likelier. A folder `Babylon 5` holds the first season
/// of `Babylon 5`, as the clues themselves tell, or the fifth of `Babylon`: this then has the title `Babylon` and the same
/// episodes in season 5. `Space 1999` is that title without a year, or here `Space` of 1999.
///
/// Give both here, never as two titles of one reading, whose year and episodes hold for each of its titles. If both
/// readings lead to entries, none is taken.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtherReading {
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub episodes: Vec<(u16, u16)>,
}

impl ExternalId {
    /// The ids written into a file's or folder's name, such as `tt0113277` or `{tmdb-949}`.
    pub fn in_name(name: &str) -> Vec<Self> {
        static ID: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\b(tt\d{7,9})\b|\btmdb(?:id)?[-=_ :]?(\d{1,9})\b")
                .expect("a valid pattern")
        });
        ID.captures_iter(name)
            .filter_map(|found| match (found.get(1), found.get(2)) {
                (Some(imdb), _) => Some(Self::Imdb(imdb.as_str().to_lowercase())),
                (_, Some(tmdb)) => tmdb.as_str().parse().ok().map(Self::Tmdb),
                _ => None,
            })
            .collect()
    }
}
