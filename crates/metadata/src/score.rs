//! How well an entry fits what is known about a file, and why.
//!
//! The points are set so that a title that fits word for word is just enough by itself. A title that fits less needs
//! the year, the running time or the episodes to speak for the entry, and what speaks against it can outweigh a title.

use std::fmt;
use std::time::Duration;

use crate::clean::{Length, Name, Reading};
use crate::fit::{Fit, Title, Titles, compare};
use crate::searches::names;
use crate::text::{Word, words};
use crate::{Candidate, Clues, EntryKind, Kind};

/// An entry with fewer points is never taken.
pub(crate) const ENOUGH: i32 = 55;

/// Why an entry fits the clues, or doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Score {
    pub evidence: Vec<Evidence>,
    /// Which of the clues' titles fits the entry best.
    pub(crate) by_title: Option<usize>,
    /// Whether anything but the title speaks for the entry.
    pub(crate) is_backed: bool,
}

/// One observation and what it adds or takes away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub points: i32,
    pub reason: String,
}

impl Score {
    pub fn points(&self) -> i32 {
        self.evidence.iter().map(|evidence| evidence.points).sum()
    }

    fn add(&mut self, points: i32, reason: impl Into<String>) {
        self.is_backed |= points > 0 && self.by_title.is_some();
        self.evidence.push(Evidence {
            points,
            reason: reason.into(),
        });
    }
}

/// `85 points: title "Heat" fits "Heat" +60; year 1995 +25`
impl fmt::Display for Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} points: ", self.points())?;
        for (at, evidence) in self.evidence.iter().enumerate() {
            let separator = if at == 0 { "" } else { "; " };
            write!(f, "{separator}{} {:+}", evidence.reason, evidence.points)?;
        }
        Ok(())
    }
}

/// Weighs everything the clues tell against what is known of the entry.
pub fn score(clues: &Clues, candidate: &Candidate) -> Score {
    score_names(clues, &names(clues), candidate)
}

/// [`score`] with the readings of the clues' titles at hand.
pub(crate) fn score_names(clues: &Clues, names: &[(usize, Name)], candidate: &Candidate) -> Score {
    let mut score = Score {
        evidence: Vec::new(),
        by_title: None,
        is_backed: false,
    };
    let titles = Titles::of(candidate);
    let Some(best) = best_title(clues, names, candidate, &titles) else {
        score.add(0, format!("no title of {:?} fits", candidate.title));
        return score;
    };
    score.add(best.fit.points, best.fit.reason.clone());
    score.by_title = Some(best.place);

    if best.place != names[0].0 && best.disagrees_with_first {
        score.add(-12, "the first name says something else");
    }
    if best.is_unmistakable {
        score.add(8, "a title this long is hardly given twice");
    }
    if best.agree {
        score.add(10, "several names lead here");
    }
    year(&mut score, best.year, candidate);
    running_time(&mut score, clues, best.length, candidate);
    if candidate.id.kind() == EntryKind::Series {
        episodes(&mut score, clues, best.episode, candidate);
    }
    country(
        &mut score,
        clues.country.as_ref().or(best.country.as_ref()),
        candidate,
    );
    if !score.is_backed && best.is_single_word {
        score.add(-8, "a single word and nothing else to go by");
    }
    score
}

fn year(score: &mut Score, year: Option<u16>, candidate: &Candidate) {
    let (Some(year), Some(of)) = (year, candidate.year) else {
        return;
    };
    match year.abs_diff(of) {
        0 => score.add(25, format!("year {year}")),
        1 => score.add(20, format!("year {year}, next to {of}")),
        // The year may be that of a season. How long the series ran is known only from its own page.
        _ if candidate.id.kind() == EntryKind::Series && year > of => match candidate.last_year {
            Some(last) if year > last + 1 => {
                score.add(-40, format!("year {year}, not {of} to {last}"));
            }
            Some(last) => score.add(5, format!("year {year} within {of} to {last}")),
            None => {}
        },
        _ => score.add(-40, format!("year {year}, not {of}")),
    }
}

