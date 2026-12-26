//! Turns a video's path inside a library into the film, episode or extra it is.
//!
//! `hunch` reads the pattern of a single name (title, year, `S01E02`, release tags). This crate decides what the names
//! along a path mean together: which files are extras, when a bare number is an episode, whether the folder or the
//! file names the film, and when a guess would be worse than showing the plain name. In doubt it answers `Unknown`:
//! a film hidden as an extra is the worst result, then a sample taken for the film, then two series made one.

mod episodes;
mod extras;
mod folders;
mod marks;
mod name;
mod other;
mod patterns;
mod variants;

use std::path::{Component, Path};

use hunch::Property;

use extras::Verdict;
pub use folders::{is_bonus_folder, is_piece_folder, is_release_of, is_series_folder, is_shelf};
use marks::{is_numbered, marks, numbered};
use name::{Reading, film_name, is_related, is_title, read, readable};
pub use other::other_reading;
use patterns as pattern;
pub use variants::title_variants;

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
    let (folders, stem) = parts(inside);
    let video = Video {
        folders: &folders,
        stem: &stem,
    };
    match video.recognise() {
        Recognised::Unknown { title } if title.is_empty() => Recognised::Unknown {
            title: name::composed(&inside.to_string_lossy()),
        },
        recognised => recognised,
    }
}

/// The names of the folders, and the file's without its extension.
fn parts(inside: &Path) -> (Vec<String>, String) {
    let mut folders: Vec<String> = inside
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name::tidy(&name.to_string_lossy())),
            _ => None,
        })
        .collect();
    let file = folders.pop().unwrap_or_default();
    let stem = pattern::EXTENSION.replace(&file, "").into_owned();
    (folders, stem)
}

struct Video<'a> {
    folders: &'a [String],
    /// The file's name without its extension.
    stem: &'a str,
}

