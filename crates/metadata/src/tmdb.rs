//! The Movie Database (TMDB), version 3 of its interface.

use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::time::{Duration, SystemTime};

use reqwest::header::{AUTHORIZATION, DATE, HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::OnceCell;

use crate::{
    Candidate, EntryId, EntryKind, Episode, ErrorKind, Film, PictureId, PictureUse, Provider,
    ProviderError, Query, Season, Series,
};

/// The address of the real service, for [`Tmdb::new`].
pub const TMDB_API: &str = "https://api.themoviedb.org/3";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest silence within an answer.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const TIMEOUT: Duration = Duration::from_secs(180);

/// More than any answer holds, so that a faulty one can't fill the memory.
const LARGEST_ANSWER: usize = 64 << 20;

/// TMDB takes at most this many additions to one request.
const ADDITIONS: usize = 20;

pub struct Tmdb {
    client: Client,
    base: Url,
    access: Access,
    language: String,
    pictures: OnceCell<Pictures>,
}

/// What proves to TMDB who asks. Only requests to its interface carry it, never those for pictures.
enum Access {
    /// Part of the address.
    Key(String),
    /// A header.
    Token(HeaderValue),
}

/// Without the key.
impl fmt::Debug for Tmdb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tmdb")
            .field("base", &self.base.as_str())
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl Tmdb {
    /// `key` is either of the two that TMDB shows in an account's settings: the short API key or the long read access
    /// token. Titles and texts come in `language`, such as `en` or `de-DE`. `base_url` is [`TMDB_API`] but in tests.
    ///
    /// # Errors
    ///
    /// If the key or the address can't be one, or the system's certificates can't be loaded.
    pub fn new(key: &str, language: &str, base_url: &str) -> Result<Self, ProviderError> {
        let invalid = |what: &str| ProviderError::new(ErrorKind::Rejected, what);
        let key = key.trim();
        if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(invalid("the TMDB key is empty or holds signs no key has"));
        }
        let base = Url::parse(base_url)
            .ok()
            .filter(|url| !url.cannot_be_a_base())
            .ok_or_else(|| invalid("the TMDB address is not valid"))?;

        // The token has three parts between dots, the short key none.
        let access = if key.contains('.') {
            let mut token = HeaderValue::from_str(&format!("Bearer {key}"))
                .map_err(|_| invalid("the TMDB key holds signs no key has"))?;
            token.set_sensitive(true);
            Access::Token(token)
        } else {
            Access::Key(key.to_owned())
        };
        let client = Client::builder()
            .user_agent(concat!("media-browser/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(READ_TIMEOUT)
            .timeout(TIMEOUT)
            // An answer never leads elsewhere; following one could carry the key along.
            .redirect(Policy::none())
            .referer(false)
            .build()
            .map_err(|error| ProviderError::new(ErrorKind::Unavailable, told(error)))?;
        Ok(Self {
            client,
            base,
            access,
            language: language.to_owned(),
            pictures: OnceCell::new(),
        })
    }

    /// Asks TMDB's interface. `None` if there is nothing at this address.
    async fn ask<T: DeserializeOwned>(
        &self,
        path: &[&str],
        parameters: &[(&str, &str)],
    ) -> Result<Option<T>, ProviderError> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("checked in new")
            .pop_if_empty()
            .extend(path);
        url.query_pairs_mut()
            .extend_pairs(parameters)
            .append_pair("language", &self.language);
        let request = match &self.access {
            Access::Key(key) => {
                url.query_pairs_mut().append_pair("api_key", key);
                self.client.get(url)
            }
            Access::Token(token) => self.client.get(url).header(AUTHORIZATION, token),
        };
        let Some(body) = fetch(request).await? else {
            return Ok(None);
        };
        // The error's own text may quote the answer, so only its place is told.
        serde_json::from_slice(&body).map(Some).map_err(|error| {
            let place = format!("line {} column {}", error.line(), error.column());
            let reason = format!("TMDB's answer is not what it should be, at {place}");
            ProviderError::new(ErrorKind::Unavailable, reason)
        })
    }

    async fn pictures(&self) -> Result<&Pictures, ProviderError> {
        self.pictures
            .get_or_try_init(|| async {
                let answer: Option<Configuration> = self.ask(&["configuration"], &[]).await?;
                answer.map(|answer| answer.images).ok_or_else(|| {
                    ProviderError::new(
                        ErrorKind::Unavailable,
                        "TMDB tells no address of its pictures",
                    )
                })
            })
            .await
    }
}

/// Sends a request and reads the whole answer; `None` if there is nothing at its address.
async fn fetch(request: reqwest::RequestBuilder) -> Result<Option<Vec<u8>>, ProviderError> {
    let unavailable = |error| ProviderError::new(ErrorKind::Unavailable, told(error));
    let mut answer = request.send().await.map_err(unavailable)?;
    let status = answer.status();
    if status == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if status != StatusCode::OK {
        return Err(refused(status, answer.headers()));
    }
    let mut body = Vec::new();
    while let Some(part) = answer.chunk().await.map_err(unavailable)? {
        if body.len() + part.len() > LARGEST_ANSWER {
            return Err(ProviderError::new(
                ErrorKind::Rejected,
                "TMDB's answer is far too large",
            ));
        }
        body.extend_from_slice(&part);
    }
    Ok(Some(body))
}

fn refused(status: StatusCode, headers: &HeaderMap) -> ProviderError {
    let (kind, reason) = match status.as_u16() {
        401 | 403 => (ErrorKind::KeyRefused, "TMDB refuses the key"),
        429 => (ErrorKind::Unavailable, "TMDB is asked too often"),
        408 | 300..=399 | 500.. => (ErrorKind::Unavailable, "TMDB fails"),
        _ => (ErrorKind::Rejected, "TMDB refuses the request"),
    };
    ProviderError {
        retry_after: retry_after(headers),
        ..ProviderError::new(kind, format!("{reason}: HTTP status {}", status.as_u16()))
    }
}

/// The wait a `Retry-After` header asks for, in seconds or as a date.
fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let text = |name| {
        headers
            .get(name)
            .and_then(|value: &HeaderValue| value.to_str().ok())
    };
    let wait = text(RETRY_AFTER)?.trim();
    if let Ok(seconds) = wait.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let until = httpdate::parse_http_date(wait).ok()?;
    // The server's own clock counts, if it tells it.
    let now = text(DATE)
        .and_then(|date| httpdate::parse_http_date(date).ok())
        .unwrap_or_else(SystemTime::now);
    Some(until.duration_since(now).unwrap_or_default())
}

