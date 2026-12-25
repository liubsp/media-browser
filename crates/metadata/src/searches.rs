//! The searches that may lead to an entry, likeliest first.

use crate::clean::{self, Name, is_shelf, split_humps};
use crate::text::words;
use crate::{Clues, EntryKind, Kind, Query};

/// No film or series is worth more searches than this.
pub const MAX_SEARCHES: usize = 12;

/// How many of them are kept for shortened titles.
const SHORTENED: usize = 4;

/// The clues for each way to read the name they come from, with the titles' readings.
pub(crate) fn views(clues: &Clues) -> Vec<(Clues, Vec<(usize, Name)>)> {
    let other = clues.other.as_ref().map(|other| Clues {
        titles: other.titles.clone(),
        year: other.year,
        episodes: other.episodes.clone(),
        ..clues.clone()
    });
    let views = [Some(clues.clone()), other].into_iter().flatten();
    views
        .map(|clues| {
            let names = names(&clues);
            (clues, names)
        })
        .collect()
}

/// The clues' titles with their readings. The second value is the title's place in the clues.
fn names(clues: &Clues) -> Vec<(usize, Name)> {
    let mut seasons = clues.episodes.iter().map(|(season, _)| *season);
    let season = seasons
        .next()
        .filter(|first| seasons.all(|season| season == *first));
    clues
        .titles
        .iter()
        .enumerate()
        .filter(|(at, title)| *at == 0 || !is_shelf(title))
        .filter_map(|(at, title)| Some((at, clean::read(title, clues.kind, season)?)))
        .collect()
}

/// At most [`MAX_SEARCHES`] different searches for what `clues` describe.
pub fn searches(clues: &Clues) -> impl Iterator<Item = Query> + use<> {
    let mut lists: Vec<_> = views(clues)
        .iter()
        .map(|(clues, names)| searches_of(clues, names).into_iter())
        .collect();
    // In turn, so that each way to read the name gets its likeliest ones.
    let mut all: Vec<Query> = Vec::new();
    while let turn @ [_, ..] = &lists
        .iter_mut()
        .filter_map(Iterator::next)
        .collect::<Vec<_>>()[..]
    {
        for query in turn {
            if !all.contains(query) {
                all.push(query.clone());
            }
        }
    }
    all.truncate(MAX_SEARCHES);
    all.into_iter()
}

fn searches_of(clues: &Clues, names: &[(usize, Name)]) -> Vec<Query> {
    let mut whole = List::new(clues.kind);

    // Every title as it is, with its year, and the first also without.
    for (_, name) in names {
        let best = &name.readings[0];
        whole.add(&best.text, clues.year.or(best.year));
    }
    for (_, name) in names {
        whole.add(&name.readings[0].text, None);
        if let Some(year) = clues.year {
            // The year may be part of the title: `2001: A Space Odyssey`, `Blade Runner 2049`.
            let text = &name.readings[0].text;
            whole.add(&format!("{text} {year}"), None);
            whole.add(&format!("{year} {text}"), None);
        }
        // Two names, or a name and its subtitle.
        for part in &name.parts {
            whole.add(part, clues.year.or(name.readings[0].year));
        }
        for reading in &name.readings[1..] {
            whole.add(&reading.text, clues.year.or(reading.year));
        }
    }
    for (_, name) in names {
        for text in other_spellings(&name.readings[0].text) {
            whole.add(&text, None);
        }
    }

    let mut shortened = List::new(clues.kind);
    for (_, name) in names {
        let year = clues.year.or(name.readings[0].year);
        for text in shorter(&name.readings[0].text) {
            shortened.add(&text, year);
        }
    }

    let mut all = whole.finish();
    let short: Vec<Query> = shortened
        .finish()
        .into_iter()
        .filter(|query| !all.contains(query))
        .collect();
    all.truncate(MAX_SEARCHES - SHORTENED.min(short.len()));
    all.extend(short);
    all.truncate(MAX_SEARCHES);
    all
}

/// The title without its last word, its last two and so on, in turn with the same from the start.
fn shorter(text: &str) -> Vec<String> {
    let all: Vec<&str> = text
        .split_whitespace()
        .filter(|word| word.contains(char::is_alphanumeric))
        .collect();
    (1..all.len())
        .flat_map(|less| [&all[..all.len() - less], &all[less..]])
        .map(|rest| rest.join(" "))
        .filter(|rest| {
            words(rest)
                .iter()
                .any(|word| word.is_telling() && word.number.is_none())
        })
        .collect()
}

