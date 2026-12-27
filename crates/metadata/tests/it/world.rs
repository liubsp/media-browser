//! A stand-in provider that holds the entries of `entries.ron`.
//!
//! It is stricter than the real one is known to be: every word of a search must stand in one and the same title of an
//! entry, so a leftover, a typo or a second name in the search finds nothing.

use std::sync::Mutex;
use std::time::Duration;

use media_browser_metadata::*;
use ron::extensions::Extensions;
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Known {
    pub t: String,
    pub o: Option<String>,
    pub also: Vec<String>,
    pub y: u16,
    pub last: Option<u16>,
    pub m: Option<u64>,
    /// The minutes of a series' latest episode.
    pub last_m: Option<u64>,
    pub v: u32,
    pub c: Vec<String>,
    pub s: Vec<(u16, u16)>,
}

pub fn film(title: &str, year: u16, minutes: u64) -> Known {
    Known {
        t: title.to_owned(),
        y: year,
        m: Some(minutes),
        v: 1000,
        ..Known::default()
    }
}

impl Known {
    pub fn original(mut self, title: &str) -> Self {
        self.o = Some(title.to_owned());
        self
    }

    pub fn seasons(mut self, seasons: &[(u16, u16)]) -> Self {
        self.s = seasons.to_vec();
        self
    }

    /// Its length is told by its latest episode alone.
    pub fn told_by_last(mut self) -> Self {
        self.last_m = self.m.take();
        self
    }

    fn holds(&self, words: &[String]) -> bool {
        let titles = [Some(&self.t), self.o.as_ref()];
        titles.into_iter().flatten().chain(&self.also).any(|title| {
            let title = words_of(title);
            words.iter().all(|word| title.contains(word))
        })
    }

    fn matches_year(&self, year: Option<u16>) -> bool {
        year.is_none_or(|year| (self.y..=self.last.unwrap_or(self.y)).contains(&year))
    }

    fn id(&self, at: usize) -> EntryId {
        let id = at as u64 + 1;
        if self.s.is_empty() {
            EntryId::Film(id)
        } else {
            EntryId::Series(id)
        }
    }
}

#[derive(Default)]
pub struct World {
    entries: Vec<Known>,
    asked: Mutex<Vec<String>>,
}

impl World {
    pub fn new(entries: impl IntoIterator<Item = Known>) -> Self {
        Self {
            entries: entries.into_iter().collect(),
            asked: Mutex::default(),
        }
    }

    pub fn full() -> Self {
        let ron = ron::Options::default().with_default_extension(Extensions::IMPLICIT_SOME);
        let entries: Vec<Known> = ron
            .from_str(include_str!("../entries.ron"))
            .expect("entries.ron");
        Self::new(entries)
    }

    /// As if the provider didn't know the first entry with this title and year.
    pub fn without(mut self, title: &str, year: u16) -> Self {
        let is_it = |entry: &Known| (entry.t.as_str(), entry.y) == (title, year);
        let at = self.entries.iter().position(is_it);
        self.entries.remove(at.expect(title));
        self
    }

    /// Every request so far.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    pub fn searches(&self) -> usize {
        self.asked()
            .iter()
            .filter(|asked| asked.starts_with("search"))
            .count()
    }

    fn note(&self, asked: String) {
        self.asked.lock().unwrap().push(asked);
    }

    fn get(&self, id: u64) -> Option<&Known> {
        self.entries.get(usize::try_from(id).ok()?.checked_sub(1)?)
    }
}

