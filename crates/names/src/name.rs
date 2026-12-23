//! One name: what hunch reads in it, and the text we show of it.

use std::borrow::Cow;

use hunch::{HunchResult, Property};

use crate::patterns as pattern;

/// The name in the forms hunch knows, for spellings it doesn't.
pub fn tidy(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| match c {
            '【' => '[',
            '】' => ']',
            // hunch takes a backslash for a folder's end.
            '\\' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let name = pattern::BRACKETED_NUMBER.replace_all(&name, "$1");
    let name = pattern::BOTH_NUMBERS.replace_all(&name, "$1$2");
    let name = pattern::NUMBER_RANGE.replace_all(&name, "$1-$2");
    let name = pattern::SEASON_FOLDER.replace(&name, "Season $n$m");
    let name = pattern::EAST_ASIAN_SEASON.replace(&name, "Season $1");
    let name = pattern::BRACKET_EDGE.replace_all(&name, "$1 [");
    let name = pattern::BRACKET_END.replace_all(&name, "] $1");
    name.trim().to_owned()
}

pub struct Reading {
    found: HunchResult,
    pub title: String,
}

/// Reads a name without its extension, or a path of folders and such a name.
pub fn read(name: &str) -> Reading {
    // hunch cuts the word "sample" out of every title. We tell samples apart ourselves, so it gets a word it
    // doesn't know, and the titles get theirs back.
    let masked = pattern::SAMPLE_WORD.replace_all(name, "${1}q${2}");
    let (folders, stem) = masked.rsplit_once('/').unwrap_or(("", &masked));
    let stem = match pattern::LEADING_YEAR.captures(stem) {
        Some(found) => Cow::Owned(format!("{} ({})", &found[2], &found[1])),
        None => Cow::Borrowed(stem),
    };
    let found = hunch::hunch(&format!("{folders}/{stem}.mkv"));
    let mut title = unmask(found.title().unwrap_or_default());
    // Hyphens stand for spaces where nothing else does.
    if !stem.contains([' ', '.', '_'])
        && title.matches('-').count() > 1
        && title.contains(char::is_alphabetic)
    {
        title = title.replace('-', " ");
    }
    Reading { found, title }
}

fn unmask(text: &str) -> String {
    pattern::MASKED_SAMPLE
        .replace_all(text, "${1}p${2}")
        .trim()
        .to_owned()
}

impl Reading {
    pub fn is_film(&self) -> bool {
        self.found.is_movie()
    }

    pub fn is_episode(&self) -> bool {
        self.found.is_episode()
    }

    pub fn is_extra(&self) -> bool {
        self.found.is_extra()
    }

    pub fn year(&self) -> Option<u16> {
        self.found.year()?.try_into().ok()
    }

    /// The season, if the name gives exactly one.
    pub fn season(&self) -> Option<u16> {
        match self.found.all(Property::Season)[..] {
            [season] => season.parse().ok(),
            _ => None,
        }
    }

    pub fn has(&self, property: Property) -> bool {
        self.found.first(property).is_some()
    }

    pub fn first(&self, property: Property) -> String {
        unmask(self.found.first(property).unwrap_or_default())
    }

    pub fn all(&self, property: Property) -> Vec<&str> {
        self.found.all(property)
    }

    pub fn has_release_tag(&self) -> bool {
        [Property::ScreenSize, Property::Source, Property::VideoCodec]
            .into_iter()
            .any(|tag| self.has(tag))
    }

    /// The title with the country that tells two series of one name apart, which hunch takes out of it. `path` is
    /// what was read, up to the episode's number.
    pub fn title_with_country(&self, path: &str) -> String {
        let country = path
            .split('/')
            .filter(|name| is_related(name, &self.title))
            .find_map(|name| pattern::COUNTRY.find(name))
            .filter(|country| !has_word(&self.title, country.as_str()));
        match country {
            Some(country) => format!("{} {}", self.title, country.as_str()),
            None => self.title.clone(),
        }
    }
}

/// The name as a person would write it: without tags, and with spaces for the signs that stand for them.
pub fn readable(name: &str) -> String {
    let name = pattern::TAG_GROUP.replace_all(name, " ");
    let name = match pattern::TAG.find(&name) {
        Some(tag) if tag.start() > 0 => &name[..tag.start()],
        _ => &name,
    };
    let name = if name.trim().contains(' ') {
        name.to_owned()
    } else {
        name.replace('.', " ")
    };
    let words: Vec<&str> = name
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .collect();
    words.join(" ").trim_matches([' ', '-']).to_owned()
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect()
}

pub fn has_word(text: &str, word: &str) -> bool {
    words(text).contains(&word.to_lowercase())
}

pub fn same_title(a: &str, b: &str) -> bool {
    let a = words(a);
    !a.is_empty() && a == words(b)
}

/// Whether one title holds all the words of the other.
pub fn is_related(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    !short.is_empty() && short.iter().all(|word| long.contains(word))
}
