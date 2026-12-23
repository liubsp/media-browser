//! One name: what hunch reads in it, and the text we show of it.

use std::borrow::Cow;

use hunch::{HunchResult, Property};

use crate::patterns as pattern;

/// The name with its brackets and spaces in one form. Whatever is shown comes from this text.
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
    let name = pattern::BRACKETED_TITLE.replace(&name, "$1$2");
    name.trim().to_owned()
}

/// What hunch finds in one name.
pub struct Reading {
    found: HunchResult,
    pub title: String,
}

/// Reads the name of a folder, or of a file without its extension. hunch never sees a whole path: it would take the
/// title or the year from any folder in it.
pub fn read(name: &str) -> Reading {
    let name = match pattern::LEADING_YEAR.captures(name) {
        Some(found) => Cow::Owned(format!("{} ({})", &found[2], &found[1])),
        None => Cow::Borrowed(name),
    };
    let mut reading = ask("", &name);
    // Hyphens stand for spaces where nothing else does.
    if !name.contains([' ', '.', '_'])
        && reading.title.matches('-').count() > 1
        && reading.title.contains(char::is_alphabetic)
    {
        reading.title = reading.title.replace('-', " ");
    }
    reading
}

/// The season a folder is for, and the title its name holds beside.
pub fn season_folder(folder: &str) -> Option<(u16, String)> {
    let folder = folder.replace('_', " ");
    let reading = ask(
        &pattern::SEASON_FOLDER.replace(&folder, "Season $n$m"),
        "05",
    );
    match reading.all(Property::Season)[..] {
        [season] => Some((season.parse().ok()?, reading.title)),
        _ => None,
    }
}

/// Asks hunch, in the spellings it knows. None of them may be shown.
fn ask(folder: &str, name: &str) -> Reading {
    // hunch cuts the word "sample" out of every title. We tell samples apart ourselves, so it gets a word it
    // doesn't know, and the titles get theirs back.
    let name = pattern::SAMPLE_WORD.replace_all(name, "${1}q${2}");
    let name = pattern::BRACKETED_NUMBER.replace_all(&name, " $1 ");
    let name = pattern::BOTH_NUMBERS.replace_all(&name, "$1$2");
    let name = pattern::NUMBER_RANGE.replace_all(&name, "$1-$2");
    let name = pattern::EAST_ASIAN_SEASON.replace(&name, "Season $1");
    let name = pattern::BRACKET_EDGE.replace_all(&name, "$1 [");
    let name = pattern::BRACKET_END.replace_all(&name, "] $1");
    let folder = pattern::EAST_ASIAN_SEASON.replace(folder, "Season $1");
    let found = hunch::hunch(&format!("{folder}/{name}.mkv"));
    let title = unmask(found.title().unwrap_or_default());
    Reading { found, title }
}

fn unmask(text: &str) -> String {
    let text = pattern::MASKED_SAMPLE.replace_all(text, "${1}p${2}");
    text.trim().to_owned()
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
        match self.all(Property::Season)[..] {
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
}

/// The country a series' name gives, in one spelling.
pub fn country_in(name: &str) -> Option<String> {
    let found = pattern::COUNTRY.captures(name)?;
    let country = found.get(1).or(found.get(2))?.as_str();
    match &*country.replace('.', "").to_uppercase() {
        "US" | "USA" | "AMERICA" => Some("US".to_owned()),
        "UK" | "GB" => Some("UK".to_owned()),
        // Two letters that say something else.
        "TV" | "HD" | "BD" => None,
        code if code.len() == 2 => Some(code.to_owned()),
        _ => Some(country.to_owned()),
    }
}

/// The name as a person would write it: without tags, and with plain spaces.
pub fn readable(whole: &str) -> String {
    let mut name = pattern::TAG_GROUP.replace_all(whole, " ");
    if !name.contains(char::is_alphanumeric) {
        // `[FOG]`: the brackets hold all there is.
        name = Cow::Owned(whole.replace(['[', ']', '{', '}'], " "));
    }
    spaced(match pattern::TAG.find(&name) {
        Some(tag) if tag.start() > 0 => &name[..tag.start()],
        _ => &name,
    })
}

/// The name with spaces for the signs that stand for them.
pub fn spaced(name: &str) -> String {
    let name = if name.trim().contains(' ') {
        name.to_owned()
    } else {
        name.replace('.', " ")
    };
    let words: Vec<&str> = name
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ").trim_matches([' ', '-']).to_owned()
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('&', " and ")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(String::from)
        .collect()
}

pub fn has_word(text: &str, word: &str) -> bool {
    let word = words(word).concat();
    words(text).contains(&word)
}

/// Whether two titles are one, whatever their case, spaces and punctuation.
pub fn same_title(a: &str, b: &str) -> bool {
    let a = words(a).concat();
    !a.is_empty() && a == words(b).concat()
}

/// Whether one title holds all the words of the other.
pub fn is_related(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    !short.is_empty() && short.iter().all(|word| long.contains(word))
}

/// Whether a name of one word is short for the title: its initials or its beginning, perhaps behind a group's name.
pub fn is_abbreviated(name: &str, title: &str) -> bool {
    if name.contains(char::is_whitespace) {
        return false;
    }
    let title = words(title);
    let initials: String = title
        .iter()
        .filter_map(|word| word.chars().next())
        .collect();
    let joined = title.concat();
    words(name).iter().any(|word| {
        let long = word.chars().count();
        !title.contains(word)
            && (long > 1 && *word == initials || long > 2 && joined.starts_with(word.as_str()))
    })
}

/// What follows `title` at the start of `name`, without the signs between them.
pub fn after_title<'n>(name: &'n str, title: &str) -> Option<&'n str> {
    let signs = |c: char| !c.is_alphanumeric();
    let mut title = words(title);
    title.retain(|word| word != "and");
    if title.is_empty() {
        return None;
    }
    let mut title = title.iter();
    let mut wanted = title.next();
    let mut rest = name.trim_start_matches(signs);
    while let Some(word) = wanted {
        let end = rest.find(signs).unwrap_or(rest.len());
        let found = rest[..end].to_lowercase();
        if found == *word {
            wanted = title.next();
        } else if found != "and" {
            return None;
        }
        rest = rest[end..].trim_start_matches(signs);
    }
    Some(rest)
}
