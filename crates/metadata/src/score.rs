//! How well an entry fits what is known about a file, and why.
//!
//! The points are set so that a title that fits word for word is just enough by itself. A title that fits less needs
//! the year, the running time or the episodes to speak for the entry, and what speaks against it can outweigh a title.

use std::fmt;
use std::time::Duration;

use crate::clean::{Name, Reading};
use crate::searches::names;
use crate::text::{Word, is_all_latin, join_alike, joined, latin, words};
use crate::{Candidate, Clues, EntryKind, Kind};

/// An entry with fewer points is never taken.
pub(crate) const ENOUGH: i32 = 55;

/// A title of the entry that fits word for word.
const TITLE: i32 = 60;
/// The most that differences between two titles can cost; no evidence makes up for it but year and length together.
const DIFFERENT: i32 = 50;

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
    if best.agree {
        score.add(10, "several names lead here");
    }
    year(&mut score, best.year, candidate);
    running_time(&mut score, clues, candidate);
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
fn running_time(score: &mut Score, clues: &Clues, candidate: &Candidate) {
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
            0.4..2.6 => {}
            _ => score.add(-20, format!("length {lengths}")),
        }
        return;
    }
    let (points, what) = match ratio {
        0.97..1.031 => (20, "length"),
        0.945..0.97 | 1.031..1.046 => (14, "length at another speed"),
        0.86..0.945 => (0, "somewhat shorter"),
        1.046..1.36 => (-6, "longer"),
        0.75..0.86 => (-12, "shorter"),
        _ => (-25, "length far off"),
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

/// An entry's titles, ready to compare.
struct Titles(Vec<Title>);

struct Title {
    text: String,
    words: Vec<Word>,
    /// In Latin letters, if they aren't.
    latin: Option<Vec<Word>>,
    /// How many of the words come before a subtitle.
    main: usize,
    /// Whether it is the entry's own title, not one from another language or country.
    is_own: bool,
}

impl Titles {
    fn of(candidate: &Candidate) -> Self {
        let own = [&candidate.title, &candidate.original_title];
        let mut titles: Vec<Title> = Vec::new();
        for (is_own, text) in own
            .into_iter()
            .map(|text| (true, text))
            .chain(candidate.other_titles.iter().map(|text| (false, text)))
        {
            let words = words(text);
            if words.is_empty() || titles.iter().any(|title| title.words == words) {
                continue;
            }
            let main = text
                .find([':', '(', '–'])
                .or_else(|| text.find(" - "))
                .or_else(|| text.find(" or "))
                .map_or(0, |end| crate::text::words(&text[..end]).len());
            titles.push(Title {
                latin: (!is_all_latin(text)).then(|| latin(text)),
                text: text.clone(),
                words,
                main,
                is_own,
            });
        }
        Self(titles)
    }

    fn hold(&self, word: &Word) -> bool {
        self.0
            .iter()
            .any(|title| title.words.iter().any(|other| other.same(word)))
    }
}

/// How one reading fits one title.
#[derive(Clone)]
struct Fit {
    points: i32,
    reason: String,
}

struct BestTitle {
    fit: Fit,
    /// Of the title in the clues.
    place: usize,
    year: Option<u16>,
    country: Option<String>,
    episode: Option<u32>,
    disagrees_with_first: bool,
    /// Two independent names fit.
    agree: bool,
    is_single_word: bool,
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
                    fit,
                    place: *place,
                    year,
                    country: reading.country.clone(),
                    episode: reading.episode,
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

fn compare(
    reading: &Reading,
    title: &Title,
    titles: &Titles,
    candidate: &Candidate,
) -> Option<Fit> {
    let own = words(&reading.text);
    let direct = compare_words(&own, &title.words, title.main, titles, candidate);
    let transcribed = title
        .latin
        .as_ref()
        .filter(|_| is_all_latin(&reading.text))
        .and_then(|latin| compare_words(&own, latin, title.main, titles, candidate))
        .map(|(cost, what)| (cost + 4, what));
    let (cost, what) = [direct, transcribed]
        .into_iter()
        .flatten()
        .min_by_key(|(cost, _)| *cost)?;
    let points = if title.is_own { TITLE } else { TITLE - 2 } - reading.cost - cost;
    let mut reason = format!("title {:?} fits {:?}", reading.text, title.text);
    if !what.is_empty() {
        reason = format!("{reason} but for {}", what.join(", "));
    }
    Some(Fit { points, reason })
}

/// What the differences between a name and a title cost, and which they are. `None` if they share no telling word.
fn compare_words(
    name: &[Word],
    title: &[Word],
    main: usize,
    titles: &Titles,
    candidate: &Candidate,
) -> Option<(i32, Vec<String>)> {
    let name = join_alike(name, title);
    let joined_title = join_alike(title, &name);
    // A joined word would shift where the subtitle starts.
    let main = if joined_title.len() == title.len() {
        main
    } else {
        0
    };
    let title = joined_title;

    // Which word of the title each word of the name stands for.
    let mut stands_for: Vec<Option<usize>> = vec![None; name.len()];
    let mut is_taken = vec![false; title.len()];
    let mut typos = 0;
    for (word, stands_for) in name.iter().zip(&mut stands_for) {
        if let Some(at) = (0..title.len()).find(|&at| !is_taken[at] && title[at].same(word)) {
            *stands_for = Some(at);
            is_taken[at] = true;
        }
    }
    for (word, stands_for) in name.iter().zip(&mut stands_for) {
        if stands_for.is_some() || word.number.is_some() || !word.is_telling() {
            continue;
        }
        let near = (0..title.len())
            .filter(|&at| !is_taken[at] && title[at].number.is_none())
            .map(|at| (strsim::osa_distance(&word.text, &title[at].text), at))
            .min();
        if let Some((distance, at)) = near {
            let length = word
                .text
                .chars()
                .count()
                .min(title[at].text.chars().count());
            if distance * 4 <= length {
                *stands_for = Some(at);
                is_taken[at] = true;
                typos += distance;
            }
        }
    }
    let shares = name
        .iter()
        .zip(&stands_for)
        .any(|(word, at)| at.is_some() && word.is_telling());
    if !shares {
        return None;
    }

    let mut cost = 0;
    let mut what = Vec::new();

    // Initials stand for the words they begin: `LOTR`, `MI`.
    for (word, stands_for) in name.iter().zip(&mut stands_for) {
        if stands_for.is_none()
            && word.text.len() > 1
            && let Some(start) = initials(word, &title, &is_taken)
        {
            let length = word.text.chars().count();
            is_taken[start..start + length].fill(true);
            *stands_for = Some(start);
            cost += 8;
            what.push(format!("the initials {}", word.text));
        }
    }

    if typos > 0 {
        let letters = joined(&title).chars().count().max(1);
        cost += (130 * typos / letters) as i32;
        what.push(format!("{typos} letters"));
    }

    // Words only the title has.
    let missing: Vec<usize> = (0..title.len()).filter(|&at| !is_taken[at]).collect();
    if missing.iter().any(|&at| title[at].is_telling()) {
        let list: Vec<&str> = missing.iter().map(|&at| title[at].text.as_str()).collect();
        what.push(format!("missing {:?}", list.join(" ")));
        let is_subtitle = main > 0 && missing.iter().all(|&at| at >= main);
        let numbers: Vec<u32> = missing.iter().filter_map(|&at| title[at].number).collect();
        cost += if numbers.iter().any(|number| *number != 1) {
            // Another part of a series of films.
            DIFFERENT
        } else if is_subtitle {
            27
        } else if missing
            .iter()
            .all(|&at| title[at].number == Some(1) || !title[at].is_telling())
        {
            8
        } else {
            let share = share(&title, missing.iter().copied());
            (12 + share).min(DIFFERENT)
        };
    } else {
        cost += missing
            .iter()
            .map(|&at| title[at].weight as i32)
            .sum::<i32>()
            .min(3);
    }

    // Words only the name has.
    let is_covered = |word: &Word| {
        titles.hold(word)
            || word.number.is_some_and(|number| {
                candidate
                    .year
                    .is_some_and(|year| number.abs_diff(u32::from(year)) <= 1)
            })
    };
    let extra: Vec<usize> = (0..name.len())
        .filter(|&at| stands_for[at].is_none() && !is_covered(&name[at]))
        .collect();
    let telling: Vec<usize> = extra
        .iter()
        .copied()
        .filter(|&at| name[at].is_telling())
        .collect();
    if !telling.is_empty() {
        let list: Vec<&str> = telling.iter().map(|&at| name[at].text.as_str()).collect();
        what.push(format!("the additional {:?}", list.join(" ")));
        let mut numbers = 0;
        for &at in &telling {
            let is_followed =
                (at + 1..name.len()).any(|at| stands_for[at].is_some() && name[at].is_telling());
            match name[at].number {
                None => {}
                // The first film of several has no number of its own.
                Some(1) => numbers += 6,
                // `3 - The Return of the King`: a place in a collection.
                Some(_) if is_followed => numbers += 8,
                Some(_) => numbers += DIFFERENT,
            }
        }
        let others = telling
            .iter()
            .copied()
            .filter(|&at| name[at].number.is_none());
        cost += (numbers + 14 * share(&name, others) / 10).min(DIFFERENT);
    } else {
        cost += extra
            .iter()
            .map(|&at| name[at].weight as i32)
            .sum::<i32>()
            .min(3);
    }

    let order: Vec<usize> = stands_for.into_iter().flatten().collect();
    if !order.is_sorted() {
        cost += 4;
        what.push("the order".to_owned());
    }
    Some((cost, what))
}

/// How much of all words the chosen ones make up, in percent.
fn share(words: &[Word], chosen: impl Iterator<Item = usize>) -> i32 {
    let all: usize = words.iter().map(|word| word.weight).sum();
    let chosen: usize = chosen.map(|at| words[at].weight).sum();
    (100 * chosen / all.max(1)) as i32
}

/// Where in the title the words begin whose first letters make up `word`.
fn initials(word: &Word, title: &[Word], is_taken: &[bool]) -> Option<usize> {
    let letters: Vec<char> = word.text.chars().collect();
    let last = title.len().checked_sub(letters.len())?;
    (0..=last).find(|&start| {
        letters.iter().enumerate().all(|(at, letter)| {
            !is_taken[start + at] && title[start + at].text.starts_with(*letter)
        })
    })
}
