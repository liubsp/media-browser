//! The ways to read a title that may still hold leftovers of a release name.
//!
//! No reading is known to be the right one, so each comes with what it costs to believe it.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::Kind;
use crate::text::{is_latin, words};

/// The years a film can come from.
const YEARS: std::ops::RangeInclusive<u16> = 1888..=2100;

/// One way to read a title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reading {
    pub text: String,
    /// A year that stood in the title.
    pub year: Option<u16>,
    pub country: Option<String>,
    /// A number that followed the title, if it is taken for that of an episode. Such a reading fits only series.
    pub episode: Option<u32>,
    /// What the name says about the file's length.
    pub length: Length,
    /// What this reading takes for granted, in points.
    pub cost: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Length {
    Usual,
    /// The name tells of another cut of the film.
    OtherCut,
    /// The file is only a piece of the film.
    Piece,
}

/// All readings of one title.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Name {
    /// Of the whole title, best first. Never empty.
    pub readings: Vec<Reading>,
    /// What may be a name of its own inside the title, such as each of two names in different languages.
    pub parts: Vec<String>,
}

macro_rules! pattern {
    ($name:ident, $pattern:expr) => {
        static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect("a valid pattern"));
    };
}

// Whole phrases of advertising, from their first word to the end.
pattern!(
    ADVERTISING,
    r"(?i)\b(?:(?:down|up)loaded\s+(?:from|by|at)|(?:en|re)coded\s+by|encode\s+by|ripp?(?:ed)?\s+by|released\s+by|presented\s+by|brought\s+to\s+you|visit\s+(?:us|our|www|http)|join\s+(?:us|our)|https?:|torrent\s+downloaded).*$"
);
pattern!(
    SITE,
    r"(?i)[\[({]?\s*\bwww\s?[. ]\s?[\w-]+(?:[. ][a-z]{2,8}){1,2}\b\s*[\])}]?|[\[({]\s*[\w-]+\.(?:com|net|org|to|cc|me|info|tv|ru|cd|ws|eu|mx|lt|am)\s*[\])}]|(?:^|\s)[@#]\w+"
);
pattern!(
    ID,
    r"(?i)[\[({]?\s*\b(?:tt\d{7,9}|(?:tmdb|tvdb|imdb)(?:id)?[-=_ :]\w+)\b\s*[\])}]?"
);
pattern!(BRACKETED_YEAR, r"[\[({]\s*((?:18|19|20|21)\d\d)\s*[\])}]");
pattern!(BRACKETS, r"[\[({]([^\[\](){}]*)[\])}]");
// A full stop right before a word, but not within `4.0`; acronyms come first, to be kept.
pattern!(
    STOP,
    r"(?P<acronym>\b(?:\p{L}\.){2,}(?:\p{L}\b)?)|(?P<number>\d\.\d)|\.(?P<next>[\p{L}\p{N}(])"
);
pattern!(HUMP, r"(\p{Ll})(\p{Lu})");
pattern!(YEAR_ATTACHED, r"(\p{L})((?:19|20)\d\d)\b");
pattern!(NUMBER_ATTACHED, r"\b(\p{L}{4,})(\d{1,2})\b");
pattern!(
    ARTICLE_LAST,
    r"(?i)^(.+?),\s*(the|a|an|der|die|das|le|la|les|el|il|los|las)\b\s*(.*)$"
);

// What only a release name holds. Everything from here on is about the file.
pattern!(
    TAG,
    r"(?ix)^(?:
        \d{3,4}[pi] | \d{3,4}x\d{3,4} | [48]k | uhd | fhd | qhd | hdr(?:10\+?)?(?:plus)? | sdr | dovi | hi10p | (?:8|10|12)-?bit
        | blu-?ray | b[dr]-?rip | bd-?remux | remux | web-?rip | web-?dl(?:-?rip)? | hd-?tv(?:rip)? | hd-?rip | dvd(?:-?rip|-?scr|5|9)
        | hd-?cam | hd-?ts | cam-?rip | cam | tv-?rip | sat-?rip | vhs-?rip | telesync | screener
        | [xh]\.?26[45] | hevc | avc | xvid | divx | av1 | vp9 | mpeg-?[24]
        | aac(?:\d.*)? | e?-?ac3 | dts(?:-?hd|-?x)? | truehd | atmos | dd[p+]?\d.* | flac | mp3 | opus
        | yts(?:\..*)? | yify | rarbg | etrg | fgt | vostfr | mkv | avi | mp4
    )$"
);