/// Films run 4 % faster on European television and discs, lose their credits or gain scenes; a shorter file may be one
/// part of a film.
fn running_time(score: &mut Score, clues: &Clues, named: Length, candidate: &Candidate) {
    let known = |time: Option<Duration>| time.filter(|time| time.as_secs() >= 60);
    let (Some(file), Some(entry)) = (known(clues.running_time), known(candidate.running_time))
    else {
        return;
    };
    let ratio = file.as_secs_f64() / entry.as_secs_f64();
    let lengths = format!(
        "{} min against {} min",
        file.as_secs() / 60,
        entry.as_secs() / 60
    );
    if candidate.id.kind() == EntryKind::Series {
        match ratio {
            0.8..1.25 => score.add(10, format!("length {lengths}")),
            0.4..0.7 => score.add(-6, format!("length {lengths}")),
            0.7..2.6 => {}
            _ => score.add(-20, format!("length {lengths}")),
        }
        return;
    }
    let (points, what) = match ratio {
        0.97..1.035 => (20, "length"),
        0.945..0.97 => (14, "length at another speed"),
        0.86..0.945 => (0, "somewhat shorter"),
        1.035..1.36 => (-6, "longer"),
        0.75..0.86 => (-12, "shorter"),
        _ => (-25, "length far off"),
    };
    let is_explained = match named {
        Length::Usual => false,
        Length::OtherCut => (0.75..1.6).contains(&ratio),
        Length::Piece => ratio < 1.0,
    };
    let points = match named {
        Length::OtherCut if is_explained && ratio > 1.0 => points.max(3),
        _ if is_explained => points.max(0),
        _ => points,
    };
    score.add(points, format!("{what}: {lengths}"));
}

fn episodes(score: &mut Score, clues: &Clues, number: Option<u32>, candidate: &Candidate) {
    let Some(seasons) = &candidate.seasons else {
        return;
    };
    let regular = || seasons.iter().filter(|(season, _)| *season > 0);
    let total: u32 = regular().map(|(_, count)| u32::from(*count)).sum();
    let has = |season: u16, episode: u16| {
        regular().any(|&(number, count)| number == season && episode <= count)
    };
    if let Some(number) = number {
        let in_season = u16::try_from(number)
            .is_ok_and(|number| number > 100 && has(number / 100, number % 100));
        if number > total && !in_season {
            score.add(-25, format!("no episode {number}"));
        }
        return;
    }
    // Specials are numbered differently everywhere.
    let asked: Vec<_> = clues
        .episodes
        .iter()
        .filter(|(season, _)| *season > 0)
        .collect();
    if asked.is_empty() {
        if clues.kind == Kind::Unsure {
            score.add(-10, "a series, but no sign of an episode in the name");
        }
        return;
    }
    let known = asked
        .iter()
        .filter(|(season, episode)| has(*season, *episode))
        .count();
    let last = asked.iter().max().expect("not empty");
    if known == asked.len() {
        // Nearly every series has a first few episodes.
        let points = if last.0 > 1 || last.1 > 8 { 15 } else { 3 };
        score.add(
            points,
            format!("all episodes exist, up to {}x{:02}", last.0, last.1),
        );
    } else if last.0 == 1 && u32::from(last.1) <= total {
        score.add(
            3,
            format!("episode {} exists counted through all seasons", last.1),
        );
    } else if known * 5 >= asked.len() * 4 {
        score.add(5, format!("{known} of {} episodes exist", asked.len()));
    } else {
        score.add(
            -25,
            format!("only {known} of {} episodes exist", asked.len()),
        );
    }
}

fn country(score: &mut Score, wanted: Option<&String>, candidate: &Candidate) {
    let Some(wanted) = wanted.filter(|_| !candidate.countries.is_empty()) else {
        return;
    };
    let code = match wanted.to_uppercase().as_str() {
        "UK" => "GB".to_owned(),
        "USA" => "US".to_owned(),
        code => code.to_owned(),
    };
    if candidate.countries.contains(&code) {
        score.add(15, format!("country {code}"));
    } else {
        score.add(
            -25,
            format!("country {code}, not {}", candidate.countries.join(", ")),
        );
    }
}

struct BestTitle {
    fit: Fit,
    /// Of the title in the clues.
    place: usize,
    year: Option<u16>,
    country: Option<String>,
    episode: Option<u32>,
    length: Length,
    disagrees_with_first: bool,
    /// Two independent names fit.
    agree: bool,
    is_single_word: bool,
    /// Four telling words or more fit.
    is_unmistakable: bool,
}