impl Video<'_> {
    fn recognise(&self) -> Recognised {
        if let Some(at) = self.folders.iter().position(|folder| folder == "BDMV") {
            // A disc's own files: many short pieces, and nothing says which of them is the film.
            let folder = self.folders[..at].last();
            let film = folder.map_or(String::new(), |folder| read(folder).title);
            return unknown(format!("{film} {}", readable(self.stem)));
        }

        let own = read(self.stem);
        match self.by_folder(&own) {
            Verdict::Bonus => return Recognised::Extra,
            Verdict::Doubt => return unknown(self.shown()),
            Verdict::No => {}
        }
        // A name that is just its folder's title is that film, whatever words it holds; one with more behind the title
        // or the release tags may still be its sample.
        let folder = self.folder_film();
        let of_folder = |name: &str| {
            let folder = folder.as_ref()?;
            is_named_like(name, folder)
                .then(|| film(folder.title.clone(), folder.year.or(own.year)))
        };
        if let Some(film) = of_folder(self.stem) {
            return film;
        }
        let verdict = self.by_name(&own);
        if verdict == Verdict::Bonus {
            return Recognised::Extra;
        }
        if let Some(film) = of_folder(&readable(self.stem)) {
            return film;
        }
        if verdict == Verdict::Doubt {
            return unknown(self.shown());
        }
        if pattern::DAY.is_match(self.stem) && !is_numbered(self.stem) {
            return unknown(self.shown());
        }
        if pattern::CAMERA.is_match(self.stem) {
            return unknown(readable(self.stem));
        }
        // `Some.Series.S01E02-GRP/grp-ser102.mkv`
        if let Some(folder) = self.nearest_folder()
            && is_numbered(folder.stem)
            && !is_numbered(self.stem)
            && !pattern::COUNTED.is_match(self.stem)
        {
            return folder.recognise();
        }
        let hash = pattern::is_hash(self.stem);
        if !hash && let Some(episode) = self.counted(&own) {
            return episode;
        }
        if hash || pattern::GENERIC.is_match(self.stem) {
            return match self.telling_folder() {
                Some(folder) => folder.recognise(),
                None if hash => unknown(self.stem.to_owned()),
                None => unknown(self.under_folder()),
            };
        }

        let folder_season = self.folder_season();
        if own.found.is_episode() || folder_season.is_some() {
            self.episode(&own, folder_season)
        } else {
            self.film(&own)
        }
    }

    fn film(&self, own: &Reading) -> Recognised {
        let own_year = own.year;
        if self.stem.chars().all(|c| c.is_ascii_digit()) {
            return self.only_a_number();
        }
        if own_year.is_none()
            && let Some(episode) = self.loose_count()
        {
            return episode;
        }
        if let Some(folder) = self.folder_film() {
            // Its own title and year say what it is, though it may lie in another film's folder.
            let other = folder.sure && own_year.is_some() && own_year != folder.year;
            if !other && self.stands_for(own, &folder) {
                return film(folder.title, folder.year);
            }
            if folder.sure && own_year.is_none() {
                return unknown(self.shown());
            }
        }
        let (title, year) = film_name(self.stem, own.year);
        // `Xyz 3.mkv` in "Coral" may be an episode in a language we don't know.
        let word_and_number = pattern::WORD_AND_NUMBER.is_match(self.stem);
        if year.is_none() && word_and_number && self.may_hold_a_series() {
            return unknown(self.shown());
        }
        let folder = self.folders.last().filter(|f| pattern::YEAR.is_match(f));
        let year_folder = folder.and_then(|year| year.parse().ok());
        film(title, year.or(year_folder))
    }

    /// Whether the file's name is a short, cut or decorated form of its folder's film. Words that the title lacks say
    /// that it is something else: "The Quiet Harbour - An Interview" lies beside the film.
    fn stands_for(&self, own: &Reading, folder: &folders::FolderFilm) -> bool {
        let name = readable(self.stem);
        let cryptic = pattern::GROUP_START.replace(&name, "");
        name::is_abbreviated(&name, &folder.title, folder.year)
            || folder.sure
                && (name::holds_words(&folder.title, &own.title)
                    || !self.stem.contains(' ') && is_title(&cryptic, &folder.title)
                    || pattern::TAG.is_match(self.stem) && own.has(Property::Language)
                    || name::ends_in_title(&name, &folder.title)
                    || name::after_title(&own.title, &folder.title).is_some_and(is_part))
    }

    /// `300.mkv` is a film, `07.mkv` one of several files, and `1917.mkv` in a folder with a name could be either.
    fn only_a_number(&self) -> Recognised {
        let on_a_shelf = self.folders.last().is_none_or(|f| pattern::is_shelf(f));
        if on_a_shelf && self.stem.len() < 5 && !self.stem.starts_with('0') {
            film(self.stem.to_owned(), None)
        } else {
            unknown(self.under_folder())
        }
    }

    /// The name to show for a file that isn't known: behind its folders where it starts with nothing but a number, or
    /// doesn't name the film or series it lies with.
    fn shown(&self) -> String {
        let name = readable(self.stem);
        let number_first = self.stem.starts_with(|c: char| c.is_ascii_digit())
            || numbered(self.stem).is_some_and(|(at, _)| at.start == 0);
        let work = if self.folder_season().is_some() {
            self.folder_series().map(|series| series.title)
        } else {
            let film = self.folder_film().filter(|film| film.sure);
            film.map(|film| film.title)
        };
        let unnamed = work.is_some_and(|title| !is_related(&name, &title));
        if number_first || unnamed && !pattern::YEAR_END.is_match(&name) {
            self.under_folder()
        } else {
            readable(self.stem)
        }
    }
}

/// Whether a name is just the title of its folder's film, perhaps with the year.
fn is_named_like(name: &str, folder: &folders::FolderFilm) -> bool {
    let is_its_year = |rest: &str| {
        let year = rest.trim_end_matches([')', ']']);
        // hunch finds no year in `9.11.2001.2012`, a date with the film's year behind it.
        pattern::YEAR.is_match(year) && folder.year.is_none_or(|known| year.parse() == Ok(known))
    };
    is_title(name, &folder.title) || name::after_title(name, &folder.title).is_some_and(is_its_year)
}

/// Whether a text is nothing but `Part 2`. "Part Two" and "Chapter 2" are films of their own.
fn is_part(text: &str) -> bool {
    text.ends_with(|c: char| c.is_ascii_digit())
        && matches!(&marks(text)[..], [mark] if mark.is_piece() && mark.at == (0..text.len()))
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
