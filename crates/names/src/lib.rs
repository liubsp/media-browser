//! Turns a video's path inside a library into the film, episode or extra it is.
//!
//! `hunch` reads the pattern of a single name (title, year, `S01E02`, release tags). This crate decides what the names
//! along a path mean together: which files are extras, when a bare number is an episode, whether the folder or the
//! file names the film, and when a guess would be worse than showing the plain name. In doubt it answers `Unknown`:
//! a film hidden as an extra is the worst result, then a sample taken for the film, then two series made one.

mod episodes;
mod extras;
mod folders;
mod name;
mod patterns;
mod variants;

use std::path::{Component, Path};

use hunch::Property;

use extras::Verdict;
use name::{Reading, is_related, is_title, read, readable};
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
    let mut folders: Vec<String> = inside
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name::tidy(&name.to_string_lossy())),
            _ => None,
        })
        .collect();
    let file = folders.pop().unwrap_or_default();
    let stem = pattern::EXTENSION.replace(&file, "");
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

struct Video<'a> {
    folders: &'a [String],
    /// The file's name without its extension.
    stem: &'a str,
}

impl Video<'_> {
    fn recognise(&self) -> Recognised {
        if let Some(at) = self
            .folders
            .iter()
            .position(|folder| pattern::DISC_STRUCTURE.is_match(folder))
        {
            // A disc's own files: many short pieces, and nothing says which of them is the film.
            let film = self.folders[..at].last().map(|folder| read(folder).title);
            return unknown(format!(
                "{} {}",
                film.unwrap_or_default(),
                readable(self.stem)
            ));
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
            let named = is_named_like(name, folder, &own);
            named.then(|| film(folder.title.clone(), folder.year.or(own.year())))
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
        if pattern::DAY.is_match(self.stem) && !pattern::NUMBERED.is_match(self.stem) {
            return unknown(self.shown());
        }
        if pattern::CAMERA.is_match(self.stem) {
            return unknown(readable(self.stem));
        }
        // `Some.Series.S01E02-GRP/grp-ser102.mkv`
        if let Some((folder, above)) = self.nearest_folder()
            && pattern::NUMBERED.is_match(folder)
            && !pattern::NUMBERED.is_match(self.stem)
            && !pattern::COUNTED.is_match(self.stem)
        {
            let folder = Video {
                folders: above,
                stem: folder,
            };
            return folder.recognise();
        }
        let hash = pattern::is_hash(self.stem);
        if !hash && let Some(episode) = self.counted(&own) {
            return episode;
        }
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
        if own.is_episode() || folder_season.is_some() {
            self.episode(&own, folder_season)
        } else {
            self.film(&own)
        }
    }

    fn film(&self, own: &Reading) -> Recognised {
        let own_year = own.year();
        if self.stem.chars().all(|c| c.is_ascii_digit()) {
            return self.only_a_number();
        }
        if own_year.is_none() {
            if self.is_numbered_like_folder() {
                return unknown(readable(self.stem));
            }
            if let Some(episode) = self.loose_count() {
                return episode;
            }
        }
        if let Some(folder) = self.folder_film() {
            if folder.sure && own_year.is_some() {
                // Its own title and year say what it is, though it may lie in another film's folder.
                let same = own_year == folder.year && self.stands_for(own, &folder);
                return if same {
                    film(folder.title, folder.year)
                } else {
                    film(self.film_title(own), own_year)
                };
            }
            if self.stands_for(own, &folder) {
                return film(folder.title, folder.year);
            }
            if folder.sure {
                return unknown(self.shown());
            }
        }
        // `2000 Miles`: hunch takes the number for the year, but nobody puts a bare year first.
        if pattern::STARTS_WITH_YEAR
            .captures(self.stem)
            .is_some_and(|found| found[1].parse() == Ok(own_year.unwrap_or_default()))
        {
            return film(readable(self.stem), None);
        }
        if own.title.is_empty() && own_year.is_none() {
            // The whole name is a year, or nothing hunch takes for a title.
            return if own.has_release_tag() {
                film(readable(self.stem), None)
            } else {
                unknown(self.shown())
            };
        }
        if own_year.is_none()
            && (pattern::HOLDS_COUNT.is_match(&own.title)
                || pattern::STARTS_WITH_COUNT.is_match(self.stem))
        {
            return unknown(self.shown());
        }
        let year_folder = || {
            self.folders
                .last()
                .filter(|folder| pattern::YEAR.is_match(folder))?
                .parse()
                .ok()
        };
        let title = self.film_title(own);
        // The year of `2012.1080p` is the title.
        let own_year = own_year.filter(|year| year.to_string() != title || !own.title.is_empty());
        film(title, own_year.or_else(year_folder))
    }

    /// Whether the file's name is a short, cut or decorated form of its folder's film. Words that the title lacks say that
    /// it is something else: "The Quiet Harbour - An Interview" lies beside the film.
    fn stands_for(&self, own: &Reading, folder: &folders::FolderFilm) -> bool {
        let name = readable(self.stem);
        let cryptic = pattern::GROUP_START.replace(&name, "");
        name::is_abbreviated(&own.title, &folder.title, folder.year)
            || name::is_abbreviated(&name, &folder.title, folder.year)
            || folder.sure
                && (is_title(&own.title, &folder.title)
                    || is_related(&own.title, &folder.title)
                        && name::holds_words(&folder.title, &own.title)
                    || !self.stem.contains(' ') && is_title(&cryptic, &folder.title)
                    || own.has_release_tag() && own.has(Property::Language)
                    || name::ends_in_title(&name, &folder.title))
    }

    /// The film's title in its own name, with the words hunch leaves out of it.
    fn film_title(&self, own: &Reading) -> String {
        let bracket = pattern::BRACKETED_YEAR
            .find_iter(self.stem)
            .last()
            .filter(|year| year.start() > 0);
        let name = match bracket {
            // No word before a bracketed year is a release tag: `The DVD Shop (2004)`.
            Some(year) => name::spaced(&self.stem[..year.start()]),
            None if own.year().is_some() => pattern::YEAR_END
                .replace(&readable(self.stem), "")
                .into_owned(),
            None => readable(self.stem),
        };
        // hunch leaves out some words that mark bonus material, though here they belong to the title.
        let marks = |text: &str| {
            text.split(|c: char| !c.is_alphanumeric())
                .filter(|word| pattern::ANY_MARK.is_match(word))
                .count()
        };
        let lacks_mark = marks(&own.title) < marks(&name);
        let title = pattern::PADDED_COUNT.replace(&own.title, "");
        let part = |name: &str| {
            let found = pattern::PART.captures(name)?;
            let number = found.get(2).or(found.get(3))?;
            Some(format!("{} {}", &found[1], number.as_str()))
        };
        // `Saga - Episode IV - A New Tide`: hunch takes only the first part.
        let subtitled = own.has(Property::AlternativeTitle)
            && name
                .strip_prefix(&*title)
                .is_some_and(|rest| rest.starts_with(" - "));
        if title.is_empty()
            || subtitled
            || lacks_mark
            || own.is_episode()
            || pattern::DANGLING_END.is_match(&title)
            || pattern::STARTS_WITH_TAG.is_match(&name)
        {
            return name;
        }
        // Without a year, hunch keeps the part out of the title; but a second part is another film.
        let behind_year = bracket.and_then(|year| part(&readable(&self.stem[year.end()..])));
        match part(&name).or(behind_year) {
            Some(part) if own.has(Property::Part) && !name::has_word(&title, "part") => {
                format!("{title} {part}")
            }
            _ => title.into_owned(),
        }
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
            || pattern::NUMBERED
                .find(self.stem)
                .is_some_and(|found| found.start() == 0);
        let work = if self.folder_season().is_some() {
            self.folder_series().map(|series| series.title)
        } else {
            self.folder_film()
                .filter(|film| film.sure)
                .map(|film| film.title)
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
fn is_named_like(name: &str, folder: &folders::FolderFilm, own: &Reading) -> bool {
    let is_its_year = |rest: &str| {
        let year = rest.trim_end_matches([')', ']']);
        // hunch finds no year in `9.11.2001.2012`, a date with the film's year behind it.
        pattern::YEAR.is_match(year)
            && folder
                .year
                .is_none_or(|known| own.year() == Some(known) || year.parse() == Ok(known))
    };
    is_title(name, &folder.title) || name::after_title(name, &folder.title).is_some_and(is_its_year)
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
