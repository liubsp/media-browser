//! Turns a video's path inside a library into the film, episode or extra it is.
//!
//! `hunch` reads the pattern of a name (title, year, `S01E02`, release tags). This crate decides what that reading is
//! worth: which files are extras, when a bare number is an episode, whether the folder or the file names the film, and
//! when a guess would be worse than showing the plain name.

mod name;
mod patterns;

use std::path::{Component, Path};

use hunch::Property;

use name::{Reading, has_word, is_related, read, readable, same_title};
use patterns as pattern;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recognised {
    Film {
        title: String,
        year: Option<u16>,
    },
    /// One or more episodes in one file. Season 0 holds the specials; a series numbered from its first episode
    /// without seasons is season 1.
    Episode {
        series: String,
        year: Option<u16>,
        season: u16,
        /// Never empty.
        episodes: Vec<u16>,
        title: Option<String>,
    },
    /// A sample, trailer, featurette or other bonus: not a film or an episode of its own.
    Extra,
    /// A video whose name doesn't tell what it is, under the most readable title its path gives.
    Unknown {
        title: String,
    },
}

/// Reads `inside`, a video's path relative to the root of its library.
pub fn recognise(inside: &Path) -> Recognised {
    let mut folders: Vec<String> = inside
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name::tidy(&name.to_string_lossy())),
            _ => None,
        })
        .collect();
    let file = folders.pop().unwrap_or_default();
    let stem = pattern::EXTENSION.replace(&file, "").into_owned();
    let recognised = Video {
        folders: &folders,
        stem: &stem,
    }
    .recognise();
    match recognised {
        Recognised::Unknown { title } if title.is_empty() => Recognised::Unknown {
            title: inside.to_string_lossy().into_owned(),
        },
        other => other,
    }
}

/// A film as its folder names it.
struct FolderFilm {
    title: String,
    year: Option<u16>,
}

struct Video<'a> {
    folders: &'a [String],
    /// The file's name without its extension.
    stem: &'a str,
}

