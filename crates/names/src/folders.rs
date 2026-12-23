//! What the folders above a video say about it.

use hunch::Property;

use crate::name::{after_title, country_in, is_title, read, readable, season_folder};
use crate::{Recognised, Video, patterns as pattern};

/// A film as its folder names it.
pub struct FolderFilm {
    pub title: String,
    pub year: Option<u16>,
    /// Whether the name has a bracketed year or release tags, so that it can't be just any folder.
    pub sure: bool,
}

/// The film a folder's own name gives.
pub fn film_in(folder: &str) -> Option<FolderFilm> {
    if pattern::is_shelf(folder) || pattern::COLLECTION.is_match(folder) {
        return None;
    }
    let alone = Video {
        folders: &[],
        stem: folder,
    };
    // Before a bracketed year stands a title, whatever words it holds.
    let dated = pattern::BRACKETED_YEAR
        .find_iter(folder)
        .last()
        .filter(|year| year.start() > 0)
        .filter(|_| !pattern::NUMBERED.is_match(folder) && !pattern::SHORT_SEASON.is_match(folder));
    let film = match dated {
        Some(year) => Recognised::Film {
            title: alone.film_title(&read(folder)),
            year: year
                .as_str()
                .trim_matches(['(', ')', '[', ']'])
                .parse()
                .ok(),
        },
        None => alone.recognise(),
    };
    match film {
        Recognised::Film { title, year } => Some(FolderFilm {
            title,
            year,
            sure: pattern::BRACKETED_YEAR.is_match(folder) || read(folder).has_release_tag(),
        }),
        _ => None,
    }
}

/// A series as its folders name it.
pub struct Series {
    pub title: String,
    pub year: Option<u16>,
    pub country: Option<String>,
}

/// Where a season's folder is, and the series' title its own name holds, if any.
struct SeasonPlace {
    at: usize,
    season: u16,
    title: String,
}

impl Video<'_> {
    /// The nearest folder that isn't just one disc or one quality of a film, with the folders above it.
    pub fn nearest_folder(&self) -> Option<(&str, &[String])> {
        let at = self
            .folders
            .iter()
            .rposition(|folder| !is_part_of_work(folder))?;
        Some((&self.folders[at], &self.folders[..at]))
    }

    pub fn folder_film(&self) -> Option<FolderFilm> {
        film_in(self.nearest_folder()?.0)
    }

    /// The nearest folder, if its own name says which film or episode it holds.
    pub fn telling_folder(&self) -> Option<(&str, &[String])> {
        let (folder, above) = self.nearest_folder()?;
        (pattern::NUMBERED.is_match(folder) || film_in(folder).is_some_and(|film| film.sure))
            .then_some((folder, above))
    }

    /// The title of the nearest folder, unless it is only a shelf.
    pub fn folder_title(&self) -> Option<String> {
        let (folder, _) = self.nearest_folder()?;
        title_of(folder)
    }

    /// The season the folders give, the nearest first: `Series S01-S03/Season 2` is season 2.
    pub fn folder_season(&self) -> Option<u16> {
        self.season_place().map(|place| place.season)
    }

    fn season_place(&self) -> Option<SeasonPlace> {
        (0..self.folders.len())
            .rev()
            .find_map(|at| self.season_at(at))
    }

    fn season_at(&self, at: usize) -> Option<SeasonPlace> {
        let folder = &self.folders[at];
        let place = |season, title| Some(SeasonPlace { at, season, title });
        if let Some((season, title)) = season_folder(folder) {
            // `Herring Season 2 (2008)` is a film, unless its files are counted.
            let counted =
                pattern::NUMBERED.is_match(self.stem) || pattern::COUNTED.is_match(self.stem);
            let dated = !title.is_empty() && pattern::BRACKETED_YEAR.is_match(folder);
            let film = dated
                && (!counted
                    || film_in(folder).is_some_and(|film| {
                        !pattern::NUMBERED.is_match(self.stem)
                            && after_title(self.stem, &film.title).is_some()
                    }));
            return if film { None } else { place(season, title) };
        }
        let name = readable(folder);
        // Only a number below the series' folder, alone or behind its title again.
        if let Some(above) = at.checked_sub(1).map(|above| &self.folders[above])
            && season_folder(above).is_none()
            && let Some(title) = title_of(above)
            && let Some(number) = Some(name.as_str())
                .filter(|name| is_season_number(name))
                .or_else(|| after_title(&name, &title).filter(|rest| is_season_number(rest)))
        {
            return place(number.parse().ok()?, String::new());
        }
        // `Coral 2/03.mkv`: only a counted file tells a season from a second film.
        if is_part_of_work(folder) || pattern::PIECE_FOLDER.is_match(folder) {
            return None;
        }
        let found = pattern::TITLE_AND_DIGIT.captures(&name)?;
        let season = found[2].parse().ok()?;
        let own = read(self.stem);
        let counted = pattern::COUNTED.is_match(self.stem)
            || pattern::PART_COUNT.is_match(self.stem)
            || own.title.is_empty() && own.season() == Some(season);
        let nearest = self.folders[at + 1..].iter().all(|f| is_part_of_work(f));
        if counted && nearest && !pattern::is_shelf(folder) && title_of(folder).is_some() {
            return place(season, found[1].to_owned());
        }
        None
    }

    /// The series the folders name: the season's folder or the one above it. A folder further up with the same title
    /// gives the title, the year and the country, since all seasons share it.
    pub fn folder_series(&self) -> Option<Series> {
        let named = |title: String, folder: &str| Series {
            title,
            year: series_year(folder),
            country: country_in(&folder.replace('_', " ")),
        };
        let place = self.season_place();
        let mut series = place
            .as_ref()
            .filter(|place| !place.title.is_empty())
            .map(|place| named(place.title.clone(), &self.folders[place.at]));
        let above = place.as_ref().map_or(self.folders.len(), |place| place.at);
        for folder in self.folders[..above].iter().rev() {
            let only_season = season_folder(folder).is_some_and(|(_, title)| title.is_empty());
            if is_part_of_work(folder) || pattern::YEAR_FOLDER.is_match(folder) || only_season {
                continue;
            }
            let Some(title) = title_of(folder) else {
                break;
            };
            let found = named(title, folder);
            series = Some(match series {
                None => found,
                Some(below) if is_same_series(&found.title, &below.title) => Series {
                    year: found.year.or(below.year),
                    country: found.country.or(below.country),
                    ..found
                },
                Some(below) => return Some(below),
            });
        }
        // `Season 2 - Coral`: behind the season stands its own name, unless nothing else names the series.
        series.or_else(|| {
            let folder = &self.folders[place?.at];
            let found = pattern::LEADING_SEASON.captures(folder)?;
            Some(named(readable(&found[1]), folder))
        })
    }

    /// Whether the file is named by its folder's title and a number, like `Amber (1995)/Amber 2`: a part or another film.
    pub fn is_numbered_like_folder(&self) -> bool {
        let Some(title) = self.folder_title() else {
            return false;
        };
        after_title(&readable(self.stem), &title).is_some_and(|rest| {
            matches!(rest.len(), 1..=3) && rest.chars().all(|c| c.is_ascii_digit())
        })
    }

    /// The file's name behind the folders that make it readable, for a file named only by a number or a word.
    pub fn under_folder(&self) -> String {
        let named = self
            .folders
            .iter()
            .rposition(|folder| {
                !pattern::is_shelf(folder)
                    && !pattern::PIECE_FOLDER.is_match(folder)
                    && !pattern::EXTRAS_FOLDER.is_match(folder)
                    && !pattern::SAMPLES_FOLDER.is_match(folder)
                    && season_folder(folder).is_none_or(|(_, title)| !title.is_empty())
            })
            .or_else(|| {
                self.folders.iter().rposition(|folder| {
                    folder.chars().any(char::is_alphabetic) && !pattern::is_shelf(folder)
                })
            })
            .unwrap_or(self.folders.len());
        let mut shown: Vec<String> = self.folders[named..]
            .iter()
            .filter(|folder| !pattern::YEAR.is_match(folder))
            .map(|folder| readable(folder))
            .collect();
        if shown.is_empty() || !pattern::NOTHING_SAID.is_match(self.stem) {
            shown.push(readable(self.stem));
        }
        shown.join(" ")
    }
}

