//! Where a name counts its season, episode or part, in the languages of Europe and the larger ones of Asia.

use std::ops::Range;

use crate::patterns as pattern;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Season,
    Episode,
    /// `Part 3`, `Osa 3`: an episode only where there is a series for it.
    Part,
    /// `Book 2`, `Livre II`: a season only as a folder's name.
    Book,
}

/// A word such as "season" with its number: `Season 2`, `2. évad`, `第05集`.
#[derive(Debug)]
pub struct Mark {
    pub kind: Kind,
    pub at: Range<usize>,
    pub number: u16,
    /// The first of several episodes: `1-2 серии`.
    first: Option<u16>,
    word: String,
}

/// The groups of the pattern for a word that counts.
const KINDS: [(&str, Kind); 6] = [
    ("season", Kind::Season),
    ("season_sign", Kind::Season),
    ("episode", Kind::Episode),
    ("episode_sign", Kind::Episode),
    ("part", Kind::Part),
    ("book", Kind::Book),
];

/// All the marks of a name, from left to right.
pub fn marks(name: &str) -> Vec<Mark> {
    let mut marks: Vec<Mark> = Vec::new();
    let mut from = 0;
    while let Some(found) = pattern::COUNTING_WORD.captures_at(name, from)
        && let Some((word, kind)) = KINDS
            .iter()
            .find_map(|(group, kind)| Some((found.name(group)?.range(), *kind)))
    {
        from = word.end;
        let free = marks.last().map_or(0, |mark| mark.at.end);
        if let Some(mark) = mark_at(name, free, word, kind) {
            from = from.max(mark.at.end);
            marks.push(mark);
        }
    }
    marks
}

/// The word with the number beside it. `2 сезон 05 серия`: a number between two words belongs to the second, if the
/// first has another one. A year behind the word is the release's: `05 серия 2020`.
fn mark_at(name: &str, free: usize, word: Range<usize>, kind: Kind) -> Option<Mark> {
    let text = &name[word.clone()];
    let mark = |at: Range<usize>, digits: &str| {
        let spelled = || match kind {
            Kind::Episode => None,
            // "Volume One" may be a title.
            Kind::Book if digits.len() > 2 => None,
            _ => in_words(digits),
        };
        let all = pattern::OF_ALL.find(&name[at.end..]);
        Some(Mark {
            kind,
            number: digits.parse().ok().or_else(spelled)?,
            first: None,
            at: at.start..at.end + all.map_or(0, |all| all.end()),
            word: text.to_lowercase(),
        })
    };
    let plural = pattern::PLURAL_WORD.is_match(text);
    let before = pattern::NUMBER_BEFORE.captures(&name[free..word.start]);
    let before = before.and_then(|found| {
        let (from, number) = (found.name("from"), found.name("number")?);
        if plural && from.is_none() {
            return None;
        }
        // `Sector 7-5 серия` has no range.
        let first = from.filter(|_| plural);
        let start = if from.is_some() && !plural {
            number.start()
        } else {
            found.get(1)?.start()
        };
        let start = free + start;
        let ordinal = found.name("ordinal").map(|sign| sign.as_str());
        // `4 season` as a whole name
        let alone = start == 0 && word.end == name.len();
        (ordinal.is_some() || alone || pattern::NUMBER_FIRST.is_match(text)).then(|| {
            let mut mark = mark(start..word.end, number.as_str())?;
            mark.first = first.and_then(|first| first.as_str().parse().ok());
            Some((mark, ordinal))
        })?
    });
    let after = pattern::NUMBER_AFTER.captures(&name[word.end..]);
    let after = after.and_then(|found| {
        let number = found.get(1)?;
        // `E 5` may be a title's letter.
        let near = text.len() > 1 || number.start() == 0;
        near.then(|| mark(word.start..word.end + number.end(), number.as_str()))?
    });
    let year = after
        .as_ref()
        .is_some_and(|mark| (1900..2100).contains(&mark.number));
    match (before, after) {
        (Some((before, ordinal)), Some(after)) => {
            let rest = name[after.at.end..].trim_start_matches([' ', '.', '_', '-']);
            let next = pattern::COUNTING_WORD.find(rest);
            let taken = next.is_some_and(|word| word.start() == 0);
            // The full stop in `Coral 3. Folge 5` may be a sentence's.
            let ordinal = ordinal.is_some_and(|sign| !sign.starts_with('.'));
            Some(if ordinal || taken || year {
                before
            } else {
                after
            })
        }
        (None, _) if plural && year => None,
        (before, after) => before.map(|(mark, _)| mark).or(after),
    }
}

