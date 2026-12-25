//! One name: what hunch reads in it, and the text we show of it.

use std::borrow::Cow;

use hunch::{HunchResult, Property};
use unicode_normalization::UnicodeNormalization;

use crate::marks::{Kind, in_english, is_numbered, marks, numbered, season_in};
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

/// What hunch finds in one name, and the title before it.
pub struct Reading {
    pub found: HunchResult,
    /// The text before the season or episode, the year and the first release tag, whichever comes first.
    pub title: String,
    pub year: Option<u16>,
}

/// Reads the name of a folder, or of a file without its extension. hunch never sees a whole path: it would take the
/// title or the year from any folder in it.
pub fn read(name: &str) -> Reading {
    let name = year_behind(name);
    let english = in_english(&name);
    let english = pattern::BOTH_NUMBERS.replace_all(&english, "$1$2");
    let found = hunch::hunch(&format!("/{english}.mkv"));
    let year = found.year().and_then(|year| year.try_into().ok());
    let number = numbered(&name).map(|(at, _)| at.start);
    let season = season_in(&name, false).map(|(_, start)| start);
    let title = match number.into_iter().chain(season).min() {
        Some(end) => {
            let end = year_at(&name[..end], year).map_or(end, |(at, _)| at);
            title_in(&name[..end])
        }
        // `Some Title - 07`: only hunch tells such a number from a title's.
        None if found.episode().is_some() => found.title().unwrap_or_default().trim().to_owned(),
        None => film_name(&name, year).0,
    };
    Reading { found, title, year }
}

/// The name with a year in front of it put behind.
fn year_behind(name: &str) -> Cow<'_, str> {
    match pattern::LEADING_YEAR.captures(name) {
        // `2001 - A Space Odyssey (1968)`
        Some(found) if !pattern::ANY_YEAR.is_match(&found[2]) && !is_numbered(&found[2]) => {
            Cow::Owned(format!("{} ({})", &found[2], &found[1]))
        }
        _ => Cow::Borrowed(name),
    }
}

/// The year of a film or series and where it or its bracket starts, if something is before it.
fn year_at(name: &str, year: Option<u16>) -> Option<(usize, regex::Match<'_>)> {
    let bracketed = pattern::BRACKETED_YEAR.find_iter(name).last();
    let bracketed = bracketed.map(|year| year.start()).filter(|&at| at > 0);
    let bare = || name.rfind(&year?.to_string()).filter(|&at| at > 0);
    let at = bracketed.or_else(bare)?;
    Some((at, pattern::ANY_YEAR.find_at(name, at)?))
}

/// What stands behind the year of a film or series.
pub fn behind_year(name: &str, year: Option<u16>) -> Option<&str> {
    year_at(name, year).map(|(_, year)| &name[year.end()..])
}

/// A film's title and year: the text before the year, or before the first release tag.
pub fn film_name(name: &str, year: Option<u16>) -> (String, Option<u16>) {
    let name = year_behind(name);
    let year = year_at(&name, year);
    let end = year.map_or(name.len(), |(at, _)| at);
    // Before a year in brackets, `Harbour 4K` is a title.
    let bracketed = name[end..].starts_with(['(', '[']);
    let tag = pattern::TAG.find(&name).map(|tag| tag.start());
    let tag = tag.filter(|&tag| tag > 0 && tag < end && !bracketed);
    let mut title = title_in(&name[..tag.unwrap_or(end)]);
    cut_edition(&mut title, tag.is_some() && year.is_none());
    let Some((_, year)) = year else {
        return (title, None);
    };
    title = pattern::LEADING_COUNT.replace(&title, "").into_owned();
    // `Harbour (1999) Part 2` is another film than `Harbour (1999)`.
    let behind = &name[year.end()..];
    if let Some(part) = marks(behind).first()
        && part.kind == Kind::Part
        && !behind[..part.at.start].contains(char::is_alphanumeric)
    {
        title = format!("{title} {}", spaced(&behind[part.at.clone()]));
    }
    (title, year.as_str().parse().ok())
}

/// Cuts the version of a film off its title, and before release tags its languages, too.
pub fn cut_edition(title: &mut String, tagged: bool) {
    let editions = if tagged {
        &pattern::EDITION_OR_LANGUAGE
    } else {
        &pattern::EDITION
    };
    while let Some(edition) = editions.find(title) {
        let rest = title[..edition.start()].to_lowercase();
        if matches!(&*rest, "" | "the" | "a" | "an") {
            break;
        }
        title.truncate(edition.start());
    }
}

