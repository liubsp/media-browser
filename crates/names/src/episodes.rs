//! Which episodes of which series a file holds.

use hunch::Property;

use crate::folders::{is_same_series, without_country};
use crate::name::{Reading, after_title, country_in, is_abbreviated, read, readable, same_title};
use crate::{Recognised, Video, film, patterns as pattern, unknown};

/// The episodes a file counts itself as, and what its name says behind them.
struct Count {
    first: u16,
    last: u16,
    rest: String,
}

impl Count {
    fn one(number: u16, rest: &str) -> Self {
        Self {
            first: number,
            last: number,
            rest: rest.to_owned(),
        }
    }
}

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
                    *number = within_season(*number, Some(season));
                }
            }
        }
        if episodes.is_empty() {
            // `Herring Season 2 (2008)`, or a comedian's film among the specials.
            let dated = own.is_film() && own.year().is_some()
                || pattern::SEASON_THEN_YEAR.is_match(self.stem)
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

    /// The episode in a series' or a season's folder whose file is counted, such as `05 - The Storm` or `Some Series 205`.
    /// hunch would look for the number anywhere in the name.
    pub fn counted(&self, own: &Reading) -> Option<Recognised> {
        let name = readable(self.stem);
        let only_number = || name.chars().all(|c| !c.is_alphabetic());
        if pattern::NUMBERED.is_match(self.stem)
            || pattern::HALF_NUMBER.is_match(self.stem)
            || pattern::DISC_TITLE.is_match(self.stem)
            || own.has(Property::Date)
            || self.stem.starts_with('[') && !only_number()
        {
            return None;
        }
        let season = self.folder_season();
        if season.is_none() && (own.year().is_some() || !self.may_hold_a_series()) {
            return None;
        }
        let count = self.count(&name, season)?;
        let Some((series, year)) = self.series(&read(""), "", false) else {
            return Some(unknown(self.under_folder()));
        };
        let title = read(&format!("S1E1 {}", count.rest)).first(Property::EpisodeTitle);
        let title = self.without_release_group(&title);
        Some(Recognised::Episode {
            series,
            year,
            season: season.unwrap_or(1),
            episodes: (count.first..=count.last).collect(),
            title: (!title.is_empty() && title != "END").then(|| title.to_owned()),
        })
    }

    /// Whether the nearest folder is named like a series and the file could be one of its episodes. The numbers on one
    /// disc of several may start again on the next.
    fn may_hold_a_series(&self) -> bool {
        let disc = |folder: &String| pattern::DISC_FOLDER.is_match(folder);
        !self.folders.last().is_none_or(disc)
            && self.folder_title().is_some()
            && self
                .nearest_folder()
                .is_some_and(|(folder, _)| !pattern::COLLECTION.is_match(folder))
            && (!pattern::GENERIC.is_match(self.stem) || pattern::PART_COUNT.is_match(self.stem))
    }

    /// The number a file's name counts by. Below only a series' folder it must look more like a count than in a
    /// season's, since `12 Boats` may be a film; and a folder with a year or release tags may hold one film in parts.
    fn count(&self, name: &str, season: Option<u16>) -> Option<Count> {
        let of_film = season.is_none() && self.folder_film().is_some_and(|film| film.sure);
        let number = |digits: &str| -> Option<u16> {
            let number = digits.parse().ok()?;
            let year = digits.len() == 4 && (1900..2100).contains(&number);
            (!year).then(|| within_season(number, season))
        };
        if let Some(found) = pattern::SEASON_COUNT.captures(self.stem)
            && season == found[1].parse().ok()
        {
            return Some(Count::one(number(&found[2])?, ""));
        }

        let title = self.folder_series().map(|series| series.title);
        let behind_title = title
            .and_then(|title| after_title(name, &title))
            .filter(|rest| !rest.is_empty());
        for (text, behind) in [(behind_title, true), (Some(name), false)] {
            let Some(text) = text else { continue };
            if let Some(found) = pattern::PART_COUNT.captures(text)
                && (season.is_some() || !behind && !of_film)
            {
                return Some(Count::one(number(&found[1])?, ""));
            }
            let Some(found) = pattern::COUNTED.captures(text) else {
                continue;
            };
            let (first, rest) = (&found["first"], &found["rest"]);
            let separator = &found["separator"];
            let spaced_sign = separator.len() > 1 && separator.contains(['-', '.']);
            let from = number(first)?;
            let clear = rest.is_empty()
                || spaced_sign
                || first.starts_with('0')
                || season.is_some() && (!behind || first.len() > 2 && from < 100);
            let part_of_film = of_film && first.len() < 2 && !separator.contains('-');
            if !clear || part_of_film {
                continue;
            }
            return match found.name("last").map(|last| last.as_str()) {
                Some(last) if last.len() != first.len() => None,
                Some(last) => Some(Count {
                    first: from,
                    last: number(last).filter(|&last| last > from)?,
                    rest: rest.to_owned(),
                }),
                None => Some(Count::one(from, rest)),
            };
        }

        let found = pattern::END_COUNT.captures(name)?;
        let first = &found["first"];
        let counts = match season {
            Some(season) => first.len() == 2 || first.parse::<u16>().ok()? / 100 == season,
            None => is_padded(first),
        };
        let rest = found.name("rest").map_or("", |rest| rest.as_str());
        counts.then(|| Some(Count::one(number(first)?, rest)))?
    }

    /// The episode in a loose file's name like `Some Series 05`.
    pub fn loose_count(&self) -> Option<Recognised> {
        let name = readable(self.stem);
        let found = pattern::END_COUNT.captures(&name)?;
        let loose = self
            .nearest_folder()
            .is_none_or(|(folder, _)| pattern::is_shelf(folder));
        let title = found.name("rest").map(|rest| rest.as_str().to_owned());
        (loose && is_padded(&found["first"]) && !pattern::GENERIC.is_match(&name)).then(|| {
            Recognised::Episode {
                series: found["name"].to_owned(),
                year: None,
                season: 1,
                episodes: vec![found["first"].parse().unwrap_or_default()],
                title: title.filter(|title| !title.is_empty()),
            }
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
        let named = readable(before);
        let file = match own.title.is_empty() {
            _ if clear && named.is_empty() => None,
            true if clear => Some(named),
            true => None,
            false => Some(own.title.clone()),
        };
        // A season's folder names the series for all its episodes alike, whatever they call it. Without one, a file that
        // names another series is believed, since the folder may be a mere shelf.
        let folder = self.folder_series().filter(|folder| {
            self.folder_season().is_some()
                || file.as_ref().is_none_or(|file| {
                    is_same_series(file, &folder.title)
                        || is_abbreviated(file, &folder.title, folder.year)
                })
        });
        let year_before = own
            .year()
            .filter(|year| !clear || before.contains(&year.to_string()));
        let country = country_in(&before.replace('_', " "));
        match (folder, file) {
            (Some(folder), _) => Some((
                with_country(folder.title, folder.country.or(country)),
                folder.year.or(year_before),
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

/// `05`, as nobody numbers a film.
fn is_padded(digits: &str) -> bool {
    digits.len() == 2 && digits.starts_with('0')
}

/// The episode a number means in a season's folder: 205 in the second season is its fifth.
fn within_season(number: u16, season: Option<u16>) -> u16 {
    let season = season.unwrap_or_default();
    if season > 0 && number / 100 == season && !number.is_multiple_of(100) {
        number % 100
    } else {
        number
    }
}

/// The title with the country that tells two series of one name apart, which hunch takes out of it.
fn with_country(title: String, country: Option<String>) -> String {
    match country {
        Some(country) if !crate::name::has_word(&title, &country) => {
            format!("{} {country}", without_country(&title))
        }
        _ => title,
    }
}
