//! Which episodes of which series a file holds.

use hunch::Property;

use crate::folders::title_of;
use crate::name::{Reading, after_title, country_in, is_abbreviated, read, readable, same_title};
use crate::{Recognised, Video, film, patterns as pattern, unknown};

impl Video<'_> {
    pub fn episode(&self, own: &Reading, folder_season: Option<u16>) -> Recognised {
        let numbered = pattern::NUMBERED.find(self.stem);
        let in_group = self.stem.starts_with('[');
        let plain = || unknown(self.shown());

        if folder_season.is_none()
            && !in_group
            && let Some(film) = self.film_with_a_number(own)
        {
            return film;
        }
        let episodes: Option<Vec<u16>> = own
            .all(Property::Episode)
            .iter()
            .map(|number| number.parse().ok())
            .collect();
        let Some(mut episodes) = episodes else {
            return plain();
        };
        let before = numbered.map_or("", |found| &self.stem[..found.start()]);
        if let Some(found) = numbered {
            // `Saga - Episode 4 - A New Tide`: as often a film's title as an episode's name.
            let film_like = folder_season.is_none()
                && own.season().is_none()
                && !readable(before).is_empty()
                && own.has(Property::EpisodeTitle)
                && pattern::SINGLE_EPISODE_WORD.is_match(found.as_str());
            if film_like {
                return plain();
            }
        } else {
            if own.has(Property::Date) && !pattern::BRACKETED_YEAR.is_match(self.stem) {
                return plain();
            }
            if pattern::HALF_NUMBER.is_match(self.stem) {
                return plain();
            }
            if folder_season.is_none() && !in_group {
                // Only a number says so: believe it behind the series' own folder name, or written as "- 07". 102 may
                // be the second episode of the first season.
                let of_folder = self
                    .folder_title()
                    .is_some_and(|title| same_title(&title, &own.title));
                let counted = pattern::DASH_COUNT.is_match(self.stem);
                let large = episodes.iter().any(|&number| number > 99);
                if !episodes.is_empty()
                    && (own.season().is_some() || large || !(of_folder || counted))
                {
                    return plain();
                }
            }
            if let Some(season) = folder_season.filter(|_| !in_group) {
                for number in &mut episodes {
                    *number = within_season(*number, season);
                }
            }
        }
        if episodes.is_empty() {
            // `Herring Season 2 (2008)`, or a comedian's film among the specials.
            let dated = own.is_film() && own.year().is_some()
                || pattern::BRACKETED_YEAR.is_match(self.stem)
                    && !pattern::SHORT_SEASON.is_match(self.stem);
            return if dated && folder_season.is_none_or(|season| season == 0) {
                self.film(own)
            } else {
                plain()
            };
        }

        let own_season = own
            .season()
            .filter(|_| numbered.is_some() || folder_season.is_none());
        let title = own.first(Property::EpisodeTitle);
        let title = self.without_release_group(&title);
        let Some((series, year)) = self.series(own, before, numbered.is_some()) else {
            return unknown(self.under_folder());
        };
        Recognised::Episode {
            series,
            year,
            season: own_season.or(folder_season).unwrap_or(1),
            episodes,
            title: (!title.is_empty() && title != "END").then(|| title.to_owned()),
        }
    }

    /// The episode in a season's folder whose file is counted, such as `05 - The Storm` or `Some Series 205`. hunch
    /// would look for the number anywhere in the name.
    pub fn counted_in(&self, season: u16) -> Option<Recognised> {
        if pattern::NUMBERED.is_match(self.stem)
            || pattern::HALF_NUMBER.is_match(self.stem)
            || self.stem.starts_with('[')
        {
            return None;
        }
        let series = self.series_folder().and_then(title_of);
        let name = readable(self.stem);
        let behind_title = series
            .and_then(|series| after_title(&name, &series))
            .filter(|rest| pattern::COUNT_ALONE.is_match(rest));
        let found = pattern::COUNTED.captures(behind_title.unwrap_or(self.stem))?;

        let first = &found["first"];
        let number = |text: &str| Some(within_season(text.parse().ok()?, season));
        let from = number(first)?;
        // 1917 is a year or a title, unless it is the seventeenth of a nineteenth season.
        if first.len() > 3 && from > 99 {
            return None;
        }
        let to = match found.name("last") {
            Some(last) if last.len() != first.len() => return None,
            Some(last) => number(last.as_str())?,
            None => from,
        };
        let Some((series, year)) = self.series(&read(""), "", false) else {
            return Some(unknown(self.under_folder()));
        };
        let title = read(&format!("S1E1 {}", &found["rest"])).first(Property::EpisodeTitle);
        let title = self.without_release_group(&title);
        Some(Recognised::Episode {
            series,
            year,
            season,
            episodes: if from < to {
                (from..=to).collect()
            } else {
                vec![from]
            },
            title: (!title.is_empty() && title != "END").then(|| title.to_owned()),
        })
    }

    /// The film in a name like `10x10 (2018)` or `Harbour - 13 (1995)`, where a number of the title looks like an
    /// episode's. The year tells: it follows a film's whole title, but only a series' name.
    fn film_with_a_number(&self, own: &Reading) -> Option<Recognised> {
        let year = own.year()?;
        let at = self.stem.rfind(&year.to_string())?;
        let before = self.stem[..at].trim_end_matches([' ', '.', '_', '(', '[', '-']);
        let of_film = match pattern::NUMBERED.find(before) {
            Some(found) if pattern::EPISODE_WORD.is_match(found.as_str()) => {
                found.end() < before.len()
            }
            Some(found) => {
                found.start() == 0
                    && found.end() == before.len()
                    && !found.as_str().contains(['s', 'S'])
            }
            None => !read(before).all(Property::Episode).is_empty(),
        };
        of_film.then(|| film(readable(before), Some(year)))
    }

    /// The series' name and year, from the file's name or its folder's. `before` is what the file's name says ahead of
    /// a clear episode number.
    fn series(&self, own: &Reading, before: &str, clear: bool) -> Option<(String, Option<u16>)> {
        let seasons = self.folder_season().is_some();
        let folder = self
            .series_folder()
            .and_then(|folder| Some((folder, title_of(folder)?)));
        let named = readable(before);
        let file = if !clear {
            // Behind only a number, a name in a season's folder may be the episode's.
            (!seasons || folder.is_none()).then(|| own.title.clone())
        } else if named.is_empty() {
            None
        } else if own.title.is_empty() {
            Some(named)
        } else {
            Some(own.title.clone())
        };
        let file = file.filter(|title| !title.is_empty());

        // The folder spells the title for all its episodes alike; but a file that names another series is believed,
        // since the folder may be a mere shelf.
        let folder = folder.filter(|(_, title)| {
            file.as_ref()
                .is_none_or(|file| same_title(file, title) || is_abbreviated(file, title))
        });
        let year_before = own
            .year()
            .filter(|year| !clear || before.contains(&year.to_string()));
        let country = country_in(&before.replace('_', " "));
        match (folder, file) {
            (Some((name, title)), _) => Some((
                with_country(title, country_in(&name.replace('_', " ")).or(country)),
                series_year(name)
                    .filter(|year| !name.starts_with(&year.to_string()))
                    .or(year_before),
            )),
            (None, Some(title)) => {
                // hunch may have taken a series named by a year for its year.
                let year = year_before.filter(|year| year.to_string() != title);
                Some((with_country(title, country), year))
            }
            (None, None) => None,
        }
    }

    /// The episode's title without the group behind it, as in `S02E05.The.Storm-GRP` or `S02E05-GRP`.
    fn without_release_group<'t>(&self, title: &'t str) -> &'t str {
        match pattern::RELEASE_GROUP.captures(self.stem) {
            Some(group) if !self.stem.contains(' ') => {
                let title = title.strip_suffix(&group[1]).unwrap_or(title);
                title.trim_end_matches(['-', ' '])
            }
            _ => title,
        }
    }
}

/// The episode a number means in a season's folder: 205 in the second season is its fifth.
fn within_season(number: u16, season: u16) -> u16 {
    if season > 0 && number / 100 == season && !number.is_multiple_of(100) {
        number % 100
    } else {
        number
    }
}

/// The year in a series' folder name, the first of several.
fn series_year(folder: &str) -> Option<u16> {
    match pattern::YEARS.captures(folder) {
        Some(years) => years[1].parse().ok(),
        None => read(folder).year(),
    }
}

/// The title with the country that tells two series of one name apart, which hunch takes out of it.
fn with_country(title: String, country: Option<String>) -> String {
    match country {
        Some(country) if !crate::name::has_word(&title, &country) => format!("{title} {country}"),
        _ => title,
    }
}