/// An episode's title: the text behind its number, up to the year, the first release tag or, where the name has no
/// spaces, the group.
pub fn episode_title(behind: &str, spaceless: bool) -> Option<String> {
    let behind = pattern::MORE_NUMBERS.replace(behind, " ");
    let start = |pattern: &regex::Regex| pattern.find(&behind).map(|found| found.start());
    let tag = start(&pattern::TAG);
    let group = start(&pattern::RELEASE_GROUP).filter(|_| spaceless);
    let year = start(&pattern::BRACKETED_YEAR);
    let end = tag.into_iter().chain(year).chain(group).min();
    // Unlike a film's, the title may be nothing but `REPACK` or `FRENCH`.
    let mut title = format!("x {}", title_in(&behind[..end.unwrap_or(behind.len())]));
    let mut bare = title.clone();
    cut_edition(&mut bare, true);
    if tag.is_some() || bare == "x" {
        title = bare;
    } else {
        cut_edition(&mut title, false);
    }
    let title = title[1..].trim_start_matches(['-', ' ']);
    let nothing = title == "END" || pattern::YEAR.is_match(title);
    (!nothing && title.contains(char::is_alphanumeric)).then(|| title.to_owned())
}

/// The season a folder's own name gives, and the title before it.
pub fn season_folder(folder: &str) -> Option<(u16, String)> {
    let (season, start) = season_in(folder, true)?;
    let before = &folder[..start];
    let end = year_at(before, read(before).year).map_or(start, |(at, _)| at);
    Some((season, title_in(&before[..end])))
}

fn is_country(name: &str) -> bool {
    let name = format!("({name})");
    let rest = pattern::COUNTRY.replace(&name, "");
    rest.trim_matches(['(', ')']).is_empty()
}

/// A title as a person would write it, from the part of a name that holds nothing behind it.
fn title_in(text: &str) -> String {
    let text = pattern::SITE.replace(text, "");
    let bare = pattern::BRACKETS.replace_all(&text, " ");
    let title = if bare.contains(char::is_alphanumeric) {
        // `Амели (Amélie)`: a second name belongs to the title. Square brackets hold tags and groups, unless the script
        // says otherwise.
        pattern::BRACKETS.replace_all(&text, |found: &regex::Captures| {
            match (found.get(1), found.get(2)) {
                (Some(name), _) if is_name(name.as_str()) => found[0].to_owned(),
                (_, Some(name))
                    if differ_in_script(name.as_str(), &bare) && is_name(name.as_str()) =>
                {
                    format!(" ({}) ", name.as_str())
                }
                _ => " ".to_owned(),
            }
        })
    } else {
        without_brackets(&text).into()
    };
    let mut title = spaced(&title);
    // Hyphens stand for spaces where nothing else does.
    if !title.contains(' ') && title.matches('-').count() > 1 && title.contains(char::is_alphabetic)
    {
        title = title.replace('-', " ");
    }
    let title = pattern::SENTENCE_END.replace(&title, "$1");
    title.trim_end_matches([' ', '-', ',', ':', '+']).to_owned()
}

/// `[FOG]`: the brackets hold all there is.
fn without_brackets(text: &str) -> String {
    text.replace(['[', ']', '{', '}'], " ")
}

/// Whether brackets hold a name rather than a remark.
fn is_name(inside: &str) -> bool {
    let inside = spaced(inside);
    let read = hunch::hunch(&format!("/{inside}.mkv"));
    read.title().is_some_and(|name| inside.starts_with(name)) && !is_country(&inside)
}

impl Reading {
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
        name = without_brackets(whole).into();
    }
    spaced(match pattern::TAG.find(&name) {
        Some(tag) if tag.start() > 0 => &name[..tag.start()],
        _ => &name,
    })
}

/// The name with spaces for the signs that stand for them.
fn spaced(name: &str) -> String {
    // `The.Boats.of.C.O.R.A.L`
    let name = name.trim();
    let kept = pattern::ACRONYM.replace_all(name, |found: &regex::Captures| {
        let behind = &name[found.get_match().end()..];
        let space = if behind.starts_with(char::is_alphanumeric) {
            " "
        } else {
            ""
        };
        format!("{}{}{space}", &found[1], found[2].replace('.', "\0"))
    });
    // Where the name has other spaces, `Vol. 2` and `4.0` keep theirs.
    let dotted = !name.contains(' ');
    let mut before = ' ';
    let next = kept.chars().skip(1).chain([' ']);
    let signs = kept.chars().zip(next).map(|(sign, next)| {
        let number = before.is_ascii_digit() && next.is_ascii_digit();
        let joins = before != '.' && (next.is_alphanumeric() || next == '(') && !number;
        before = sign;
        match sign {
            '.' if dotted || joins => ' ',
            '\0' => '.',
            _ => sign,
        }
    });
    let name: String = signs.collect();
    let words: Vec<&str> = name
        .split(|c: char| c == '_' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .collect();
    let name = words.join(" ");
    let name = pattern::GLUED_PART.replace(&name, "$1 $2");
    name.trim_matches([' ', '-']).to_owned()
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
    let (title, name) = (words(title), words(name));
    !name.is_empty() && name.iter().all(|word| title.contains(word))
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
    holds_words(a, b) || holds_words(b, a)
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
            && (long > 1 && short == initials || long > 2 && is_skeleton(short, &title))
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
    let end = title.split_off(title.iter().rposition(|word| word != "and")?);
    title.retain(|word| word != "and");
    title.extend(end);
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
    Some(rest)
}