/// Whether a folder holds only one disc or one quality of what the folder above it names.
fn is_part_of_work(folder: &str) -> bool {
    pattern::DISC_FOLDER.is_match(folder) || pattern::is_quality(folder)
}

fn is_season_number(name: &str) -> bool {
    // `Crime/24` is more likely a series.
    name.len() < 3 && name.parse::<u8>().is_ok_and(|number| number < 21)
}

/// Whether two titles name one series, though only one may tell its country.
pub fn is_same_series(a: &str, b: &str) -> bool {
    let (a, b) = (without_country(a), without_country(b));
    is_title(a, b) || is_title(b, a)
}

/// The title without a country at its end.
pub fn without_country(title: &str) -> &str {
    match title.rsplit_once(' ') {
        Some((title, last)) if country_in(last).is_some() => title,
        _ => title,
    }
}

/// The year in a series' folder name, the first of several.
fn series_year(folder: &str) -> Option<u16> {
    let year = match pattern::YEARS.captures(folder) {
        Some(years) => years[1].parse().ok(),
        None => read(folder).year(),
    };
    // `1923` is a title.
    year.filter(|year| !folder.starts_with(&year.to_string()))
}

/// The title a folder bears, unless it is only a shelf.
pub fn title_of(folder: &str) -> Option<String> {
    if pattern::is_shelf(folder) || pattern::YEAR_FOLDER.is_match(folder) {
        return None;
    }
    let title = match (season_folder(folder), film_in(folder)) {
        (Some((_, title)), _) => title,
        (None, Some(film)) => film.title,
        // hunch reads `Room 104` as an episode.
        (None, None) => Some(read(folder))
            .filter(|own| !own.has(Property::Episode) || pattern::NUMBERED.is_match(folder))
            .map(|own| own.title)
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| readable(folder)),
    };
    Some(pattern::COMPLETE_SERIES.replace(&title, "").into_owned())
        .filter(|title| !title.is_empty())
}
