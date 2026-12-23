//! One name: what hunch reads in it, and the text we show of it.

use std::borrow::Cow;

use hunch::{HunchResult, Property};
use unicode_normalization::UnicodeNormalization;

use crate::patterns as pattern;
use crate::variants::{differ_in_script, given_names};

/// The text with each letter and its accents as one sign, which some systems store apart.
pub fn composed(text: &str) -> String {
    text.nfc().collect()
}

/// The name with its letters, brackets and spaces in one form. Whatever is shown comes from this text.
pub fn tidy(name: &str) -> String {
    let name: String = name
        .nfc()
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
    let name = pattern::GLUED_NUMBER.replace(&name, "$1 $2$3");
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

/// The season a folder's own name gives, and the title it holds beside.
pub fn season_folder(folder: &str) -> Option<(u16, String)> {
    for only_season in [&pattern::YEAR_SEASON, &pattern::BOOK_SEASON] {
        if let Some(found) = only_season.captures(folder) {
            return Some((found[1].parse().ok()?, String::new()));
        }
    }
    let mut folder = folder.replace('_', " ");
    if !folder.contains([' ', '.']) {
        folder = folder.replace('-', " ");
    }
    let folder = pattern::SPELLED_SEASON.replace(&folder, |found: &regex::Captures| {
        let words = [
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
        ];
        let number = words
            .iter()
            .position(|word| found[1].eq_ignore_ascii_case(word));
        format!("Season {}", number.unwrap_or_default() + 1)
    });
    let reading = ask(
        &pattern::SEASON_FOLDER.replace(&folder, "Season $n$m"),
        "05",
    );
    // `Room 104` isn't the first season.
    let bare = pattern::THREE_DIGITS.replace_all(&folder, "");
    if bare != folder && ask(&bare, "05").season().is_none() {
        return None;
    }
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
    let name = pattern::DOCTOR.replace(&name, "MqD$1");
    let name = pattern::BRACKETED_NUMBER.replace_all(&name, " $1 ");
    let name = pattern::BOTH_NUMBERS.replace_all(&name, "$1$2");
    let name = pattern::NUMBER_RANGE.replace_all(&name, "$1-$2");
    let name = pattern::LATIN_SERIYA.replace(&name, "серия");
    let name = pattern::EAST_ASIAN_SEASON.replace(&name, "Season $1");
    let name = pattern::BRACKET_EDGE.replace_all(&name, "$1 [");
    let name = pattern::BRACKET_END.replace_all(&name, "] $1");
    let folder = pattern::EAST_ASIAN_SEASON.replace(folder, "Season $1");
    let found = hunch::hunch(&format!("{folder}/{name}.mkv"));
    let mut title = unmask(found.title().unwrap_or_default());
    let whole = if folder.is_empty() { &name } else { &folder };
    if let Some(second) = second_name(&unmask(whole), &title) {
        title = format!("{title} {second}");
    }
    Reading { found, title }
}

fn is_country(name: &str) -> bool {
    let name = format!("({name})");
    let rest = pattern::COUNTRY.replace(&name, "");
    rest.trim_matches(['(', ')']).is_empty()
}

/// The name in brackets behind the title, as in `Амели (Amélie)`, which hunch leaves out.
fn second_name(whole: &str, title: &str) -> Option<String> {
    let whole = spaced(whole);
    let behind = &whole[whole.find(title).filter(|_| !title.is_empty())? + title.len()..];
    let found = pattern::NEXT_BRACKET.captures(behind)?;
    let inside = match (found.get(1), found.get(2)) {
        (Some(name), _) => name.as_str(),
        // Square brackets hold tags and groups, unless the script says otherwise.
        (None, Some(name)) if differ_in_script(name.as_str(), title) => name.as_str(),
        _ => return None,
    };
    let read = hunch::hunch(&format!("/{inside}.mkv"));
    let is_name = read.title().is_some_and(|name| inside.starts_with(name))
        && read.first(Property::Source).is_none()
        && read.first(Property::Season).is_none()
        && read.year().is_none()
        && !pattern::NO_NAME.is_match(inside)
        && !pattern::ANY_MARK.is_match(inside)
        && !is_country(inside);
    is_name.then(|| format!("({inside})"))
}

fn unmask(text: &str) -> String {
    let text = pattern::MASKED_SAMPLE.replace_all(text, "${1}p${2}");
    let text = pattern::MASKED_DOCTOR.replace_all(&text, "MD");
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
    text.replace('&', " and ")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(fold)
        .collect()
}

/// A word in the one spelling that comparisons use: small letters without accents, however an umlaut is written.
fn fold(word: &str) -> String {
    let plain: String = word
        .nfd()
        .filter(|c| !matches!(c, '\u{300}'..='\u{36f}'))
        .flat_map(char::to_lowercase)
        .collect();
    plain
        .replace('ß', "ss")
        .replace('ø', "o")
        .replace('ł', "l")
        .replace("ae", "a")
        .replace("oe", "o")
        .replace("ue", "u")
        .replace('æ', "a")
        .replace('œ', "o")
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

/// Whether the title has every word of the name.
pub fn holds_words(title: &str, name: &str) -> bool {
    let title = words(title);
    words(name).iter().all(|word| title.contains(word))
}

/// Whether a name is the title, or one of the names a title in two languages gives.
pub fn is_title(name: &str, title: &str) -> bool {
    given_names(title)
        .iter()
        .any(|title| same_title(name, title))
}

/// Whether a name without spaces ends in the title, behind a group's name perhaps: `grpthecoral`.
pub fn ends_in_title(name: &str, title: &str) -> bool {
    let title = words(title).concat();
    !name.contains(char::is_whitespace)
        && title.chars().count() > 4
        && words(name).concat().ends_with(&title)
}

/// Whether one title holds all the words of the other.
pub fn is_related(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    !short.is_empty() && short.iter().all(|word| long.contains(word))
}

/// Whether a name without spaces is short for the title, perhaps behind a group's name: its initials, its beginning or
/// its consonants, with the number of a disc or the film's year at the end.
pub fn is_abbreviated(name: &str, title: &str, year: Option<u16>) -> bool {
    if name.contains(char::is_whitespace) {
        return false;
    }
    let title = words(title);
    let initials: String = title
        .iter()
        .filter_map(|word| word.chars().next())
        .collect();
    let joined = title.concat();
    let year = year.map_or(String::new(), |year| year.to_string());
    words(name).iter().any(|word| {
        if word.chars().count() > 2 && *word == initials {
            return true;
        }
        let short = word.trim_end_matches(|c: char| c.is_ascii_digit());
        let number = &word[short.len()..];
        let of_year = number.len() > 1 && year.ends_with(number);
        if short == joined {
            // `coral2` may be the second film.
            return title.len() > 1 && number.is_empty() || number == "1" || of_year;
        }
        let long = short.chars().count();
        (number.len() < 2 || of_year)
            && !title.iter().any(|known| known == short)
            && (long > 1 && short == initials
                || long > 2 && joined.starts_with(short)
                || long > 2 && is_skeleton(short, &title))
    })
}

/// Whether a word is what is left of the title, from the start of one of its words, without vowels: `mtrx`.
fn is_skeleton(short: &str, title: &[String]) -> bool {
    let vowel = |c: char| "aeiouаеиоуыэюя".contains(c);
    if short.chars().skip(1).any(vowel) {
        return false;
    }
    (0..title.len()).any(|from| {
        let mut letters = title[from..].iter().flat_map(|word| word.chars());
        let begins = title[from].chars().next() == short.chars().next();
        begins && short.chars().all(|c| letters.any(|letter| letter == c))
    })
}

/// What follows `title`, or one of the names it gives, at the start of `name`, without the signs between them.
pub fn after_title<'n>(name: &'n str, title: &str) -> Option<&'n str> {
    given_names(title)
        .iter()
        .find_map(|title| after_name(name, title))
}

fn after_name<'n>(name: &'n str, title: &str) -> Option<&'n str> {
    let signs = |c: char| !c.is_alphanumeric();
    let mut title = words(title);
    let ends_in_and = title.last().is_some_and(|word| word == "and");
    title.retain(|word| word != "and");
    if title.is_empty() {
        return None;
    }
    let mut title = title.iter();
    let mut wanted = title.next();
    let mut rest = name.trim_start_matches(signs);
    while let Some(word) = wanted {
        let end = rest.find(signs).unwrap_or(rest.len());
        let found = fold(&rest[..end]);
        if found == *word {
            wanted = title.next();
        } else if found != "and" {
            return None;
        }
        rest = rest[end..].trim_start_matches(signs);
    }
    let end = rest.find(signs).unwrap_or(rest.len());
    if ends_in_and && fold(&rest[..end]) == "and" {
        rest = rest[end..].trim_start_matches(signs);
    }
    Some(rest)
}