/// A number in Roman or Chinese signs, or one spelled in English.
fn in_words(number: &str) -> Option<u16> {
    let words = [
        "one i 一",
        "two ii 二",
        "three iii 三",
        "four iv 四",
        "five v 五",
        "six vi 六",
        "seven vii 七",
        "eight viii 八",
        "nine ix 九",
        "ten x 十",
    ];
    let number = number.to_lowercase();
    let place = words
        .iter()
        .position(|words| words.split(' ').any(|word| word == number))?;
    u16::try_from(place + 1).ok()
}

/// Where a clear episode number stands, and whether it is a word's, as in `Episode 4`, and not `S01E04` or `1x04`.
pub fn numbered(name: &str) -> Option<(Range<usize>, bool)> {
    let code = pattern::CODE.captures(name);
    let code = code.and_then(|found| Some((found.get(1)?.range(), false)));
    code.or_else(|| {
        let mut marks = marks(name).into_iter();
        let episode = marks.find(|mark| mark.kind == Kind::Episode);
        episode.map(|mark| (mark.at, true))
    })
}

pub fn is_numbered(name: &str) -> bool {
    numbered(name).is_some()
}

/// The first season a name gives, and where. Only a folder is called by a season's year, or by no more than `Book 2`.
pub fn season_in(name: &str, folder: bool) -> Option<(u16, usize)> {
    if folder && pattern::SPECIALS_FOLDER.is_match(name) {
        return Some((0, 0));
    }
    let word = marks(name).into_iter().find(|mark| match mark.kind {
        Kind::Season if folder => !mark.is_series() || mark.at == (0..name.len()),
        Kind::Season => mark.is_season(),
        // `Chapter 2`, `Partie 2` may be either.
        Kind::Book | Kind::Part => {
            folder && mark.at.start == 0 && pattern::BOOK_WORD.is_match(&mark.word)
        }
        Kind::Episode => false,
    });
    let code = pattern::SEASON_CODE.captures(name).and_then(|found| {
        let number = found.get(2).or(found.get(3))?.as_str();
        Some((number.parse().ok()?, found.get(1)?.start()))
    });
    let word = word.map(|mark| (mark.number, mark.at.start));
    word.into_iter().chain(code).min_by_key(|&(_, start)| start)
}

impl Mark {
    /// Whether it numbers the pieces of one work, as a chapter does not.
    pub fn is_piece(&self) -> bool {
        self.kind == Kind::Part && !pattern::CHAPTER_WORD.is_match(&self.word)
    }

    fn is_series(&self) -> bool {
        pattern::SERIES_WORD.is_match(&self.word)
    }

    /// `Open Season 2008` and `Series 7` may be titles.
    fn is_season(&self) -> bool {
        self.kind == Kind::Season && self.number < 1900 && !self.is_series()
    }
}

/// The name with its season and episode words in English, the ones hunch knows.
pub fn in_english(name: &str) -> String {
    let mut english = String::new();
    let mut done = 0;
    for mark in marks(name) {
        let word = match mark.kind {
            Kind::Season if mark.is_season() => format!(" S{:02}", mark.number),
            Kind::Episode if !matches!(&*mark.word, "e" | "ep") => {
                let first = mark
                    .first
                    .map_or(String::new(), |first| format!("{first}-"));
                format!(" Episode {first}{}", mark.number)
            }
            _ => continue,
        };
        english += &name[done..mark.at.start];
        english += &word;
        done = mark.at.end;
    }
    english + &name[done..]
}
