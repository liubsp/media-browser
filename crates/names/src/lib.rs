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

pub use variants::title_variants;

use std::path::{Component, Path};

use hunch::Property;

use extras::Verdict;
use name::{Reading, is_related, read, readable, same_title};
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
    let stem = pattern::EXTENSION.replace(&file, "");
    let video = Video {
        folders: &folders,
        stem: &stem,
    };
    match video.recognise() {
        Recognised::Unknown { title } if title.is_empty() => Recognised::Unknown {
            title: inside.to_string_lossy().into_owned(),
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
        if let Some(episode) = folder_season.and_then(|season| self.counted_in(season)) {
            episode
        } else if own.is_episode() || folder_season.is_some() {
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
        if own_year.is_none() && self.is_numbered_like_folder() {
            return unknown(readable(self.stem));
        }
        if let Some(folder) = self.folder_film() {
            if own_year.is_some() && own_year != folder.year && folder.sure {
                return film(self.film_title(own), own_year);
            }
            // "The Quiet Harbour - An Interview" lies beside the film.
            let subtitled = own.title.contains(" - ") && !folder.title.contains(" - ");
            let longer =
                name::after_title(&own.title, &folder.title).is_some_and(|rest| !rest.is_empty());
            let tells_nothing_else = own_year.is_some()
                || own.has_release_tag()
                || is_related(&own.title, &folder.title) && !subtitled && !longer;
            if name::is_abbreviated(&own.title, &folder.title) || folder.sure && tells_nothing_else
            {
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
        match pattern::PART.find(&name) {
            Some(part) if own.has(Property::Part) && !name::has_word(&title, "part") => {
                format!("{title} {}", part.as_str())
            }
            _ => title.into_owned(),
        }
    }

    /// `300.mkv` is a film, `07.mkv` one of several files, and `300.mkv` in a folder with a name could be either.
    fn only_a_number(&self) -> Recognised {
        let on_a_shelf = self.folders.last().is_none_or(|f| pattern::is_shelf(f));
        if on_a_shelf && matches!(self.stem.len(), 3 | 4) && !self.stem.starts_with('0') {
            film(self.stem.to_owned(), None)
        } else {
            unknown(self.under_folder())
        }
    }

    /// The name to show for a file that isn't known: behind its folders where it starts with nothing but a number.
    fn shown(&self) -> String {
        if self.stem.starts_with(|c: char| c.is_ascii_digit())
            || pattern::NUMBERED
                .find(self.stem)
                .is_some_and(|found| found.start() == 0)
        {
            self.under_folder()
        } else {
            readable(self.stem)
        }
    }
}

/// Whether a name is just the title of its folder's film, perhaps with the year.
fn is_named_like(name: &str, folder: &folders::FolderFilm, own: &Reading) -> bool {
    let years_agree = folder.year.is_none_or(|year| own.year() == Some(year));
    same_title(name, &folder.title)
        || years_agree
            && name::after_title(name, &folder.title)
                .is_some_and(|rest| pattern::YEAR.is_match(rest.trim_end_matches([')', ']'])))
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