// Words about the version of a film. A title may hold them as well, so without them it is only another reading.
pattern!(
    CUT,
    r"(?ix)(?:^|\s+)(?:
        (?:the\s+)?(?:final|director'?s?|extended|theatrical|special|ultimate|unrated|international|assembly|collector'?s|limited|anniversary|remastered|restored)
            (?:\s+\w+)?\s+(?:cut|edition|version)
        | dc | extended | uncut | unrated | redux
    )\s*$"
);
pattern!(
    EDITION,
    r"(?ix)(?:^|\s+)(?:
        remastered | restored | proper | repack | internal | imax | criterion | open\s+matte | theatrical | remake
        | complete | multi | dual | dubbed | subbed | subs | audio | dub | dl | hd | sd | web | dvd | 3d | h?-?sbs
        | german | deutsch | french | english | italian | spanish | russian | hindi | japanese | korean | polish | turkish
        | ger | eng | rus | ita | esp | дубляж | лицензия
    )\s*$"
);

// From here on the name is about a part of it. The first group holds only for a series.
pattern!(
    SEASON,
    r"(?ix)(?:^|[\s,._-]+)(?:
        s\d{1,2}(?:\s*[-+,]\s*s?\d{1,2})? | (?:season|series|staffel|saison|temporada|stagione|sezon|сезон)\s*\d+
        | \d{1,2}(?:st|nd|rd|th|-й|\.)?\s*(?:season|staffel|sezon|сезон) | complete\s+series
    )(?:[\s,._-].*)?$"
);
pattern!(
    PIECE,
    r"(?ix)(?:^|[\s,._-]+)(?:
        s\d{1,2}\s*e\d{1,4} | \d{1,2}x\d{2,3} | (?:cd|dis[ck]|dvd)\s*\d{1,2} | \d+\s*(?:серия|серии)
        | (?:part|pt|teil|часть)\s*\d+\s*(?:of|von|из)\s*\d+
    )(?:[\s,._-].*|e\d.*)?$"
);
pattern!(
    INDEX,
    r"^\s*(?:0\d{1,2}|\d{1,2}(?:\s*[.)]\s|\s+-\s))[\s.)-]*(\S.*)$"
);
pattern!(
    EPISODE_NUMBER,
    r"^(.*?\S)[\s-]+(?:e|ep\.?|episode)?\s*(\d{2,4})(?:\s.*)?$"
);
pattern!(COUNTRY, r"^(.*\S)\s+(US|UK|USA|GB|AU|NZ|CA)$");
pattern!(TWO_NAMES, r"(?i)\s+(?:aka|a\.k\.a\.?|a k a)\s+|\s*[/|~]\s*");
pattern!(SUBTITLE, r"\s+[-–—]+\s+|\s*:\s+");

/// Words of a single-word folder that sorts videos rather than naming one.
const SHELVES: [&str; 22] = [
    "movie",
    "movies",
    "film",
    "films",
    "filme",
    "video",
    "videos",
    "media",
    "download",
    "downloads",
    "series",
    "serien",
    "tv",
    "shows",
    "kids",
    "kinder",
    "new",
    "watched",
    "фильмы",
    "сериалы",
    "cinema",
    "disc",
];

/// Whether `title` is the name of a folder that sorts videos.
pub(crate) fn is_shelf(title: &str) -> bool {
    SHELVES.contains(&title.trim().to_lowercase().as_str())
}

impl Reading {
    fn new(text: &str, cost: i32) -> Self {
        Self {
            text: tidy(text),
            year: None,
            country: None,
            episode: None,
            length: Length::Usual,
            cost,
        }
    }
}