impl Video<'_> {
    fn recognise(&self) -> Recognised {
        if self.is_in_extras_folder()
            || self.is_sample()
            || pattern::SITE.is_match(self.stem)
            || pattern::BONUS_FILE.is_match(self.stem)
        {
            return Recognised::Extra;
        }
        if let Some(at) = self
            .folders
            .iter()
            .position(|f| pattern::DISC_STRUCTURE.is_match(f))
        {
            // A disc's own files: many short pieces, and nothing says which of them is the film.
            let film = self.folders[..at]
                .last()
                .map_or(String::new(), |f| read(f).title);
            return unknown(format!("{film} {}", readable(self.stem)));
        }
        if pattern::CAMERA.is_match(self.stem) {
            return unknown(readable(self.stem));
        }
        let hash = pattern::is_hash(self.stem);
        if hash || pattern::GENERIC.is_match(self.stem) {
            return match self.telling_folder() {
                Some((folder, above)) => Video {
                    folders: above,
                    stem: folder,
                }
                .recognise(),
                None if hash => unknown(self.stem.to_owned()),
                None => unknown(self.under_folder()),
            };
        }

        let folder_season = self.folder_season();
        if let Some(stem) = folder_season.and_then(|season| self.numbered_in(season)) {
            return Video {
                folders: self.folders,
                stem: &stem,
            }
            .recognise();
        }

        let own = read(self.stem);
        let whole = read(&format!("{}/{}", self.folders.join("/"), self.stem));
        if whole.is_extra() {
            // hunch also calls an original video, a special or a "final" without a number an extra, and takes "PV"
            // for a preview outside the releases that use it so.
            return match &*own.first(Property::EpisodeDetails) {
                "" | "NCOP" | "NCED" => Recognised::Extra,
                "OP" | "ED" | "PV" | "CM" | "Menu" if self.stem.starts_with('[') => {
                    Recognised::Extra
                }
                _ => unknown(readable(self.stem)),
            };
        }
        if whole.is_episode() || folder_season.is_some() {
            self.episode(&own, &whole, folder_season)
        } else {
            self.film(&own)
        }
    }

    fn is_in_extras_folder(&self) -> bool {
        self.folders.iter().enumerate().any(|(at, folder)| {
            // At the top of a library, or above seasons, "Extras" is a category or a series.
            pattern::SAMPLES_FOLDER.is_match(folder)
                || at > 0
                    && pattern::EXTRAS_FOLDER.is_match(folder)
                    && !(pattern::CATEGORY.is_match(&self.folders[at - 1])
                        && self
                            .folders
                            .get(at + 1)
                            .is_some_and(|next| read(next).season().is_some()))
        })
    }

    fn is_sample(&self) -> bool {
        let Some(rest) = pattern::SAMPLE_FILE.captures(self.stem) else {
            return false;
        };
        let titled = self
            .folders
            .last()
            .is_some_and(|folder| has_word(&read(folder).title, "sample"));
        let Some(before) = rest.name("before") else {
            return !titled;
        };
        // "Free Sample" is a title; after a release name, or in small letters behind capitals, it is a mark.
        let before = before.as_str();
        !titled
            && (pattern::RELEASE_END.is_match(before)
                || self.stem.ends_with("sample") && before.chars().any(char::is_uppercase))
    }

    /// The nearest folder that isn't just one disc of a film, with the folders above it.
    fn nearest_folder(&self) -> Option<(&str, &[String])> {
        let at = self
            .folders
            .iter()
            .rposition(|folder| !pattern::DISC_FOLDER.is_match(folder))?;
        Some((&self.folders[at], &self.folders[..at]))
    }

    /// The nearest folder, if its own name says which film or episode it holds.
    fn telling_folder(&self) -> Option<(&str, &[String])> {
        let (folder, above) = self.nearest_folder()?;
        (self.folder_film().is_some() || pattern::NUMBERED.is_match(folder))
            .then_some((folder, above))
    }

    fn folder_film(&self) -> Option<FolderFilm> {
        let (folder, _) = self.nearest_folder()?;
        let reading = read(folder);
        let sure = pattern::BRACKETED_YEAR.is_match(folder) || reading.has_release_tag();
        (sure
            && reading.is_film()
            && !reading.title.is_empty()
            && !pattern::COLLECTION.is_match(folder))
        .then(|| FolderFilm {
            year: reading.year(),
            title: reading.title,
        })
    }

    /// The file's name behind the folders that make it readable, for a file named only by a number or a word.
    fn under_folder(&self) -> String {
        let named = self
            .folders
            .iter()
            .rposition(|f| f.chars().any(char::is_alphabetic))
            .unwrap_or(0);
        let folders = self.folders[named..].join(" ");
        if pattern::NOTHING_SAID.is_match(self.stem) && !folders.is_empty() {
            readable(&folders)
        } else {
            readable(&format!("{folders} {}", self.stem))
        }
    }

    fn film(&self, own: &Reading) -> Recognised {
        let own_year = own.year();
        if self.stem.chars().all(|c| c.is_ascii_digit()) {
            return self.only_a_number();
        }
        let count = pattern::ENDS_IN_NUMBER
            .captures(&own.title)
            .filter(|_| own_year.is_none());
        if let Some(count) = &count
            && let Some(series) = self.folders.last().map(|folder| read(folder))
            && same_title(&count[1], &series.title)
            && let Ok(number) = count[2].parse()
        {
            return Recognised::Episode {
                year: series.year(),
                series: series.title,
                season: 1,
                episodes: vec![number],
                title: None,
            };
        }
        if let Some(folder) = self.folder_film() {
            let full_name = readable(self.stem);
            if own_year.is_some()
                && own_year != folder.year
                && !same_title(&full_name, &folder.title)
            {
                return film(own.title.clone(), own_year);
            }
            let bonus = [&pattern::BONUS_START, &pattern::BONUS_END]
                .iter()
                .any(|bonus| bonus.is_match(&own.title) && !bonus.is_match(&folder.title));
            if bonus && own_year.is_none() {
                return Recognised::Extra;
            }
            let cryptic = !own.title.contains(char::is_whitespace);
            // "The Quiet Harbour - An Interview" lies beside the film.
            let subtitled = own.title.contains(" - ") && !folder.title.contains(" - ");
            return if cryptic
                || own_year.is_some()
                || own.has_release_tag()
                || is_related(&own.title, &folder.title) && !subtitled
            {
                film(folder.title, folder.year)
            } else {
                unknown(own.title.clone())
            };
        }
        // `2000 Miles`: hunch takes the number for the year, but nobody puts a bare year first.
        if pattern::STARTS_WITH_YEAR
            .captures(self.stem)
            .is_some_and(|found| found[1].parse() == Ok(own_year.unwrap_or_default()))
        {
            return film(readable(self.stem), None);
        }
        if own.title.is_empty() {
            // The whole name is a year, or nothing hunch takes for a title.
            return if own.has_release_tag() {
                film(readable(self.stem), None)
            } else {
                unknown(self.under_folder())
            };
        }
        if own_year.is_none() {
            if pattern::HOLDS_COUNT.is_match(&own.title) {
                return unknown(own.title.clone());
            }
            if pattern::STARTS_WITH_COUNT.is_match(self.stem) {
                return unknown(readable(self.stem));
            }
            if names_a_bonus(&own.title) {
                return Recognised::Extra;
            }
        }
        let year_folder = || {
            self.folders
                .last()
                .filter(|f| pattern::YEAR.is_match(f))?
                .parse()
                .ok()
        };
        // hunch keeps the part out of a title without a year, but a second part is another film.
        let title = match own.first(Property::Part) {
            part if part.is_empty() || has_word(&own.title, "part") => own.title.clone(),
            part => format!("{} Part {part}", own.title),
        };
        film(title, own_year.or_else(year_folder))
    }

    /// `300.mkv` is a film, `07.mkv` one of several files, and `300.mkv` in a folder with a name could be either.
    fn only_a_number(&self) -> Recognised {
        let folder = self.folders.last();
        if let Some(found) = self.folder_film() {
            return film(found.title, found.year);
        }
        let own_folder = folder.is_none_or(|f| f == self.stem || pattern::CATEGORY.is_match(f));
        if own_folder && matches!(self.stem.len(), 3 | 4) && !self.stem.starts_with('0') {
            film(self.stem.to_owned(), None)
        } else {
            unknown(self.under_folder())
        }
    }

    fn episode(&self, own: &Reading, whole: &Reading, folder_season: Option<u16>) -> Recognised {
        let numbered = pattern::NUMBERED.find(self.stem);
        let in_group = self.stem.starts_with('[');
        let plain = || unknown(readable(self.stem));

        if folder_season.is_none()
            && !in_group
            && let Some(film) = self.film_with_a_number(own)
        {
            return film;
        }
        if numbered.is_none() {
            if own.has(Property::Date) {
                let date = own.first(Property::Date);
                return unknown(format!("{} {date}", own.title));
            }
            if pattern::HALF_NUMBER.is_match(self.stem) {
                return plain();
            }
            if folder_season.is_none() && !in_group {
                // Only a number says so: believe it behind the series' own folder name, or written as "- 07".
                let of_folder = self
                    .folders
                    .last()
                    .is_some_and(|f| same_title(&read(f).title, &own.title));
                let counted = pattern::DASH_COUNT.is_match(self.stem);
                if own.season().is_some() || !(of_folder || counted) {
                    return plain();
                }
            }
        }

        let episodes: Option<Vec<u16>> = whole
            .all(Property::Episode)
            .iter()
            .map(|number| number.parse().ok())
            .collect();
        let Some(episodes) = episodes.filter(|numbers| !numbers.is_empty()) else {
            // Beside a comedian's or a series' specials, a title with a year is a film; among episodes it isn't.
            return if own.is_film()
                && own.year().is_some()
                && folder_season.is_none_or(|season| season == 0)
            {
                self.film(own)
            } else if names_a_bonus(&readable(self.stem)) {
                Recognised::Extra
            } else {
                plain()
            };
        };
        let own_season = own
            .season()
            .filter(|_| numbered.is_some() || folder_season.is_none());
        let season = own_season.or(folder_season).unwrap_or(1);

        let before = numbered.map_or("", |found| &self.stem[..found.start()]);
        let Some((series, year)) = self.series(own, whole, before, folder_season.is_some()) else {
            return unknown(self.under_folder());
        };
        let title = whole.first(Property::EpisodeTitle);
        let title = self.without_release_group(&title);
        let title = (!title.is_empty() && title != "END").then(|| title.to_owned());
        Recognised::Episode {
            series,
            year,
            season,
            episodes,
            title,
        }
    }

    /// The name of a file counted inside a season folder, such as `05 - The Storm`, with its number written in full.
    /// hunch would look for the number anywhere in the name.
    fn numbered_in(&self, season: u16) -> Option<String> {
        if pattern::NUMBERED.is_match(self.stem) || pattern::HALF_NUMBER.is_match(self.stem) {
            return None;
        }
        let found = pattern::COUNTED.captures(self.stem)?;
        let (first, rest) = (&found["first"], &found["rest"]);
        if let Some(last) = found.name("last").map(|last| last.as_str()) {
            return (first.len() == last.len())
                .then(|| format!("S{season}E{first}-E{last} {rest}"));
        }
        // 205 in the second season is its fifth episode; 101 in the first may be the hundred and first.
        let within = first
            .strip_prefix(&season.to_string())
            .filter(|within| within.len() == 2 && season > 1);
        match within {
            Some(within) => Some(format!("S{season}E{within} {rest}")),
            None if first.len() < 4 => Some(format!("S{season}E{first} {rest}")),
            None => None,
        }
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
            None => read(before).is_episode(),
        };
        of_film.then(|| film(readable(before), Some(year)))
    }

    /// The season the folders give, the nearest first: `Series S01-S03/Season 2` is season 2.
    fn folder_season(&self) -> Option<u16> {
        self.folders
            .iter()
            .rev()
            .find_map(|folder| read(&format!("{folder}/05")).season())
    }

    /// The series' name and year. Season folders lie in the series' own folder, whose name all its episodes share.
    fn series(
        &self,
        own: &Reading,
        whole: &Reading,
        before: &str,
        seasons: bool,
    ) -> Option<(String, Option<u16>)> {
        let folders = self.folders.join("/");
        if seasons {
            let reading = read(&format!("{folders}/05"));
            if !reading.title.is_empty() && !pattern::CATEGORY.is_match(&reading.title) {
                let title = reading.title_with_country(&folders);
                let title = pattern::COMPLETE_SERIES.replace(&title, "").into_owned();
                return Some((title, reading.year()));
            }
        }
        let named = !own.title.is_empty() || !before.is_empty();
        if !named
            && !seasons
            && self
                .folders
                .last()
                .is_none_or(|f| pattern::CATEGORY.is_match(f))
        {
            return None;
        }
        // A year behind the number is the episode's, not the series'.
        let year = whole.year().filter(|year| {
            let year = year.to_string();
            folders.contains(&year) || before.contains(&year) || before.is_empty()
        });
        let title = whole.title_with_country(before);
        if !title.is_empty() {
            return Some((title, year));
        }
        // The series is named by a year alone, which hunch took for its year.
        let title = readable(before);
        (!title.is_empty()).then_some((title, None))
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

/// Whether a title ends like `The Quiet Harbour Trailer`. Behind one word alone, as in `The Trailer`, it is a title.
fn names_a_bonus(title: &str) -> bool {
    pattern::BONUS_END
        .find(title)
        .is_some_and(|found| title[..found.start()].split_whitespace().count() > 1)
}

fn film(title: String, year: Option<u16>) -> Recognised {
    if title.is_empty() {
        unknown(title)
    } else {
        Recognised::Film { title, year }
    }
}

fn unknown(title: String) -> Recognised {
    Recognised::Unknown {
        title: title.trim().to_owned(),
    }
}
