//! What the library tells the lookup about its films and series.

use std::sync::Arc;
use std::time::Duration;

use media_browser_metadata::{Clues, ExternalId, Kind, OtherReading};
use media_browser_names::{Recognised, title_variants};

use crate::library::Item;

/// No episode that is only counted is taken for a film below this length.
const SHORTEST_FILM: Duration = Duration::from_secs(40 * 60);

/// A film, or a video that may be anything. `is_alone` says that no other lies in its folder, whose name then counts
/// as well if it is one of a film and not of a shelf, such as `New`.
pub fn of_video(item: &Item, is_alone: bool) -> Clues {
    let folder = item.inside.parent().and_then(|folder| folder.file_name());
    let folder = folder.filter(|_| is_alone);
    let folder = folder.map(|name| name.to_string_lossy().into_owned());
    let mut titles = title_variants(item.title());
    titles.extend(item.technical.as_ref().and_then(|t| t.title.clone()));
    titles.extend(folder.clone().filter(|name| tells_a_year(name)));
    let names = [Some(item.file_name.clone()), folder];
    let kind = match item.recognised {
        Recognised::Film { .. } => Kind::Film,
        _ => Kind::Unsure,
    };
    let other = match &item.other {
        Some(Recognised::Film { title, year }) => Some(OtherReading {
            titles: title_variants(title),
            year: *year,
            episodes: Vec::new(),
        }),
        _ => None,
    };
    Clues {
        titles: distinct(titles),
        year: item.year(),
        kind,
        running_time: length(item),
        frame_rate: frame_rate(item),
        episodes: Vec::new(),
        may_be_films: false,
        country: None,
        ids: ids(names.into_iter().flatten()),
        other,
    }
}

/// A file that is only counted, such as `Rocky/Rocky 2.mkv`, as the film it may be.
pub fn of_counted_film(item: &Item, title: &str) -> Clues {
    Clues {
        titles: title_variants(title),
        year: None,
        kind: Kind::Unsure,
        running_time: length(item),
        frame_rate: frame_rate(item),
        episodes: Vec::new(),
        may_be_films: false,
        country: None,
        ids: ids([item.file_name.clone()]),
        other: None,
    }
}

/// A series, by all its episodes.
pub fn of_series(episodes: &[Arc<Item>]) -> Option<Clues> {
    let mut episodes: Vec<&Item> = episodes.iter().map(|item| &**item).collect();
    episodes.sort_by_key(|item| (&item.inside, item.id));
    let first = *episodes.first()?;
    let reading = read(&episodes, |item| Some(&item.recognised))?;
    // What tells only some of the episodes is no second reading of the whole.
    let other = read(&episodes, |item| item.other.as_ref());

    let folders = episodes.iter().flat_map(|item| {
        let folders = item.inside.parent().into_iter().flatten();
        folders.map(|name| name.to_string_lossy().into_owned())
    });
    let names = folders.chain([first.file_name.clone()]);
    let mut lengths: Vec<Duration> = episodes.iter().filter_map(|item| length(item)).collect();
    lengths.sort_unstable();
    Some(Clues {
        titles: reading.titles,
        year: reading.year,
        kind: Kind::Series,
        running_time: lengths.get(lengths.len() / 2).copied(),
        frame_rate: frame_rate(first),
        episodes: reading.episodes,
        may_be_films: episodes.iter().all(|item| counted_film(item).is_some()),
        country: None,
        ids: ids(names),
        other,
    })
}

/// The film that a file may be which is only counted: no episode is as long as that and has so little to tell it.
pub fn counted_film(item: &Item) -> Option<&str> {
    match &item.other {
        Some(Recognised::Film { title, .. }) if length(item)? >= SHORTEST_FILM => Some(title),
        _ => None,
    }
}

/// The series, its year and all the numbers of its episodes, if every file names the same one.
fn read<'a>(
    episodes: &[&'a Item],
    reading: impl Fn(&'a Item) -> Option<&'a Recognised>,
) -> Option<OtherReading> {
    // Spellings differ within one series, as `Dark-Tide` and `Dark Tide`; numbers in the name don't.
    let digits = |name: &str| -> String { name.chars().filter(char::is_ascii_digit).collect() };
    let mut found: Option<(&str, Option<u16>)> = None;
    let mut numbers = Vec::new();
    for item in episodes {
        let Some(Recognised::Episode {
            series,
            year,
            season,
            episodes,
            ..
        }) = reading(item)
        else {
            return None;
        };
        let (name, _) = found.get_or_insert((series, *year));
        if digits(name) != digits(series) {
            return None;
        }
        numbers.extend(episodes.iter().map(|episode| (*season, *episode)));
    }
    numbers.sort_unstable();
    numbers.dedup();
    let (name, year) = found?;
    Some(OtherReading {
        titles: title_variants(name),
        year,
        episodes: numbers,
    })
}

/// Whether both come from the same names, so that what was found for one holds for the other.
pub fn have_same_names(a: &Clues, b: &Clues) -> bool {
    let names = |clues: &Clues| {
        let other = clues.other.clone();
        Clues {
            running_time: None,
            frame_rate: None,
            episodes: Vec::new(),
            may_be_films: false,
            other: other.map(|other| OtherReading {
                episodes: Vec::new(),
                ..other
            }),
            ..clues.clone()
        }
    };
    names(a) == names(b)
}

/// Whether there is a title with a year, as in `Heat (1995)`.
fn tells_a_year(name: &str) -> bool {
    let mut numbers = name.split(|c: char| !c.is_ascii_digit());
    let is_year = |number: &str| number.len() == 4 && matches!(&number[..2], "19" | "20");
    numbers.any(is_year) && name.contains(char::is_alphabetic)
}

/// Of the film, or of one episode.
pub fn length(item: &Item) -> Option<Duration> {
    let duration = item.technical.as_ref()?.duration?;
    Some(match &item.recognised {
        Recognised::Episode { episodes, .. } => duration / episodes.len().max(1) as u32,
        _ => duration,
    })
}

fn frame_rate(item: &Item) -> Option<f32> {
    let rate = item.technical.as_ref()?.frame_rate?;
    Some(rate as f32)
}

fn ids(names: impl IntoIterator<Item = String>) -> Vec<ExternalId> {
    distinct(
        names
            .into_iter()
            .flat_map(|name| ExternalId::in_name(&name)),
    )
}

fn distinct<T: PartialEq>(all: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut distinct = Vec::new();
    for one in all {
        if !distinct.contains(&one) {
            distinct.push(one);
        }
    }
    distinct
}