fn words_of(text: &str) -> Vec<String> {
    text.nfkd()
        .filter(|c| !is_combining_mark(*c) && !matches!(c, '\'' | '’'))
        .collect::<String>()
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

impl Provider for World {
    async fn search(&self, query: &Query) -> Result<Vec<Candidate>, ProviderError> {
        self.note(format!("search {query:?}"));
        let words = words_of(&query.title);
        let mut found: Vec<_> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(at, entry)| {
                entry.id(*at).kind() == query.kind
                    && !words.is_empty()
                    && entry.holds(&words)
                    && entry.matches_year(query.year)
            })
            .collect();
        found.sort_by_key(|(_, entry)| (words_of(&entry.t) != words, std::cmp::Reverse(entry.v)));
        Ok(found
            .into_iter()
            .take(20)
            .map(|(at, entry)| Candidate {
                id: entry.id(at),
                title: entry.t.clone(),
                original_title: entry.o.clone().unwrap_or_else(|| entry.t.clone()),
                other_titles: Vec::new(),
                year: Some(entry.y),
                last_year: None,
                running_time: None,
                last_episode_time: None,
                seasons: None,
                countries: entry.c.clone(),
            })
            .collect())
    }

    async fn by_imdb(&self, id: &str) -> Result<Option<EntryId>, ProviderError> {
        self.note(format!("imdb {id}"));
        let at: usize = id.trim_start_matches("tt").parse().unwrap();
        Ok(self.get(at as u64).map(|entry| entry.id(at - 1)))
    }

    async fn film(&self, id: u64) -> Result<Option<Film>, ProviderError> {
        self.note(format!("film {id}"));
        Ok(self
            .get(id)
            .filter(|entry| entry.s.is_empty())
            .map(|entry| Film {
                id,
                imdb_id: None,
                title: entry.t.clone(),
                original_title: entry.o.clone().unwrap_or_else(|| entry.t.clone()),
                other_titles: entry.also.clone(),
                year: Some(entry.y),
                running_time: entry.m.map(|minutes| Duration::from_secs(minutes * 60)),
                overview: None,
                genres: Vec::new(),
                countries: entry.c.clone(),
                poster: None,
                wide: None,
                rating: None,
                votes: entry.v,
                directors: Vec::new(),
                actors: Vec::new(),
                trailer: None,
            }))
    }

    async fn series(&self, id: u64) -> Result<Option<Series>, ProviderError> {
        self.note(format!("series {id}"));
        Ok(self
            .get(id)
            .filter(|entry| !entry.s.is_empty())
            .map(|entry| Series {
                id,
                title: entry.t.clone(),
                original_title: entry.o.clone().unwrap_or_else(|| entry.t.clone()),
                other_titles: entry.also.clone(),
                year: Some(entry.y),
                last_year: entry.last,
                running_time: entry.m.map(|minutes| Duration::from_secs(minutes * 60)),
                last_episode_time: entry
                    .last_m
                    .map(|minutes| Duration::from_secs(minutes * 60)),
                overview: None,
                genres: Vec::new(),
                countries: entry.c.clone(),
                poster: None,
                wide: None,
                rating: None,
                votes: entry.v,
                creators: Vec::new(),
                actors: Vec::new(),
                has_ended: false,
                next_aired: None,
                seasons: entry
                    .s
                    .iter()
                    .map(|&(number, count)| season(number, count))
                    .collect(),
            }))
    }

    async fn seasons(&self, id: u64, numbers: &[u16]) -> Result<Vec<Season>, ProviderError> {
        self.note(format!("seasons {id} {numbers:?}"));
        let seasons = self
            .get(id)
            .map(|entry| entry.s.clone())
            .unwrap_or_default();
        Ok(seasons
            .into_iter()
            .filter(|(number, _)| numbers.contains(number))
            .map(|(number, count)| Season {
                episodes: (1..=count).map(episode).collect(),
                ..season(number, count)
            })
            .collect())
    }

    async fn picture(
        &self,
        _: &PictureId,
        _: PictureUse,
    ) -> Result<Option<Vec<u8>>, ProviderError> {
        Ok(None)
    }
}

fn season(number: u16, episode_count: u16) -> Season {
    Season {
        number,
        title: None,
        overview: None,
        poster: None,
        episode_count,
        episodes: Vec::new(),
    }
}

fn episode(number: u16) -> Episode {
    Episode {
        number,
        title: None,
        overview: None,
        running_time: None,
        aired: None,
        still: None,
    }
}
