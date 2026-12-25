//! The second way to read a name whose number may count something or belong to the title.

use std::path::Path;

use crate::folders::title_of;
use crate::marks::is_numbered;
use crate::name::{after_title, film_name, read, readable, same_title, season_folder};
use crate::{Recognised, Video, parts, patterns as pattern};

/// What else `inside` may say if `recognised` is what [`recognise`](crate::recognise) reads in it, neither being
/// likelier:
///
/// - `Space 1999`: that title, not "Space" of 1999;
/// - `Babylon 5/05`: the first season of "Babylon 5", not the fifth of "Babylon";
/// - `Rocky/Rocky 2`: a film, not the second episode of "Rocky".
pub fn other_reading(inside: &Path, recognised: &Recognised) -> Option<Recognised> {
    let (folders, stem) = parts(inside);
    let video = Video {
        folders: &folders,
        stem: &stem,
    };
    match recognised {
        Recognised::Film {
            title,
            year: Some(year),
        } => Some(Recognised::Film {
            title: video.title_with_year(title, *year)?,
            year: None,
        }),
        Recognised::Episode {
            series,
            year,
            season,
            episodes,
            title,
        } => {
            let of = |series: String, season: u16| Recognised::Episode {
                series,
                year: None,
                season,
                episodes: episodes.clone(),
                title: title.clone(),
            };
            let with_year = year.and_then(|year| video.title_with_year(series, year));
            with_year
                .map(|series| of(series, *season))
                .or_else(|| Some(of(video.title_with_season(series)?, 1)))
                .or_else(|| video.counted_film(title.as_deref()))
        }
        _ => None,
    }
}

impl Video<'_> {
    /// The title with the year behind it, unless brackets or other words part the two.
    fn title_with_year(&self, title: &str, year: u16) -> Option<String> {
        let year = year.to_string();
        let names = [self.stem].into_iter();
        let mut names = names.chain(self.folders.iter().rev().map(String::as_str));
        let name = names.find(|name| name.contains(&year))?;
        let name = readable(name);
        let is_next = after_title(&name, title)?.starts_with(&year)
            && !pattern::BRACKETED_YEAR.is_match(&name);
        is_next.then(|| format!("{title} {year}"))
    }

    /// The whole name of a folder such as `Coral 2`, if nothing but its number gave the season.
    fn title_with_season(&self, series: &str) -> Option<String> {
        let place = self.season_place()?;
        let folder = &self.folders[place.at];
        let is_series = |title: &str| same_title(title, series);
        let above = self.folders[..place.at].iter();
        let is_only_a_number = season_folder(folder).is_none()
            && is_series(&place.title)
            && !above
                .filter_map(|above| title_of(above))
                .any(|title| is_series(&title));
        is_only_a_number.then(|| readable(folder))
    }

    /// The film in a file that is only counted, by the title it has for itself. Nobody writes `Rocky 02`.
    fn counted_film(&self, episode: Option<&str>) -> Option<Recognised> {
        if is_numbered(self.stem) || self.stem.starts_with('[') || self.folder_season().is_some() {
            return None;
        }
        let title = match episode {
            Some(title) => title.to_owned(),
            None => film_name(self.stem, read(self.stem).year).0,
        };
        let number = title.rsplit(|c: char| !c.is_ascii_digit()).next()?;
        let is_title = title.contains(char::is_alphabetic) && !number.starts_with('0');
        is_title.then_some(Recognised::Film { title, year: None })
    }
}