/// The title as it may be spelled at the provider: `Star Wars` for `StarWars`, `IV` or `Four` for `4`, `ü` for `ue`, and
/// Cyrillic for a transcribed Russian title.
fn other_spellings(text: &str) -> Vec<String> {
    let apart = split_humps(text);
    let umlauts = with_umlauts(text);
    let mut spellings = vec![
        with_numbers(text, &ROMAN),
        with_numbers(text, &ENGLISH),
        apart,
        with_numbers(&umlauts, &ROMAN),
        umlauts,
    ];
    let lower = text.to_lowercase();
    if text.is_ascii() && !NOT_RUSSIAN.iter().any(|letters| lower.contains(letters)) {
        spellings.push(cyrillic(&lower));
    }
    spellings
}

fn with_umlauts(text: &str) -> String {
    let pairs = [
        ("ae", "ä"),
        ("oe", "ö"),
        ("ue", "ü"),
        ("Ae", "Ä"),
        ("Oe", "Ö"),
        ("Ue", "Ü"),
    ];
    pairs
        .into_iter()
        .fold(text.to_owned(), |text, (from, to)| text.replace(from, to))
}

/// The title with its numbers from 2 written as in `names`. A first film has none, and a title may begin with one.
fn with_numbers(text: &str, names: &[&str]) -> String {
    let spelled = text.split_whitespace().enumerate().map(|(at, word)| {
        let number: usize = word.trim_start_matches('0').parse().unwrap_or(0);
        let index = number.checked_sub(2).filter(|_| at > 0);
        index.and_then(|at| names.get(at).copied()).unwrap_or(word)
    });
    spelled.collect::<Vec<_>>().join(" ")
}

const ROMAN: [&str; 11] = [
    "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII",
];
const ENGLISH: [&str; 11] = [
    "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "Eleven", "Twelve",
];

/// Letters that no transcription of Russian holds.
const NOT_RUSSIAN: [&str; 8] = ["w", "q", "x", "th", "ck", "ee", "oo", "ph"];

fn cyrillic(text: &str) -> String {
    const LETTERS: [(&str, &str); 43] = [
        ("shch", "щ"),
        ("sch", "щ"),
        ("yo", "ё"),
        ("jo", "ё"),
        ("zh", "ж"),
        ("kh", "х"),
        ("ts", "ц"),
        ("ch", "ч"),
        ("sh", "ш"),
        ("yu", "ю"),
        ("ju", "ю"),
        ("ya", "я"),
        ("ja", "я"),
        ("ye", "е"),
        ("iy", "ий"),
        ("yy", "ый"),
        ("ay", "ай"),
        ("oy", "ой"),
        ("ey", "ей"),
        ("a", "а"),
        ("b", "б"),
        ("v", "в"),
        ("w", "в"),
        ("g", "г"),
        ("d", "д"),
        ("e", "е"),
        ("z", "з"),
        ("i", "и"),
        ("j", "й"),
        ("k", "к"),
        ("l", "л"),
        ("m", "м"),
        ("n", "н"),
        ("o", "о"),
        ("p", "п"),
        ("r", "р"),
        ("s", "с"),
        ("t", "т"),
        ("u", "у"),
        ("f", "ф"),
        ("h", "х"),
        ("c", "ц"),
        ("y", "ы"),
    ];
    let mut result = String::with_capacity(2 * text.len());
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let (from, to) = LETTERS
            .into_iter()
            .find(|(from, _)| rest.starts_with(from))
            .unwrap_or((&rest[..first.len_utf8()], &rest[..first.len_utf8()]));
        result.push_str(match from {
            "'" => "ь",
            _ => to,
        });
        rest = &rest[from.len()..];
    }
    result
}

/// Queries without repetition.
struct List {
    kind: Kind,
    queries: Vec<Query>,
}

impl List {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            queries: Vec::new(),
        }
    }

    fn add(&mut self, title: &str, year: Option<u16>) {
        let kinds: &[EntryKind] = match self.kind {
            Kind::Film => &[EntryKind::Film],
            Kind::Series => &[EntryKind::Series],
            Kind::Unsure => &[EntryKind::Film, EntryKind::Series],
        };
        self.queries.extend(kinds.iter().map(|&kind| Query {
            title: title.to_owned(),
            year,
            kind,
        }));
    }

    fn finish(self) -> Vec<Query> {
        let mut distinct: Vec<Query> = Vec::new();
        for query in self.queries {
            let title = words(&query.title);
            let is_new = distinct.iter().all(|other| {
                (other.year, other.kind) != (query.year, query.kind) || words(&other.title) != title
            });
            if !title.is_empty() && is_new {
                distinct.push(query);
            }
        }
        distinct
    }
}
