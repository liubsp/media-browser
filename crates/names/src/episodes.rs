//! Which episodes of which series a file holds.

use hunch::Property;

use crate::folders::{is_same_series, title_of, without_country};
use crate::marks::{Kind, is_numbered, marks, numbered, season_in};
use crate::name::{Reading, after_title, country_in, episode_title, read, readable, same_title};
use crate::{Recognised, Video, film, patterns as pattern, unknown};

impl Video<'_> {
    pub fn episode(&self, own: &Reading, folder_season: Option<u16>) -> Recognised {
        let numbered = numbered(self.stem);
        let in_group = self.stem.starts_with('[');
        let plain = || unknown(self.shown());

        if folder_season.is_none()
            && !in_group
            && let Some(film) = self.film_with_a_number(own)
        {
            return film;
        }
        let numbers = own.found.all(Property::Episode).into_iter();
        let Ok(mut episodes) = numbers.map(str::parse).collect::<Result<Vec<u16>, _>>() else {
            return plain();
        };
        let at = numbered.as_ref().map(|(at, _)| at);
        let before = at.map_or("", |at| &self.stem[..at.start]);
        if let Some((at, by_word)) = &numbered {
            // `Saga - Episode 4 - A New Tide`: as often a film's title as an episode's name, unless its folder is the
            // series'.
            let film_like = folder_season.is_none()
                && own.season().is_none()
                && *by_word
                && !readable(before).is_empty()
                && own.has(Property::EpisodeTitle)
                && episodes.iter().all(|&number| number < 10)
                && !self.stem[at.clone()].contains('0')
                && self
                    .folder_title()
                    .is_none_or(|title| !is_same_series(&own.title, &title));
            if film_like {
                return plain();
            }
        } else {
            // Only a number says so: without a season's folder believe it behind the series' own folder name, or
            // written as "- 07". 102 may be the second episode of the first season.
            let of_series = || {
                let title = self.folder_title();
                title.is_some_and(|title| same_title(&title, &own.title))
                    || pattern::DASH_COUNT.is_match(self.stem)
            };
            let loose = folder_season.is_none() && !in_group && !episodes.is_empty();
            if own.has(Property::Date) && !pattern::BRACKETED_YEAR.is_match(self.stem)
                || pattern::HALF_NUMBER.is_match(self.stem)
                || loose && (own.season().is_some() || !of_series())
            {
                return plain();
            }
            if let Some(season) = folder_season.filter(|_| !in_group) {
                for number in &mut episodes {
                    *number = within_season(*number, Some(season));
                }
            }
        }
        if episodes.is_empty() {
            // `Herring Season 2 (2008)`, or a comedian's film among the specials.
            let dated = own.found.is_movie() && own.year.is_some()
                || pattern::BRACKETED_YEAR.is_match(self.stem)
                || marks(self.stem).iter().any(|mark| {
                    let year = pattern::ANY_YEAR.find(&self.stem[mark.at.end..]);
                    mark.kind == Kind::Season && year.is_some_and(|year| year.start() < 2)
                });
            return if dated && folder_season.is_none_or(|season| season == 0) {
                self.film(own)
            } else {
                plain()
            };
        }

        let title = own.found.first(Property::EpisodeTitle);
        let title = at.map_or(title.unwrap_or_default(), |at| {
            let behind = &self.stem[at.end..];
            // `5 серия 2 сезон`
            let season = marks(behind).into_iter().next().filter(|mark| {
                mark.kind == Kind::Season
                    && !behind[..mark.at.start].contains(char::is_alphanumeric)
            });
            &behind[season.map_or(0, |mark| mark.at.end)..]
        });
        let title = episode_title(title, !self.stem.contains(' '));
        let Some((series, year)) = self.series(own, before, numbered.is_some()) else {
            return unknown(self.under_folder());
        };
        Recognised::Episode {
            series,
            year,
            season: own.season().or(folder_season).unwrap_or(1),
            episodes,
            title,
        }
    }

    /// The episode in a series' or a season's folder whose file is counted, such as `05 - The Storm` or `Coral 205`.
    /// hunch would look for the number anywhere in the name.
    pub fn counted(&self, own: &Reading) -> Option<Recognised> {
        let name = readable(self.stem);
        let only_number = || name.chars().all(|c| !c.is_alphabetic());
        if is_numbered(self.stem)
            || pattern::HALF_NUMBER.is_match(self.stem)
            || pattern::DISC_TITLE.is_match(self.stem)
            || own.has(Property::Date)
            || self.stem.starts_with('[') && !only_number()
        {
            return None;
        }
        let season = self.folder_season();
        // The numbers on one disc of several may start again on the next.
        let folder = self.folders.last();
        let on_disc = folder.is_some_and(|folder| pattern::DISC_FOLDER.is_match(folder));
        if season.is_none() && (on_disc || own.year.is_some() || !self.may_hold_a_series()) {
            return None;
        }
        let (episodes, rest) = self.count(&name, season)?;
        let Some((series, year)) = self.series(&read(""), "", false) else {
            return Some(unknown(self.under_folder()));
        };
        Some(Recognised::Episode {
            series,
            year,
            season: season.unwrap_or(1),
            episodes,
            title: episode_title(&rest, !self.stem.contains(' ')),
        })
    }

    /// Whether the nearest folder is named like a series and the file could be one of its episodes.
    pub fn may_hold_a_series(&self) -> bool {
        let folder = self.nearest_folder();
        folder.is_some_and(|folder| {
            title_of(folder.stem).is_some() && !pattern::COLLECTION.is_match(folder.stem)
        }) && (!pattern::GENERIC.is_match(self.stem) || !marks(self.stem).is_empty())
    }

    /// The episodes a file's name counts itself as, and what it says behind them. Below only a series' folder it must
    /// look more like a count than in a season's, since `12 Boats` may be a film; and a folder with a year or release
    /// tags may hold one film in parts.
    fn count(&self, name: &str, season: Option<u16>) -> Option<(Vec<u16>, String)> {
        let of_film = season.is_none() && self.folder_film().is_some_and(|film| film.sure);
        let number = |digits: &str| -> Option<u16> {
            let number = digits.parse().ok()?;
            let year = digits.len() == 4 && (1900..2100).contains(&number);
            (!year).then(|| within_season(number, season))
        };
        if let Some(found) = pattern::SEASON_COUNT.captures(self.stem)
            && season == found[1].parse().ok()
        {
            return Some((vec![number(&found[2])?], String::new()));
        }

        let title = self.folder_series().map(|series| series.title);
        let behind_title = title
            .and_then(|title| after_title(name, &title))
            .filter(|rest| !rest.is_empty());
        for (text, behind) in [(behind_title, true), (Some(name), false)] {
            let Some(text) = text else { continue };
            if let Some(mark) = marks(text).first()
                && mark.at.start == 0
                && mark.kind == Kind::Part
            {
                // The parts of a film are few and seldom written with a zero.
                if of_film && !text[mark.at.clone()].contains(" 0") {
                    continue;
                }
                let rest = text[mark.at.end..].trim_start_matches([' ', '-', '.', '_', ':']);
                return Some((vec![within_season(mark.number, season)], rest.to_owned()));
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
                || season.is_some() && !behind;
            let part_of_film = of_film && first.len() < 2 && !separator.contains('-');
            if !clear || part_of_film {
                continue;
            }
            let last = found.name("last").map(|last| last.as_str());
            let last = last.map_or(Some(from), number)?;
            return (last >= from).then(|| ((from..=last).collect(), rest.to_owned()));
        }

        let found = pattern::END_COUNT.captures(name)?;
        let first = &found["first"];
        let counts = match season {
            Some(season) => first.len() == 2 || first.parse::<u16>().ok()? / 100 == season,
            None => is_padded(first),
        };
        let rest = found.name("rest").map_or("", |rest| rest.as_str());
        counts.then(|| Some((vec![number(first)?], rest.to_owned())))?
    }

    /// The episode in a loose file's name like `Some Series 05`.
    pub fn loose_count(&self) -> Option<Recognised> {
        let name = readable(self.stem);
        let found = pattern::END_COUNT.captures(&name)?;
        let folder = self.nearest_folder();
        let loose = folder.is_none_or(|folder| pattern::is_shelf(folder.stem));
        (loose && is_padded(&found["first"])).then(|| Recognised::Episode {
            series: found["name"].to_owned(),
            year: None,
            season: 1,
            episodes: vec![found["first"].parse().unwrap_or_default()],
            title: found.name("rest").map(|rest| rest.as_str().to_owned()),
        })
    }

    /// The film in a name like `10x10 (2018)` or `Harbour - 13 (1995)`, where a number of the title looks like an
    /// episode's. The year tells: it follows a film's whole title, but only a series' name.
    fn film_with_a_number(&self, own: &Reading) -> Option<Recognised> {
        let year = own.year?;
        let at = self.stem.rfind(&year.to_string())?;
        let before = self.stem[..at].trim_end_matches([' ', '.', '_', '(', '[', '-']);
        let of_film = match numbered(before) {
            // `Saga Episode 4 New Tide (1977)`, `Episode 50 (2011)`
            // but not `Series 5 серия 2 сезон 2020`
            Some((_, true)) if season_in(before, false).is_some() => false,
            Some((at, true)) => at.end < before.len() || at.start == 0,
            Some((at, false)) => at == (0..before.len()),
            None => read(before).has(Property::Episode),
        };
        of_film.then(|| film(readable(before), Some(year)))
    }

    /// The series' name and year, from the file's name or its folder's. `before` is what the file's name says ahead of
    /// a clear episode number.
    fn series(&self, own: &Reading, before: &str, clear: bool) -> Option<(String, Option<u16>)> {
        let file = Some(own.title.clone()).filter(|title| !title.is_empty());
        // A season's folder names the series for all its episodes alike, whatever they call it. Without one, a file
        // that names another series is believed, since the folder may be a mere shelf.
        let folder = self.folder_series().filter(|folder| {
            // `2019/Season 2/Tide.S02E03`
            self.folder_season().is_some() && !pattern::YEAR.is_match(&folder.title)
                || file
                    .as_ref()
                    .is_none_or(|file| is_same_series(file, &folder.title))
        });
        let year = own
            .year
            .filter(|year| !clear || before.contains(&year.to_string()));
        let country = country_in(&before.replace('_', " "));
        let (title, year, country) = match folder {
            Some(folder) => (
                folder.title,
                folder.year.or(year),
                folder.country.or(country),
            ),
            None => (file?, year, country),
        };
        // `2012.S01E01`: a series may be named by a year.
        let year = year.filter(|year| year.to_string() != title);
        Some((with_country(title, country), year))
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