/// The error with its causes, but without the address, which may hold the key.
fn told(error: reqwest::Error) -> String {
    let error = error.without_url();
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        text = format!("{text}: {error}");
        cause = error.source();
    }
    text
}

impl Provider for Tmdb {
    async fn search(&self, query: &Query) -> Result<Vec<Candidate>, ProviderError> {
        let year = query.year.map(|year| year.to_string());
        let mut parameters = vec![("query", query.title.as_str()), ("include_adult", "false")];
        // Of a film any of its release years, of a series that of any episode.
        parameters.extend(year.as_ref().map(|year| ("year", year.as_str())));
        let what = match query.kind {
            EntryKind::Film => "movie",
            EntryKind::Series => "tv",
        };
        let answer: Option<Found> = self.ask(&["search", what], &parameters).await?;
        let found = answer.map(|answer| answer.results).unwrap_or_default();
        Ok(found
            .into_iter()
            .map(|page| page.candidate(query.kind))
            .collect())
    }

    async fn by_imdb(&self, id: &str) -> Result<Option<EntryId>, ProviderError> {
        let answer: Option<ById> = self
            .ask(&["find", id], &[("external_source", "imdb_id")])
            .await?;
        Ok(answer.and_then(|answer| {
            let film = answer
                .movie_results
                .first()
                .map(|film| EntryId::Film(film.id));
            let series = answer
                .tv_results
                .first()
                .map(|series| EntryId::Series(series.id));
            let episode = answer.tv_episode_results.first();
            film.or(series).or(episode
                .and_then(|episode| episode.show_id)
                .map(EntryId::Series))
        }))
    }

    async fn film(&self, id: u64) -> Result<Option<Film>, ProviderError> {
        let page: Option<Page> = self.ask(&["movie", &id.to_string()], &[TITLES]).await?;
        Ok(page.map(|page| Film {
            id: page.id,
            other_titles: page.other_titles(),
            overview: page.text(&self.language),
            countries: page.countries(),
            year: year(page.date.as_deref()),
            running_time: page.runtime.and_then(minutes),
            imdb_id: filled(page.imdb_id),
            title: page.title.unwrap_or_default(),
            original_title: page.original_title.unwrap_or_default(),
            genres: page.genres.into_iter().map(|genre| genre.name).collect(),
            poster: filled(page.poster_path).map(PictureId),
            wide: filled(page.backdrop_path).map(PictureId),
            votes: page.vote_count,
        }))
    }

