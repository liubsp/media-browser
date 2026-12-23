//! What the folders above a video say about it.

use crate::name::{after_title, read, readable, season_folder};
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

impl Video<'_> {
    /// The nearest folder that isn't just one disc of a film, with the folders above it.
    pub fn nearest_folder(&self) -> Option<(&str, &[String])> {
        let at = self
            .folders
            .iter()
            .rposition(|folder| !pattern::DISC_FOLDER.is_match(folder))?;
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
        self.season_folder().map(|(_, season)| season)
    }

    /// Where the season's folder is, and its season.
    pub fn season_folder(&self) -> Option<(usize, u16)> {
        let counted = pattern::NUMBERED.is_match(self.stem) || pattern::COUNTED.is_match(self.stem);
        self.folders
            .iter()
            .enumerate()
            .rev()
            .find_map(|(at, folder)| {
                let (season, title) = season_folder(folder)?;
                // `Herring Season 2 (2008)` is a film, unless its files are counted.
                let dated = !title.is_empty() && pattern::BRACKETED_YEAR.is_match(folder);
                let film = dated
                    && (!counted
                        || film_in(folder).is_some_and(|film| {
                            !pattern::NUMBERED.is_match(self.stem)
                                && after_title(self.stem, &film.title).is_some()
                        }));
                (!film).then_some((at, season))
            })
    }

    /// The folder that bears the series' name.
    pub fn series_folder(&self) -> Option<&str> {
        let above = match self.season_folder() {
            Some((at, _)) => {
                let folder = &self.folders[at];
                if season_folder(folder).is_some_and(|(_, title)| !title.is_empty()) {
                    return Some(folder);
                }
                &self.folders[..at]
            }
            None => self.folders,
        };
        above
            .iter()
            .rev()
            .find(|folder| {
                !pattern::DISC_FOLDER.is_match(folder) && !pattern::YEAR_FOLDER.is_match(folder)
            })
            .filter(|folder| !pattern::is_shelf(folder))
            .map(String::as_str)
    }

    /// Whether the file is named by its folder's title and a count, like `Amber/Amber 02`: a film or an episode.
    pub fn is_numbered_like_folder(&self) -> bool {
        let Some(title) = self.folder_title() else {
            return false;
        };
        let name = readable(self.stem);
        let sure = self.folder_film().is_some_and(|film| film.sure);
        after_title(&name, &title).is_some_and(|rest| {
            let digits = rest.chars().all(|c| c.is_ascii_digit());
            digits && (matches!(rest.len(), 2 | 3) || sure && rest.len() == 1)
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

/// The title a folder bears, unless it is only a shelf.
pub fn title_of(folder: &str) -> Option<String> {
    if pattern::is_shelf(folder) || pattern::YEAR_FOLDER.is_match(folder) {
        return None;
    }
    let title = match (season_folder(folder), film_in(folder)) {
        (Some((_, title)), _) => title,
        (None, Some(film)) => film.title,
        (None, None) => Some(read(folder).title)
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| readable(folder)),
    };
    Some(pattern::COMPLETE_SERIES.replace(&title, "").into_owned())
        .filter(|title| !title.is_empty())
}