/// Reads a title in every sensible way; `None` if it holds nothing but advertising.
///
/// `season` is the one that all known episodes are of.
pub(crate) fn read(title: &str, kind: Kind, season: Option<u16>) -> Option<Name> {
    let title = ID.replace_all(title, " ");
    let title = SITE.replace_all(&title, " ");
    let title = ADVERTISING.replace(&title, " ");
    let title = spaced(title.trim());
    let title = match ARTICLE_LAST.captures(&title) {
        Some(found) => format!("{} {} {}", &found[2], &found[1], &found[3]),
        None => title,
    };
    let title = BRACKETED_YEAR.replace_all(&title, " $1 ");

    let mut parts = Vec::new();
    let year_in = |text: &str| by_year(text).first().and_then(|(_, year, _)| *year);
    let outside = BRACKETS.replace_all(&title, |found: &Captures| match year_in(&found[1]) {
        Some(year) => format!(" {year} "),
        None => " ".to_owned(),
    });
    let unbracketed = title.replace(['[', ']', '(', ')', '{', '}'], " ");
    let bare = if words(&outside).is_empty() {
        unbracketed.clone()
    } else {
        parts.extend(
            BRACKETS
                .captures_iter(&title)
                .filter(|found| year_in(&found[1]).is_none())
                .map(|found| before_tags(&found[1])),
        );
        outside.into_owned()
    };
    let bare = before_tags(&bare);

    let mut readings = Vec::new();
    for (text, year, rest) in by_year(&bare) {
        for reading in without_leftovers(&text, kind) {
            let length = if PIECE.is_match(&rest) {
                Length::Piece
            } else {
                reading.length
            };
            readings.push(Reading {
                year,
                length,
                ..reading
            });
        }
    }
    // `Forbrydelsen II` with episodes of the second season.
    if kind == Kind::Series
        && let Some(season) = season.filter(|season| *season > 1)
        && let Some((before, last)) = readings[0].text.rsplit_once(' ')
        && words(last)
            .iter()
            .all(|word| word.number == Some(u32::from(season)))
    {
        readings.push(Reading {
            year: readings[0].year,
            ..Reading::new(before, 6)
        });
    }
    // `(500) Days of Summer`: what stands in brackets may belong to the title.
    for (text, year, _) in by_year(&before_tags(&unbracketed)) {
        readings.push(Reading {
            year,
            ..Reading::new(&text, 4)
        });
    }
    let whole = readings.first().map(|reading| reading.text.clone())?;
    if TWO_NAMES.is_match(&whole) {
        parts.extend(TWO_NAMES.split(&whole).map(tidy));
    }
    parts.extend(scripts(&whole));
    // Either of two names is a full title.
    let year = readings[0].year;
    for part in &parts {
        readings.push(Reading {
            year,
            ..Reading::new(part, 8)
        });
    }
    let around: Vec<String> = SUBTITLE.split(&whole).map(tidy).collect();
    // `James Bond 007 - Casino Royale`: the title may follow the name of the films it belongs to.
    if let [_, .., last] = &around[..] {
        readings.push(Reading {
            year,
            ..Reading::new(last, crate::fit::SUBTITLE)
        });
    }
    parts.extend(around);
    parts.retain(|part| *part != whole && words(part).iter().any(|word| word.is_telling()));

    let mut distinct: Vec<Reading> = Vec::new();
    for reading in readings {
        if !words(&reading.text).is_empty()
            && !distinct.iter().any(|other| {
                (&other.text, other.year, other.episode)
                    == (&reading.text, reading.year, reading.episode)
            })
        {
            distinct.push(reading);
        }
    }
    (!distinct.is_empty()).then_some(Name {
        readings: distinct,
        parts,
    })
}

/// Puts spaces where a name uses other signs, or none at all.
fn spaced(title: &str) -> String {
    let mut title = title.replace('_', " ");
    for sign in [".", "+", "-"] {
        if !title.contains(char::is_whitespace) {
            title = title.replace(sign, " ").trim().to_owned();
        }
    }
    if !title.contains(char::is_whitespace) {
        title = split_humps(&title);
    }
    // `Крестный отец.The.Godfather`
    let title = STOP.replace_all(&title, |found: &Captures| match found.name("next") {
        Some(next) => format!(" {}", next.as_str()),
        None => found[0].to_owned(),
    });
    let title = YEAR_ATTACHED.replace_all(&title, "$1 $2");
    NUMBER_ATTACHED.replace_all(&title, "$1 $2").into_owned()
}

/// `Star Wars` for `StarWars`.
pub(crate) fn split_humps(text: &str) -> String {
    HUMP.replace_all(text, "$1 $2").into_owned()
}

/// Single spaces, and no signs left over at the ends.
fn tidy(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_matches(|c: char| {
            c.is_whitespace() || matches!(c, '-' | '–' | ',' | ':' | '_' | '+' | '|' | '/')
        })
        .to_owned()
}