    async fn series(&self, id: u64) -> Result<Option<Series>, ProviderError> {
        let page: Option<Page> = self.ask(&["tv", &id.to_string()], &[TITLES]).await?;
        Ok(page.map(|page| Series {
            id: page.id,
            other_titles: page.other_titles(),
            overview: page.text(&self.language),
            countries: page.countries(),
            year: year(page.date.as_deref()),
            last_year: year(page.last_air_date.as_deref()),
            running_time: page
                .episode_run_time
                .first()
                .copied()
                .or(page.last_episode_to_air.and_then(|episode| episode.runtime))
                .and_then(minutes),
            title: page.title.unwrap_or_default(),
            original_title: page.original_title.unwrap_or_default(),
            genres: page.genres.into_iter().map(|genre| genre.name).collect(),
            poster: filled(page.poster_path).map(PictureId),
            wide: filled(page.backdrop_path).map(PictureId),
            votes: page.vote_count,
            seasons: page.seasons.into_iter().map(Season::from).collect(),
        }))
    }

    async fn seasons(&self, id: u64, numbers: &[u16]) -> Result<Vec<Season>, ProviderError> {
        let mut seasons = Vec::new();
        for numbers in numbers.chunks(ADDITIONS) {
            let names: Vec<String> = numbers
                .iter()
                .map(|number| format!("season/{number}"))
                .collect();
            let additions = [("append_to_response", &*names.join(","))];
            let answer: Option<HashMap<String, serde_json::Value>> =
                self.ask(&["tv", &id.to_string()], &additions).await?;
            let mut answer = answer.unwrap_or_default();
            for name in &names {
                let Some(season) = answer.remove(name) else {
                    continue;
                };
                let season: SeasonPage = serde_json::from_value(season).map_err(|_| {
                    let reason = format!("TMDB's answer for {name} is not what it should be");
                    ProviderError::new(ErrorKind::Unavailable, reason)
                })?;
                seasons.push(season.into());
            }
        }
        Ok(seasons)
    }

    async fn picture(
        &self,
        id: &PictureId,
        used_as: PictureUse,
    ) -> Result<Option<Vec<u8>>, ProviderError> {
        let pictures = self.pictures().await?;
        let (sizes, width) = match used_as {
            PictureUse::Poster => (&pictures.poster_sizes, 640),
            PictureUse::Wide => (&pictures.backdrop_sizes, 1280),
            PictureUse::Still => (&pictures.still_sizes, 640),
        };
        let size = sizes
            .iter()
            .filter_map(|size| Some((size.strip_prefix('w')?.parse::<u32>().ok()?, size.as_str())))
            .filter(|(of, _)| *of >= width)
            .min()
            .map_or("original", |(_, size)| size);
        let mut url = Url::parse(&pictures.secure_base_url).map_err(|_| {
            ProviderError::new(
                ErrorKind::Unavailable,
                "TMDB tells no valid address of its pictures",
            )
        })?;
        url.path_segments_mut()
            .map_err(|()| {
                ProviderError::new(ErrorKind::Unavailable, "TMDB's pictures have no address")
            })?
            .pop_if_empty()
            .extend([size, id.0.trim_start_matches('/')]);
        fetch(self.client.get(url))
            .await
            .map_err(|error| match error.kind {
                // Nobody showed a key here, so it is about the picture.
                ErrorKind::KeyRefused => ProviderError {
                    kind: ErrorKind::Rejected,
                    reason: "TMDB refuses the picture".to_owned(),
                    ..error
                },
                _ => error,
            })
    }
}

/// Everything a page adds in the same request.
const TITLES: (&str, &str) = ("append_to_response", "alternative_titles,translations");

#[derive(Deserialize)]
struct Found {
    results: Vec<Page>,
}

/// A film or series, in a search's results or by itself. Whatever TMDB leaves out or sets to `null` is missing.
#[derive(Deserialize)]
struct Page {
    id: u64,
    imdb_id: Option<String>,
    #[serde(alias = "name")]
    title: Option<String>,
    #[serde(alias = "original_name")]
    original_title: Option<String>,
    #[serde(alias = "first_air_date", alias = "release_date")]
    date: Option<String>,
    last_air_date: Option<String>,
    runtime: Option<u64>,
    #[serde(default)]
    episode_run_time: Vec<u64>,
    last_episode_to_air: Option<LatestEpisode>,
    overview: Option<String>,
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(default)]
    origin_country: Vec<String>,
    #[serde(default)]
    production_countries: Vec<Country>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    #[serde(default)]
    vote_count: u32,
    #[serde(default)]
    alternative_titles: AlternativeTitles,
    #[serde(default)]
    translations: Translations,
    #[serde(default)]
    seasons: Vec<SeasonPage>,
}

#[derive(Deserialize)]
struct LatestEpisode {
    runtime: Option<u64>,
}

#[derive(Deserialize)]
struct Genre {
    name: String,
}

#[derive(Deserialize)]
struct Country {
    iso_3166_1: String,
}

