//! How well an entry fits what is known about a file, and why.
//!
//! The points are set so that a title that fits word for word is just enough by itself. A title that fits less needs
//! the year, the running time or the episodes to speak for the entry, and what speaks against it can outweigh a title.
//! Nothing makes up for words that only one of the two titles has and that nothing explains.
//!
//! Many entries share a title. So a length that doesn't fit closely isn't enough, whatever the points, unless something
//! else tells them apart: the exact year, the country, a second name, a long title or the number of a sequel.

use std::fmt;
use std::ops::Range;
use std::time::Duration;

use crate::clean::{Length, Name, Reading};
use crate::fit::{Fit, Title, Titles, compare};
use crate::searches::views;
use crate::text::{Word, words};
use crate::{Candidate, Clues, EntryKind, Kind};

/// An entry with fewer points is never taken.
pub(crate) const ENOUGH: i32 = 55;

/// How much the episodes of a series may differ from the length told for them, and still have it.
const SAME_LENGTH: Range<f64> = 0.89..1.12;

/// Why an entry fits the clues, or doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Score {
    pub evidence: Vec<Evidence>,
    /// Whether it is the clues' [`OtherReading`](crate::OtherReading) that fits.
    pub is_other_reading: bool,
    /// Which of the clues' titles fits the entry best.
    pub(crate) by_title: Option<usize>,
    /// Whether anything but the title speaks for the entry.
    pub(crate) is_backed: bool,
    /// Whether the length is the entry's, as far as anybody knows it.
    pub(crate) has_length: bool,
    /// Whether the length differs and nothing else tells the entry from another of the same name.
    is_open: bool,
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

    /// Whether the entry may be taken, if no other comes close.
    pub(crate) fn is_enough(&self) -> bool {
        self.points() >= ENOUGH && !self.is_open
    }

    /// Whether a title of the entry fits.
    pub(crate) fn has_title(&self) -> bool {
        self.evidence[0].points > 0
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

/// Weighs everything the clues tell against what is known of the entry. Of two ways to read the name, the one that fits
/// better counts.
pub fn score(clues: &Clues, candidate: &Candidate) -> Score {
    score_views(&views(clues), candidate)
}

/// A way to read a name: what it tells, and the readings of the titles.
pub(crate) type View = (Clues, Vec<(usize, Name)>);

/// [`score`] with the views at hand.
pub(crate) fn score_views(views: &[View], candidate: &Candidate) -> Score {
    let scores = views.iter().enumerate().map(|(at, (clues, names))| Score {
        is_other_reading: at > 0,
        ..score_names(clues, names, candidate)
    });
    scores
        .rev()
        .max_by_key(|score| (score.is_enough(), score.points()))
        .expect("the clues themselves are the first view")
}

/// Whether no title of the entry fits, and the year, the length, the episodes or the country speak against it as well.
pub(crate) fn contradicts(clues: &Clues, names: &[(usize, Name)], candidate: &Candidate) -> bool {
    if names.is_empty() || score_names(clues, names, candidate).has_title() {
        return false;
    }
    let titled = Candidate {
        other_titles: known_titles(names),
        ..candidate.clone()
    };
    let score = score_names(clues, names, &titled);
    score.evidence[1..]
        .iter()
        .any(|evidence| evidence.points <= -20)
}

/// Every reading of the names, as an entry might be called.
fn known_titles(names: &[(usize, Name)]) -> Vec<String> {
    let readings = names.iter().flat_map(|(_, name)| &name.readings);
    readings.map(|reading| reading.text.clone()).collect()
}

/// The most points `candidate`, as a search showed it, may have once its page is known: with the best title, length,
/// episodes and countries the page could tell.
pub(crate) fn best_case(clues: &Clues, names: &[(usize, Name)], candidate: &Candidate) -> Score {
    let readings = names.iter().flat_map(|(_, name)| &name.readings);
    let country = readings
        .clone()
        .find_map(|reading| reading.country.as_ref());
    let country = clues.country.as_ref().or(country);
    let years = readings.clone().filter_map(|reading| reading.year);
    let last_year = clues.year.into_iter().chain(years).max();
    let seasons = clues.episodes.iter().map(|(season, _)| *season);
    let page = Candidate {
        other_titles: known_titles(names),
        last_year: last_year.max(candidate.year),
        running_time: clues.running_time,
        seasons: (candidate.id.kind() == EntryKind::Series).then(|| {
            seasons
                .chain([1])
                .map(|season| (season, u16::MAX))
                .collect()
        }),
        countries: if candidate.countries.is_empty() {
            country.cloned().into_iter().collect()
        } else {
            candidate.countries.clone()
        },
        ..candidate.clone()
    };
    score_names(clues, names, &page)
}

/// [`score`] for one way to read the name.
fn score_names(clues: &Clues, names: &[(usize, Name)], candidate: &Candidate) -> Score {
    let mut score = Score {
        evidence: Vec::new(),
        is_other_reading: false,
        by_title: None,
        is_backed: false,
        has_length: true,
        is_open: false,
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
    let has_year = year(&mut score, best.year, candidate);
    let points = score.points();
    score.has_length = running_time(&mut score, clues, best.length, candidate);
    let is_sequel_at_another_speed = best.fit.is_numbered && score.points() > points;
    if candidate.id.kind() == EntryKind::Series {
        episodes(&mut score, clues, best.episode, candidate);
    }
    let has_country = country(
        &mut score,
        clues.country.as_ref().or(best.country.as_ref()),
        candidate,
    );
    let may_be_finale = has_finale(candidate) && !clues.may_be_films;
    score.is_open = !score.has_length
        && !(may_be_finale
            || has_year
            || has_country
            || best.is_unmistakable
            || is_sequel_at_another_speed
            || best.agree);
    if !score.is_backed && best.is_single_word {
        score.add(-8, "a single word and nothing else to go by");
    }
    score
}

/// Tells whether the year is exactly the entry's.
fn year(score: &mut Score, year: Option<u16>, candidate: &Candidate) -> bool {
    let (Some(year), Some(of)) = (year, candidate.year) else {
        return false;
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
    year == of
}

/// Whether the latest episode alone tells the length.
fn has_finale(candidate: &Candidate) -> bool {
    known(candidate.running_time).is_none() && known(candidate.last_episode_time).is_some()
}

/// A length that can be one.
fn known(time: Option<Duration>) -> Option<Duration> {
    time.filter(|time| time.as_secs() >= 60)
}

/// Films run 4 % faster on European television and discs, lose their credits or gain scenes; a shorter file may be one
/// part of a film.
///
/// Tells whether the length is the entry's, as far as anybody knows it.
fn running_time(score: &mut Score, clues: &Clues, named: Length, candidate: &Candidate) -> bool {
    let Some(file) = known(clues.running_time) else {
        return true;
    };
    let ratio = |entry: &Duration| file.as_secs_f64() / entry.as_secs_f64();
    // A latest episode of about that length speaks for the others, but one of another may be a finale and tells nothing.
    let last = known(candidate.last_episode_time);
    let last = last.filter(|last| SAME_LENGTH.contains(&ratio(last)));
    let Some(entry) = known(candidate.running_time).or(last) else {
        // Only films hardly anybody knows have none, but many a series.
        let is_series = candidate.id.kind() == EntryKind::Series;
        if is_series && clues.may_be_films {
            score.add(-40, "its length isn't known, and these may be films");
        }
        // Next to such a finale, a namesake of the right length may turn up.
        return is_series && !clues.may_be_films && !has_finale(candidate);
    };
    let ratio = ratio(&entry);
    let lengths = format!(
        "{} min against {} min",
        file.as_secs() / 60,
        entry.as_secs() / 60
    );
    if candidate.id.kind() == EntryKind::Series {
        match ratio {
            _ if SAME_LENGTH.contains(&ratio) => score.add(10, format!("length {lengths}")),
            0.75..1.25 => {}
            // Two episodes in one file, or a length told with the advertisements.
            0.4..2.6 => score.add(-6, format!("length {lengths}")),
            _ => score.add(-20, format!("length {lengths}")),
        }
        return SAME_LENGTH.contains(&ratio);
    }
    // Nothing tells which of the two speeds the file runs at.
    let is_either_speed = clues
        .frame_rate
        .is_some_and(|rate| (24.9..25.1).contains(&rate));
    let is_close =
        (0.97..1.035).contains(&ratio) || is_either_speed && (0.945..0.97).contains(&ratio);
    let (points, what) = match ratio {
        _ if is_close => (20, "length"),
        0.945..0.97 => (14, "length at another speed"),
        0.86..0.945 => (0, "somewhat shorter"),
        1.035..1.45 => (-6, "longer"),
        0.75..0.86 => (-12, "shorter"),
        // As much against the entry as another year.
        _ => (-40, "length far off"),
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
    is_explained || is_close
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
            // Of two ways to read the name, the episodes tell which is wrong.
            if clues.other.is_some() { -60 } else { -25 },
            format!("only {known} of {} episodes exist", asked.len()),
        );
    }
}

/// Tells whether the country is the entry's.
fn country(score: &mut Score, wanted: Option<&String>, candidate: &Candidate) -> bool {
    let Some(wanted) = wanted.filter(|_| !candidate.countries.is_empty()) else {
        return false;
    };
    let code = match wanted.to_uppercase().as_str() {
        "UK" => "GB".to_owned(),
        "USA" => "US".to_owned(),
        code => code.to_owned(),
    };
    let is_there = candidate.countries.contains(&code);
    if is_there {
        score.add(15, format!("country {code}"));
    } else {
        score.add(
            -25,
            format!("country {code}, not {}", candidate.countries.join(", ")),
        );
    }
    is_there
}

struct BestTitle {
    fit: Fit,
    /// The name as it was read.
    text: String,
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
    let mut fitting: Vec<Vec<Word>> = Vec::new();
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
                    text: reading.text.clone(),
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
        // The same words once more tell nothing new.
        let own = words(&of_name.text);
        if of_name.fit.points >= ENOUGH - 10 && !fitting.iter().any(|other| is_within(&own, other))
        {
            fitting.push(own);
        }
        if best
            .as_ref()
            .is_none_or(|best| of_name.fit.points > best.fit.points)
        {
            best = Some(of_name);
        }
    }
    let mut best = best?;
    best.agree = fitting.len() > 1 || holds_two_names(&names[0].1, titles);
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
    // Of all readings, as `Blade Runner 2049` may be read as `Blade Runner` of the year 2049.
    let words_of = |name: &Name| -> Vec<Word> {
        let readings = name.readings.iter();
        readings.flat_map(|reading| words(&reading.text)).collect()
    };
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

/// Whether the name holds two of the entry's titles, neither of them a part of the other.
fn holds_two_names(name: &Name, titles: &Titles) -> bool {
    let texts = name.parts.iter().chain([&name.readings[0].text]);
    let own: Vec<Word> = texts.flat_map(|text| words(text)).collect();
    let held: Vec<&Title> = titles
        .0
        .iter()
        .filter(|title| {
            title.words.iter().any(Word::is_telling)
                && [Some(&title.words), title.latin.as_ref()]
                    .into_iter()
                    .flatten()
                    .any(|words| is_within(words, &own))
        })
        .collect();
    held.iter().any(|one| {
        let is_other = |other: &&Title| {
            !is_within(&one.words, &other.words) && !is_within(&other.words, &one.words)
        };
        held.iter().any(is_other)
    })
}

/// Whether `other` has all the telling words of `some`.
fn is_within(some: &[Word], other: &[Word]) -> bool {
    some.iter()
        .all(|word| !word.is_telling() || other.iter().any(|other| other.same(word)))
}
