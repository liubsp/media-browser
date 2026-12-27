//! What the lookup found out about videos, by which they appear under another title, among another series or as a film.
//! A video's link has no part in it.

use std::collections::HashMap;
use std::sync::Arc;

use media_browser_names::Recognised;

use super::catalogue::{Item, SeriesId, fold};
use crate::link::MediaId;

/// The videos and series the lookup found, by what they are as their names tell it.
#[derive(Debug, Default, PartialEq)]
pub struct Known {
    pub films: HashMap<MediaId, KnownFilm>,
    pub series: HashMap<SeriesId, Arc<KnownSeries>>,
}

#[derive(Debug, PartialEq)]
pub struct KnownFilm {
    pub title: String,
    pub year: Option<u16>,
    /// All names it is found by.
    pub names: Vec<String>,
    /// Those who made it or play in it. It is found by them as well.
    pub people: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct KnownSeries {
    /// The one id of all series that turned out to be the same.
    pub id: SeriesId,
    pub title: String,
    pub year: Option<u16>,
    /// All names it is found by.
    pub names: Vec<String>,
    /// Those who made it or play in it. It is found by them as well.
    pub people: Vec<String>,
    /// Whether the second way to read the names of its files led to it.
    pub is_other_reading: bool,
    /// By season and number.
    pub titles: HashMap<(u16, u16), String>,
}

impl Known {
    /// The id under which a series is shown.
    pub fn series_id(&self, id: SeriesId) -> SeriesId {
        self.series.get(&id).map_or(id, |series| series.id)
    }

    /// The video as it is to be shown.
    pub fn place(&self, item: &Arc<Item>) -> Arc<Item> {
        if let Some(film) = self.films.get(&item.id) {
            let mut placed = Item::clone(item);
            placed.recognised = Recognised::Film {
                title: film.title.clone(),
                year: film.year.or(item.year()),
            };
            placed.series = None;
            placed.search = format!("{} {}", item.search, fold(&film.names.join(" ")));
            placed.people = fold(&film.people.join(" ")).into();
            return Arc::new(placed);
        }
        match item.series.and_then(|series| self.series.get(&series)) {
            Some(series) => Arc::new(series.place(item)),
            None => Arc::clone(item),
        }
    }
}

impl KnownSeries {
    fn place(&self, item: &Item) -> Item {
        let mut placed = item.clone();
        if self.is_other_reading
            && let Some(other @ Recognised::Episode { .. }) = &item.other
        {
            placed.recognised = other.clone();
        }
        let Recognised::Episode {
            series,
            year,
            season,
            episodes,
            title,
        } = &mut placed.recognised
        else {
            return placed;
        };
        series.clone_from(&self.title);
        *year = self.year;
        let known = episodes
            .iter()
            .filter_map(|episode| Some((episode, self.titles.get(&(*season, *episode))?)));
        // `Episode 5` says less than a name of its own in the file's.
        let has_own = title.is_some();
        let is_telling = |(episode, title): &(&u16, &String)| {
            let word = title.strip_suffix(&episode.to_string());
            let is_counted =
                word.is_some_and(|word| word.trim_end().chars().all(char::is_alphabetic));
            !(has_own && is_counted)
        };
        let titles: Vec<&str> = known
            .filter(is_telling)
            .map(|(_, title)| &**title)
            .collect();
        if !titles.is_empty() {
            *title = Some(titles.join(" / "));
        }
        placed.series = Some(self.id);
        placed.series_search =
            format!("{} {}", item.series_search, fold(&self.names.join(" "))).into();
        placed.people = fold(&self.people.join(" ")).into();
        placed.search = format!("{} {}", item.search, fold(&titles.join(" ")));
        placed
    }
}