#[derive(Default, Deserialize)]
struct AlternativeTitles {
    /// `titles` of a film, `results` of a series.
    #[serde(default, alias = "results")]
    titles: Vec<AlternativeTitle>,
}

#[derive(Deserialize)]
struct AlternativeTitle {
    title: String,
}

#[derive(Default, Deserialize)]
struct Translations {
    #[serde(default)]
    translations: Vec<Translation>,
}

#[derive(Deserialize)]
struct Translation {
    iso_639_1: String,
    data: Translated,
}

#[derive(Deserialize)]
struct Translated {
    #[serde(alias = "name")]
    title: Option<String>,
    overview: Option<String>,
}

#[derive(Deserialize)]
struct SeasonPage {
    season_number: u16,
    name: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
    episode_count: Option<u16>,
    #[serde(default)]
    episodes: Vec<EpisodePage>,
}

#[derive(Deserialize)]
struct EpisodePage {
    episode_number: u16,
    name: Option<String>,
    overview: Option<String>,
    runtime: Option<u64>,
    air_date: Option<String>,
    still_path: Option<String>,
}

#[derive(Default, Deserialize)]
struct ById {
    #[serde(default)]
    movie_results: Vec<Item>,
    #[serde(default)]
    tv_results: Vec<Item>,
    #[serde(default)]
    tv_episode_results: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    id: u64,
    show_id: Option<u64>,
}

#[derive(Deserialize)]
struct Configuration {
    images: Pictures,
}

#[derive(Deserialize)]
struct Pictures {
    secure_base_url: String,
    poster_sizes: Vec<String>,
    backdrop_sizes: Vec<String>,
    still_sizes: Vec<String>,
}

impl Page {
    /// As far as a search tells it.
    fn candidate(self, kind: EntryKind) -> Candidate {
        Candidate {
            id: match kind {
                EntryKind::Film => EntryId::Film(self.id),
                EntryKind::Series => EntryId::Series(self.id),
            },
            year: year(self.date.as_deref()),
            countries: self.countries(),
            title: self.title.unwrap_or_default(),
            original_title: self.original_title.unwrap_or_default(),
            other_titles: Vec::new(),
            last_year: None,
            running_time: None,
            seasons: None,
            votes: self.vote_count,
        }
    }

    fn countries(&self) -> Vec<String> {
        if self.origin_country.is_empty() {
            let countries = self.production_countries.iter();
            countries
                .map(|country| country.iso_3166_1.clone())
                .collect()
        } else {
            self.origin_country.clone()
        }
    }

    fn other_titles(&self) -> Vec<String> {
        let alternative = self
            .alternative_titles
            .titles
            .iter()
            .map(|title| &title.title);
        let translated = self.translations.translations.iter();
        let mut titles: Vec<String> = Vec::new();
        for title in
            alternative.chain(translated.filter_map(|translation| translation.data.title.as_ref()))
        {
            let is_known = [&self.title, &self.original_title]
                .into_iter()
                .flatten()
                .chain(&titles)
                .any(|known| known == title);
            if !title.trim().is_empty() && !is_known {
                titles.push(title.clone());
            }
        }
        titles
    }

    /// The description in the chosen language, else in English.
    fn text(&self, language: &str) -> Option<String> {
        filled(self.overview.clone()).or_else(|| {
            let translations = &self.translations.translations;
            let of = |language: &str| {
                translations
                    .iter()
                    .filter(|translation| translation.iso_639_1 == language)
                    .find_map(|translation| filled(translation.data.overview.clone()))
            };
            of(language.split('-').next().unwrap_or(language)).or_else(|| of("en"))
        })
    }
}

impl From<SeasonPage> for Season {
    fn from(page: SeasonPage) -> Self {
        Self {
            number: page.season_number,
            title: filled(page.name),
            overview: filled(page.overview),
            poster: filled(page.poster_path).map(PictureId),
            episode_count: page
                .episode_count
                .unwrap_or_else(|| page.episodes.len().try_into().unwrap_or(u16::MAX)),
            episodes: page
                .episodes
                .into_iter()
                .map(|episode| Episode {
                    number: episode.episode_number,
                    title: filled(episode.name),
                    overview: filled(episode.overview),
                    running_time: episode.runtime.and_then(minutes),
                    aired: filled(episode.air_date),
                    still: filled(episode.still_path).map(PictureId),
                })
                .collect(),
        }
    }
}

fn filled(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

/// The year of a `YYYY-MM-DD`, which is empty where TMDB doesn't know it.
fn year(date: Option<&str>) -> Option<u16> {
    date?.split('-').next()?.parse().ok()
}

/// TMDB gives 0 for an unknown length.
fn minutes(minutes: u64) -> Option<Duration> {
    (minutes > 0).then(|| Duration::from_secs(60 * minutes))
}
