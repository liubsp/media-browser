//! How well one reading of a name fits one title of an entry.

use crate::Candidate;
use crate::clean::Reading;
use crate::text::{Word, is_all_latin, join_alike, joined, latin, words};

/// A title of the entry that fits word for word.
const TITLE: i32 = 60;
/// What words cost that only one of the two titles holds, if nothing explains them: more than all other evidence together
/// can make up for. One shared word, the year and the length happen to agree too often.
const DIFFERENT: i32 = 110;
/// A subtitle left out. Only the year and the length together make up for it.
pub(crate) const SUBTITLE: i32 = 33;

/// An entry's titles, ready to compare.
pub(crate) struct Titles(pub Vec<Title>);

pub(crate) struct Title {
    text: String,
    pub words: Vec<Word>,
    /// In Latin letters, if they aren't.
    pub latin: Option<Vec<Word>>,
    /// How many of the words come before a subtitle.
    main: usize,
    /// Whether it is the entry's own title, not one from another language or country.
    is_own: bool,
}

impl Titles {
    pub fn of(candidate: &Candidate) -> Self {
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
            let main = [
                text.find([':', '(', '–']),
                text.find(" - "),
                text.find(" or "),
            ]
            .into_iter()
            .flatten()
            .min()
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

    pub fn hold(&self, word: &Word) -> bool {
        self.0
            .iter()
            .any(|title| title.words.iter().any(|other| other.same(word)))
    }
}

/// How one reading fits one title.
#[derive(Clone)]
pub(crate) struct Fit {
    pub points: i32,
    /// How many telling words the name and the title share.
    pub telling: usize,
    /// Whether they also share the number of a sequel.
    pub is_numbered: bool,
    pub reason: String,
}

pub(crate) fn compare(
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
        .map(|found| Difference {
            cost: found.cost + 4,
            ..found
        });
    let found = [direct, transcribed]
        .into_iter()
        .flatten()
        .min_by_key(|found| found.cost)?;
    let points = if title.is_own { TITLE } else { TITLE - 2 } - reading.cost - found.cost;
    let mut reason = format!("title {:?} fits {:?}", reading.text, title.text);
    if !found.what.is_empty() {
        reason = format!("{reason} but for {}", found.what.join(", "));
    }
    Some(Fit {
        points,
        telling: found.telling,
        is_numbered: found.is_numbered,
        reason,
    })
}

struct Difference {
    cost: i32,
    /// What differs, in words.
    what: Vec<String>,
    /// How many telling words both share.
    telling: usize,
    is_numbered: bool,
}

/// What a name and a title differ in. `None` if they share no telling word.
fn compare_words(
    name: &[Word],
    title: &[Word],
    main: usize,
    titles: &Titles,
    candidate: &Candidate,
) -> Option<Difference> {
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
    let mut cost = 0;
    let mut what = Vec::new();
    // Initials stand for the words they begin: `LOTR`, `MI`. Two or three letters alone begin the words of many a title.
    let may_be_initials = |word: &Word| {
        word.number.is_none()
            && word.text.len() > 1
            && (name.len() > 1 || word.text.chars().count() > 3)
    };
    for (word, stands_for) in name.iter().zip(&mut stands_for) {
        if may_be_initials(word)
            && !title.iter().any(|other| other.same(word))
            && let Some(start) = initials(word, &title, &is_taken)
        {
            is_taken[start..start + word.text.chars().count()].fill(true);
            *stands_for = Some(start);
            cost += 8;
            what.push(format!("the initials {}", word.text));
        }
    }
    for (word, stands_for) in name.iter().zip(&mut stands_for) {
        if stands_for.is_none()
            && let Some(at) = (0..title.len()).find(|&at| !is_taken[at] && title[at].same(word))
        {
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
    let shared = name
        .iter()
        .zip(&stands_for)
        .filter(|(word, at)| at.is_some() && word.is_telling())
        .count();
    if shared == 0 {
        return None;
    }

    if typos > 0 {
        let letters = joined(&title).chars().count().max(1);
        cost += (130 * typos / letters) as i32;
        what.push(format!("{typos} letters"));
    }

    // Words only the title has.
    let missing: Vec<usize> = (0..title.len()).filter(|&at| !is_taken[at]).collect();
    let is_numbered = is_numbered(&name, &stands_for);
    if missing.iter().any(|&at| title[at].is_telling()) {
        let list: Vec<&str> = missing.iter().map(|&at| title[at].text.as_str()).collect();
        what.push(format!("missing {:?}", list.join(" ")));
        let is_subtitle = main > 0
            && missing
                .iter()
                .all(|&at| at >= main || !title[at].is_telling());
        let numbers: Vec<u32> = missing.iter().filter_map(|&at| title[at].number).collect();
        cost += if numbers.iter().any(|number| *number != 1) {
            // Another part of a series of films.
            DIFFERENT
        } else if is_subtitle && is_numbered {
            // `Terminator 2` names the film as well as `Terminator 2: Judgment Day`.
            8
        } else if is_subtitle {
            SUBTITLE
        } else if missing
            .iter()
            .all(|&at| title[at].number == Some(1) || !title[at].is_telling())
        {
            8
        } else {
            DIFFERENT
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
        let explained = |at: usize| {
            let is_followed =
                (at + 1..name.len()).any(|at| stands_for[at].is_some() && name[at].is_telling());
            // The first film of several has no number of its own. `3 - The Return of the King` tells a place in a
            // collection.
            name[at]
                .number
                .is_some_and(|number| number == 1 || is_followed)
        };
        cost += if telling.iter().all(|&at| explained(at)) {
            5 * telling.len() as i32
        } else {
            DIFFERENT
        };
    } else {
        cost += extra
            .iter()
            .map(|&at| name[at].weight as i32)
            .sum::<i32>()
            .min(3);
    }

    let order: Vec<usize> = stands_for
        .into_iter()
        .flatten()
        .filter(|&at| title[at].is_telling())
        .collect();
    if !order.is_sorted() {
        cost += 4;
        what.push("the order".to_owned());
    }
    Some(Difference {
        cost,
        what,
        telling: shared,
        is_numbered,
    })
}

/// Whether both have the number of a sequel, `2` or `II`, and another telling word. A word such as `Seven` may be part of
/// the title itself.
fn is_numbered(name: &[Word], stands_for: &[Option<usize>]) -> bool {
    let shared = || {
        let words = name.iter().zip(stands_for);
        words.filter(|(word, at)| at.is_some() && word.is_telling())
    };
    let is_figure = |word: &Word| {
        word.text
            .chars()
            .all(|c| c.is_ascii_digit() || "ivx".contains(c))
    };
    shared().any(|(word, _)| {
        is_figure(word) && word.number.is_some_and(|number| (2..=9).contains(&number))
    }) && shared().any(|(word, _)| word.number.is_none())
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
