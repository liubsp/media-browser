//! The searches that may lead to an entry, likeliest first.

use crate::clean::{self, Name, is_shelf};
use crate::text::words;
use crate::{Clues, EntryKind, Kind, Query};

/// No film or series is worth more searches than this.
pub const MAX_SEARCHES: usize = 12;

/// How many of them are kept for shortened titles.
const SHORTENED: usize = 4;

/// The clues' titles with their readings. The second value is the title's place in the clues.
pub(crate) fn names(clues: &Clues) -> Vec<(usize, Name)> {
    clues
        .titles
        .iter()
        .enumerate()
        .filter(|(at, title)| *at == 0 || !is_shelf(title))
        .filter_map(|(at, title)| Some((at, clean::read(title, clues.kind)?)))
        .collect()
}

/// At most [`MAX_SEARCHES`] different searches for what `clues` describe.
pub fn searches(clues: &Clues) -> impl Iterator<Item = Query> + use<> {
    let names = names(clues);
    let mut whole = List::new(clues.kind);

    // Every title as it is, with its year, and the first also without.
    for (_, name) in &names {
        let best = &name.readings[0];
        whole.add(&best.text, clues.year.or(best.year));
    }
    for (_, name) in &names {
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

    let mut shortened = List::new(clues.kind);
    for (_, name) in &names {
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
    all.into_iter()
}

/// The title without its last word, its last two and so on, in turn with the same from the start.
fn shorter(text: &str) -> Vec<String> {
    let all: Vec<&str> = text.split_whitespace().collect();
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
            if !words(&query.title).is_empty() && !distinct.contains(&query) {
                distinct.push(query);
            }
        }
        distinct
    }
}