fn best_title(
    clues: &Clues,
    names: &[(usize, Name)],
    candidate: &Candidate,
    titles: &Titles,
) -> Option<BestTitle> {
    let independent = independent(names);
    let mut best: Option<BestTitle> = None;
    let mut fitting = 0;
    for (place, name) in &independent {
        let mut of_name: Option<BestTitle> = None;
        for (reading, year) in dated(name, clues.year, candidate) {
            if reading.episode.is_some() && candidate.id.kind() == EntryKind::Film {
                continue;
            }
            let fit = titles
                .0
                .iter()
                .filter_map(|title| compare(&reading, title, titles, candidate))
                .max_by_key(|fit| fit.points);
            let Some(fit) = fit else { continue };
            let gain = |fit: &Fit, year: Option<u16>| {
                let far = matches!((year, candidate.year), (Some(year), Some(of)) if year.abs_diff(of) > 1);
                fit.points - if far { 40 } else { 0 }
            };
            if of_name
                .as_ref()
                .is_none_or(|best| gain(&fit, year) > gain(&best.fit, best.year))
            {
                of_name = Some(BestTitle {
                    is_single_word: words(&reading.text)
                        .iter()
                        .filter(|word| word.is_telling())
                        .count()
                        < 2,
                    is_unmistakable: fit.telling >= 4,
                    fit,
                    place: *place,
                    year,
                    country: reading.country.clone(),
                    episode: reading.episode,
                    length: reading.length,
                    disagrees_with_first: false,
                    agree: false,
                });
            }
        }
        let Some(of_name) = of_name else { continue };
        fitting += usize::from(of_name.fit.points >= ENOUGH - 10);
        if best
            .as_ref()
            .is_none_or(|best| of_name.fit.points > best.fit.points)
        {
            best = Some(of_name);
        }
    }
    let mut best = best?;
    best.agree = fitting > 1 || holds_two_names(&names[0].1, titles);
    best.disagrees_with_first = names.first().is_some_and(|(place, name)| {
        *place != best.place
            && !words(&name.readings[0].text)
                .iter()
                .any(|word| word.is_telling() && titles.hold(word))
    });
    Some(best)
}

/// The names that aren't just a part of an earlier one.
fn independent(names: &[(usize, Name)]) -> Vec<&(usize, Name)> {
    let words_of = |name: &Name| words(&name.readings[0].text);
    names
        .iter()
        .enumerate()
        .filter(|(at, (_, name))| {
            let own = words_of(name);
            !names[..*at].iter().any(|(_, earlier)| {
                earlier.readings.iter().any(|reading| {
                    let earlier = words(&reading.text);
                    own.iter()
                        .all(|word| earlier.iter().any(|other| other.same(word)))
                })
            })
        })
        .map(|(_, name)| name)
        .collect()
}

/// The readings of a name, each with the year that goes with it.
fn dated(name: &Name, year: Option<u16>, candidate: &Candidate) -> Vec<(Reading, Option<u16>)> {
    let mut dated: Vec<_> = name
        .readings
        .iter()
        .map(|reading| (reading.clone(), reading.year.or(year)))
        .collect();
    // The year may have been part of the title.
    let is_in_title = |year: u16| {
        [&candidate.title, &candidate.original_title]
            .into_iter()
            .chain(&candidate.other_titles)
            .any(|title| {
                words(title)
                    .iter()
                    .any(|word| word.number == Some(u32::from(year)))
            })
    };
    if let Some(year) = year.filter(|year| is_in_title(*year)) {
        for text in [
            format!("{} {year}", name.readings[0].text),
            format!("{year} {}", name.readings[0].text),
        ] {
            let reading = Reading {
                text,
                ..name.readings[0].clone()
            };
            dated.push((reading, None));
        }
    }
    dated
}

/// Whether the name holds two of the entry's titles that share no telling word.
fn holds_two_names(name: &Name, titles: &Titles) -> bool {
    let own = words(&name.readings[0].text);
    let held: Vec<&Title> = titles
        .0
        .iter()
        .filter(|title| {
            title.words.iter().any(Word::is_telling)
                && title
                    .words
                    .iter()
                    .all(|word| own.iter().any(|other| other.same(word)))
        })
        .collect();
    held.iter().any(|one| {
        held.iter().any(|other| {
            !one.words
                .iter()
                .any(|word| word.is_telling() && other.words.iter().any(|w| w.same(word)))
        })
    })
}