/// The words before the first that only a release name holds. Such words at the start are skipped.
fn before_tags(text: &str) -> String {
    let is_tag = |word: &&str| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        // `x265-GRP`: the tag stands before the group's name.
        TAG.is_match(word)
            || word
                .split_once('-')
                .is_some_and(|(first, _)| TAG.is_match(first))
    };
    text.split_whitespace()
        .skip_while(is_tag)
        .take_while(|word| !is_tag(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The title split at each year it holds, the last first, with the year and what follows it, and then as a whole: the year
/// may be part of it.
fn by_year(text: &str) -> Vec<(String, Option<u16>, String)> {
    let all: Vec<&str> = text.split_whitespace().collect();
    let mut readings: Vec<(String, Option<u16>, String)> = all
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(at, word)| {
            let digits = word.trim_matches(|c: char| !c.is_alphanumeric());
            let year = digits
                .parse()
                .ok()
                .filter(|year| digits.len() == 4 && YEARS.contains(year))?;
            let (title, rest) = if at == 0 {
                (&all[1..], &[][..])
            } else {
                (&all[..at], &all[at + 1..])
            };
            (!title.is_empty()).then(|| (title.join(" "), Some(year), rest.join(" ")))
        })
        .collect();
    readings.push((all.join(" "), None, String::new()));
    readings
}

/// The title without what a release or a numbered file adds to it, best first.
fn without_leftovers(text: &str, kind: Kind) -> Vec<Reading> {
    let piece = cut(&PIECE, text);
    let length = if piece.is_some() {
        Length::Piece
    } else {
        Length::Usual
    };
    let text = piece.unwrap_or_else(|| text.to_owned());
    let mut readings = Vec::new();
    match (cut(&SEASON, &text), kind) {
        (Some(before), Kind::Series) => readings.push(Reading::new(&before, 0)),
        (Some(before), Kind::Unsure) => {
            readings.push(Reading::new(&before, 6));
            readings.push(Reading::new(&text, 0));
        }
        _ => readings.push(Reading {
            length,
            ..Reading::new(&text, 0)
        }),
    }

    let mut without_edition = Reading {
        length,
        ..Reading::new(&text, 0)
    };
    loop {
        let (before, length, cost) = if let Some(before) = cut(&CUT, &without_edition.text) {
            (before, Length::OtherCut, 5)
        } else if let Some(before) = cut(&EDITION, &without_edition.text) {
            (before, without_edition.length, 10)
        } else {
            break;
        };
        without_edition = Reading {
            length,
            ..Reading::new(&before, without_edition.cost.max(cost))
        };
    }
    if without_edition.cost > 0 {
        readings.insert(0, without_edition);
    }
    if let Some(found) = INDEX.captures(&text) {
        readings.push(Reading::new(&found[1], 4));
    }
    if kind != Kind::Film
        && let Some(found) = COUNTRY.captures(&text)
    {
        let country = Some(found[2].to_owned());
        readings.insert(
            0,
            Reading {
                country,
                ..Reading::new(&found[1], 0)
            },
        );
    }
    if kind == Kind::Unsure
        && let Some(found) = EPISODE_NUMBER.captures(&text)
    {
        let episode = found[2].parse().ok();
        readings.push(Reading {
            episode,
            ..Reading::new(&found[1], 6)
        });
    }
    readings
}

/// The text before what `pattern` finds, if that still tells something.
fn cut(pattern: &Regex, text: &str) -> Option<String> {
    let before = &text[..pattern.find(text)?.start()];
    words(before)
        .iter()
        .any(|word| word.is_telling())
        .then(|| before.to_owned())
}

/// The Latin and the other words of a title that holds both, each with the numbers beside them.
fn scripts(text: &str) -> Vec<String> {
    let script = |word: &str| word.chars().find(|c| c.is_alphabetic()).map(is_latin);
    let mut runs: Vec<(bool, Vec<&str>)> = Vec::new();
    for word in text.split_whitespace() {
        match (script(word), runs.last_mut()) {
            (None, Some((_, run))) => run.push(word),
            (Some(latin), Some((of, run))) if *of == latin => run.push(word),
            (Some(latin), _) => runs.push((latin, vec![word])),
            (None, None) => {}
        }
    }
    if runs.len() < 2 {
        return Vec::new();
    }
    runs.into_iter()
        .map(|(_, run)| tidy(&run.join(" ")))
        .collect()
}
