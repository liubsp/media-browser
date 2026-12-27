//! What a provider of metadata offers, and what it answers.

use std::fmt;
use std::future::Future;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A source of films and series. Its methods answer `None` for something the provider doesn't hold.
pub trait Provider: Send + Sync {
    fn search(
        &self,
        query: &Query,
    ) -> impl Future<Output = Result<Vec<Candidate>, ProviderError>> + Send;

    /// The entry an IMDb id stands for.
    fn by_imdb(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<Option<EntryId>, ProviderError>> + Send;

    fn film(&self, id: u64) -> impl Future<Output = Result<Option<Film>, ProviderError>> + Send;

    /// A series with its seasons, but without their episodes.
    fn series(&self, id: u64)
    -> impl Future<Output = Result<Option<Series>, ProviderError>> + Send;

    /// The given seasons of a series with their episodes. Seasons the provider doesn't hold are left out.
    fn seasons(
        &self,
        id: u64,
        numbers: &[u16],
    ) -> impl Future<Output = Result<Vec<Season>, ProviderError>> + Send;

    fn picture(
        &self,
        id: &PictureId,
        used_as: PictureUse,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, ProviderError>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EntryKind {
    Film,
    Series,
}

/// An entry's permanent number at the provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum EntryId {
    Film(u64),
    Series(u64),
}

impl EntryId {
    pub fn kind(self) -> EntryKind {
        match self {
            Self::Film(_) => EntryKind::Film,
            Self::Series(_) => EntryKind::Series,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Query {
    pub title: String,
    pub year: Option<u16>,
    pub kind: EntryKind,
}

/// `film "Heat" of 1995`
impl fmt::Display for Query {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self.kind {
            EntryKind::Film => "film",
            EntryKind::Series => "series",
        };
        write!(f, "{kind} {:?}", self.title)?;
        self.year.map_or(Ok(()), |year| write!(f, " of {year}"))
    }
}

/// An entry as far as it is known: a search tells less than the entry's own page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub id: EntryId,
    /// In the language asked for.
    pub title: String,
    pub original_title: String,
    /// Titles in other languages and countries.
    pub other_titles: Vec<String>,
    pub year: Option<u16>,
    /// The year of a series' latest episode.
    pub last_year: Option<u16>,
    /// Of the film, or of a typical episode.
    pub running_time: Option<Duration>,
    /// Of a series' latest episode, which may be a longer finale.
    pub last_episode_time: Option<Duration>,
    /// Each season's number and how many episodes it has; `None` while unknown, and for films.
    pub seasons: Option<Vec<(u16, u16)>>,
    /// Two-letter codes (ISO 3166-1).
    pub countries: Vec<String>,
}

/// The provider's own name for a picture.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PictureId(pub String);

/// What a picture is shown as, which decides the size to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PictureUse {
    Poster,
    /// A wide picture behind a page or on a wide tile.
    Wide,
    /// A picture from an episode.
    Still,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Film {
    pub id: u64,
    pub imdb_id: Option<String>,
    pub title: String,
    pub original_title: String,
    pub other_titles: Vec<String>,
    pub year: Option<u16>,
    pub running_time: Option<Duration>,
    pub overview: Option<String>,
    pub genres: Vec<String>,
    pub countries: Vec<String>,
    pub poster: Option<PictureId>,
    pub wide: Option<PictureId>,
    /// In tenths, up to 100.
    pub rating: Option<u8>,
    /// How many people rated it.
    pub votes: u32,
    pub directors: Vec<String>,
    /// The main ones, the first first.
    pub actors: Vec<String>,
    /// YouTube's name for it.
    pub trailer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Series {
    pub id: u64,
    pub title: String,
    pub original_title: String,
    pub other_titles: Vec<String>,
    pub year: Option<u16>,
    pub last_year: Option<u16>,
    /// Of a typical episode.
    pub running_time: Option<Duration>,
    /// Of the latest episode, which may be a longer finale.
    pub last_episode_time: Option<Duration>,
    pub overview: Option<String>,
    pub genres: Vec<String>,
    pub countries: Vec<String>,
    pub poster: Option<PictureId>,
    pub wide: Option<PictureId>,
    /// In tenths, up to 100.
    pub rating: Option<u8>,
    /// How many people rated it.
    pub votes: u32,
    pub creators: Vec<String>,
    /// The main ones, the first first.
    pub actors: Vec<String>,
    /// Whether no more episodes will come.
    pub has_ended: bool,
    /// When the next episode comes, or came if this is old: `YYYY-MM-DD`.
    pub next_aired: Option<String>,
    pub seasons: Vec<Season>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Season {
    /// 0 holds the specials.
    pub number: u16,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub poster: Option<PictureId>,
    pub episode_count: u16,
    /// Empty until the season itself was fetched.
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub number: u16,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub running_time: Option<Duration>,
    /// `YYYY-MM-DD`.
    pub aired: Option<String>,
    pub still: Option<PictureId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    Film(Film),
    Series(Series),
}

impl Entry {
    pub fn id(&self) -> EntryId {
        match self {
            Self::Film(film) => EntryId::Film(film.id),
            Self::Series(series) => EntryId::Series(series.id),
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Film(film) => &film.title,
            Self::Series(series) => &series.title,
        }
    }

    pub fn year(&self) -> Option<u16> {
        match self {
            Self::Film(film) => film.year,
            Self::Series(series) => series.year,
        }
    }

    pub(crate) fn candidate(&self) -> Candidate {
        match self {
            Self::Film(film) => Candidate {
                id: self.id(),
                title: film.title.clone(),
                original_title: film.original_title.clone(),
                other_titles: film.other_titles.clone(),
                year: film.year,
                last_year: None,
                running_time: film.running_time,
                last_episode_time: None,
                seasons: None,
                countries: film.countries.clone(),
            },
            Self::Series(series) => Candidate {
                id: self.id(),
                title: series.title.clone(),
                original_title: series.original_title.clone(),
                other_titles: series.other_titles.clone(),
                year: series.year,
                last_year: series.last_year,
                running_time: series.running_time,
                last_episode_time: series.last_episode_time,
                seasons: Some(
                    series
                        .seasons
                        .iter()
                        .map(|season| (season.number, season.episode_count))
                        .collect(),
                ),
                countries: series.countries.clone(),
            },
        }
    }
}

/// Why the provider gave no answer. It never holds the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderError {
    pub kind: ErrorKind,
    pub reason: String,
    /// How long the provider asks to be left alone.
    pub retry_after: Option<Duration>,
}

/// Whether and when to ask again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// The provider can't be reached, is overloaded or fails. Any other request would fail as well: ask again later.
    Unavailable,
    /// The provider doesn't accept the key. Nothing works until it is replaced.
    KeyRefused,
    /// The provider refused this one request. Others may succeed.
    Rejected,
}

impl ProviderError {
    pub fn new(kind: ErrorKind, reason: impl Into<String>) -> Self {
        Self {
            kind,
            reason: reason.into(),
            retry_after: None,
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)?;
        match self.retry_after {
            Some(wait) => write!(f, " (it asks to wait {} s)", wait.as_secs()),
            None => Ok(()),
        }
    }
}

impl std::error::Error for ProviderError {}
