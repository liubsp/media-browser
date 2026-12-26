//! What the folders above a video say about it.

use crate::marks::is_numbered;
use crate::name::{
    after_title, country_in, film_name, is_title, read, readable, season_folder, tidy,
};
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
    if pattern::is_shelf(folder) {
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
        .is_some_and(|year| year.start() > 0 && !is_numbered(folder));
    let (title, year) = if dated {
        film_name(folder, read(folder).year)
    } else if let Recognised::Film { title, year } = alone.recognise() {
        (title, year)
    } else {
        return None;
    };
    // `The Collection (2012)` may be a film, or hold several.
    let several = pattern::COLLECTION.is_match(folder);
    (!several || year.is_some()).then(|| FolderFilm {
        title,
        year,
        sure: !several
            && (pattern::BRACKETED_YEAR.is_match(folder) || pattern::TAG.is_match(folder)),
    })
}

/// A series as its folders name it.
pub struct Series {
    pub title: String,
    pub year: Option<u16>,
    pub country: Option<String>,
}

/// Where a season's folder is, and the series' title its own name holds, if any.
pub struct SeasonPlace {
    pub at: usize,
    season: u16,
    pub title: String,
}

impl Video<'_> {
    /// The nearest folder that isn't just one disc or one quality of a film, below the folders above it.
    pub fn nearest_folder(&self) -> Option<Video<'_>> {
        let whole = |folder: &String| !is_part_of_work(folder);
        let at = self.folders.iter().rposition(whole)?;
        Some(Video {
            folders: &self.folders[..at],
            stem: &self.folders[at],
        })
    }

    pub fn folder_film(&self) -> Option<FolderFilm> {
        film_in(self.nearest_folder()?.stem)
    }

    /// The nearest folder, if its own name says which film or episode it holds.
    pub fn telling_folder(&self) -> Option<Video<'_>> {
        self.nearest_folder().filter(|folder| {
            is_numbered(folder.stem) || film_in(folder.stem).is_some_and(|film| film.sure)
        })
    }

    /// The title of the nearest folder, unless it is only a shelf.
    pub fn folder_title(&self) -> Option<String> {
        title_of(self.nearest_folder()?.stem)
    }

    /// The season the folders give, the nearest first: `Series S01-S03/Season 2` is season 2.
    pub fn folder_season(&self) -> Option<u16> {
        self.season_place().map(|place| place.season)
    }

    pub fn season_place(&self) -> Option<SeasonPlace> {
        let mut places = (0..self.folders.len()).rev();
        places.find_map(|at| self.season_at(at))
    }

    fn season_at(&self, at: usize) -> Option<SeasonPlace> {
        let folder = &self.folders[at];
        let counted = is_numbered(self.stem) || pattern::COUNTED.is_match(self.stem);
        if let Some((season, title)) = season_folder(folder) {
            // `Herring Season 2 (2008)` is a film, unless its files are counted.
            let dated = !title.is_empty() && pattern::BRACKETED_YEAR.is_match(folder);
            return (counted || !dated).then_some(SeasonPlace { at, season, title });
        }
        let name = readable(folder);
        // Below the series' folder a number alone, or behind a word nobody told us if the file bears the series' title:
        // `Kalevipoeg/Osa 2/Kalevipoeg 03`.
        if let Some(above) = at.checked_sub(1).map(|above| &self.folders[above])
            && season_folder(above).is_none()
            && let Some(title) = title_of(above)
        {
            let of_series = || after_title(self.stem, &title).is_some_and(|rest| !rest.is_empty());
            let number = match name.split_once(' ') {
                None => name.as_str(),
                Some((word, number)) if word.chars().all(char::is_alphabetic) && of_series() => {
                    number
                }
                Some(_) => "",
            };
            // `Crime/24` is more likely a series.
            let season = number.parse().ok().filter(|season| *season < 21);
            if let Some(season) = season.filter(|_| number.len() < 3 && !is_part_of_work(folder)) {
                let title = String::new();
                return Some(SeasonPlace { at, season, title });
            }
        }
        // `Coral 2/03.mkv`: only a counted file tells a season from a second film. It may not name another season or
        // bear the folder's whole name, as in `Area 5/Area 5 - 03`.
        let found = pattern::TITLE_AND_DIGIT.captures(&name)?;
        let (title, season) = (found[1].to_owned(), found[2].parse().ok()?);
        let file = readable(self.stem);
        let count = pattern::END_COUNT.captures(&file);
        // `Coral 2/Coral.II.1979`
        let end_count = count.is_some_and(|found| !pattern::YEAR.is_match(&found["first"]));
        let of_season = (counted || end_count)
            && after_title(&file, &name).is_none()
            && read(self.stem).season().is_none_or(|own| own == season)
            && !is_part_of_work(folder);
        of_season.then_some(SeasonPlace { at, season, title })
    }

    /// The series the folders name: the season's folder or the one above it. A folder further up with the same title
    /// gives the title, the year and the country, since all seasons share it.
    pub fn folder_series(&self) -> Option<Series> {
        // The first of several years: `Coral (2001-2005)`.
        let years = |folder: &str| pattern::YEARS.captures(folder)?[1].parse().ok();
        let named = |title: String, folder: &str| Series {
            title,
            year: years(folder).or_else(|| read(folder).year),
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
            // `Dark/2017/S01E01`
            let year = place.is_none()
                && pattern::YEAR.is_match(folder)
                && self.folders.first() != Some(folder);
            if is_part_of_work(folder) || only_season || year {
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

    /// The file's name behind the folders that make it readable, for a file named only by a number or a word.
    pub fn under_folder(&self) -> String {
        let folders = || self.folders.iter();
        let named = folders()
            .rposition(|folder| {
                title_of(folder).is_some()
                    && !pattern::PIECE_FOLDER.is_match(folder)
                    && !pattern::EXTRAS_FOLDER.is_match(folder)
                    && !pattern::SAMPLES_FOLDER.is_match(folder)
            })
            .or_else(|| folders().rposition(|folder| !pattern::is_shelf(folder)))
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

/// Whether a folder of this name holds only what comes with a film or a series beside it: samples, trailers, extras.
pub fn is_bonus_folder(folder: &str) -> bool {
    let folder = tidy(folder);
    pattern::SAMPLES_FOLDER.is_match(&folder)
        || pattern::BONUS_FOLDER.is_match(&folder)
        || pattern::EXTRAS_FOLDER.is_match(&folder)
}

/// Whether a folder of this name holds many works or anything else, such as `Films` and `Downloads`.
pub fn is_shelf(folder: &str) -> bool {
    pattern::is_shelf(&tidy(folder))
}

/// Whether a folder is a series' own, or a season's, by the name of the folder `inner` in it, which holds a season or an
/// episode: `Coral` around `Season 1` and around `Coral S01`, but not `Holidays` around `Coral S01`.
pub fn is_series_folder(folder: &str, inner: &str) -> bool {
    let (folder, inner) = (tidy(folder), tidy(inner));
    let title = match season_folder(&inner) {
        Some((_, title)) => title,
        None if is_numbered(&inner) => read(&inner).title,
        // A bare number may count anything.
        None => return false,
    };
    let is_season = season_folder(&folder).is_some_and(|(_, title)| title.is_empty());
    let own = title_of(&folder);
    is_season || own.is_some_and(|own| title.is_empty() || is_same_series(&own, &title))
}

/// Whether a folder of this name holds a part of whatever the folder around it is: a season, a disc, a quality, or just
/// a number.
pub fn is_piece_folder(folder: &str) -> bool {
    let folder = tidy(folder);
    is_part_of_work(&folder)
        || pattern::PIECE_FOLDER.is_match(&folder)
        || season_folder(&folder).is_some_and(|(_, title)| title.is_empty())
}

/// Whether a folder's own name is that of a release of the video with this file name: its title with a quality or a
/// season. `Lisbon 1080p` is none of `The tram`, nor of `01`. A year, a group and a disc say nothing: `Lisbon 2019`,
/// `Urlaub-USA` and `Hochzeit CD1` may hold anything. So may `Ski Season 3`, unless the video is an episode by its name.
pub fn is_release_of(folder: &str, stem: &str) -> bool {
    let (folder, stem) = (tidy(folder), tidy(stem));
    let mut tags = pattern::TAG.captures_iter(&folder);
    let is_release = tags.any(|tag| !pattern::DISC_TAG.is_match(&tag[1]));
    let is_release = is_release || season_folder(&folder).is_some() && is_numbered(&stem);
    let title = |name: &str| title_of(&pattern::RELEASE_GROUP.replace(name, ""));
    let titles = title(&folder).zip(title(&stem));
    is_release
        && !is_piece_folder(&folder)
        && titles.is_some_and(|(folder, video)| is_same_series(&folder, &video))
}

/// Whether a folder holds only one disc or one quality of what the folder above it names.
fn is_part_of_work(folder: &str) -> bool {
    pattern::DISC_FOLDER.is_match(folder) || pattern::is_quality(folder)
}

/// Whether two titles name one series, though only one may tell its country.
pub fn is_same_series(a: &str, b: &str) -> bool {
    let (a, b) = (without_country(a), without_country(b));
    is_title(a, b) || is_title(b, a)
}

/// The title without a country at its end.
pub fn without_country(title: &str) -> &str {
    let country = title.rsplit_once(' ');
    country.map_or(title, |(rest, last)| {
        country_in(last).map_or(title, |_| rest)
    })
}

/// The title a folder bears, unless it is only a shelf.
pub fn title_of(folder: &str) -> Option<String> {
    if pattern::is_shelf(folder) {
        return None;
    }
    let title = match season_folder(folder) {
        Some((_, title)) => title,
        None if is_numbered(folder) => read(folder).title,
        // hunch reads `Room 104` as an episode, but nobody names a folder of several so.
        None => film_name(folder, read(folder).year).0,
    };
    Some(title).filter(|title| !title.is_empty())
}
