//! The names a title may consist of, when it gives the film's name in two languages.

use std::collections::HashSet;

use crate::patterns as pattern;

/// The title as it is, then the names it may consist of: `Амели (Amélie)` may be "Амели" and "Amélie". Only what a
/// change of script, `AKA`, brackets, a slash or a spaced dash sets apart is split, and wrongly at times (`Mission
/// Impossible - Fallout`), so every name but the first is a suggestion to look up. Empty for a blank title.
pub fn title_variants(title: &str) -> Vec<String> {
    split_up(title, &[by_also_known_as, by_brackets, by_signs, by_script])
}

fn split_up(title: &str, splits: &[fn(&str) -> Vec<&str>]) -> Vec<String> {
    let title = title.trim();
    if title.is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::from([title]);
    let mut variants = vec![title.to_owned()];
    let mut names = vec![title];
    for split in splits {
        names = names.into_iter().flat_map(split).map(trimmed).collect();
        for &name in &names {
            if name.contains(char::is_alphanumeric) && seen.insert(name) {
                variants.push(name.to_owned());
            }
        }
    }
    variants
}

fn trimmed(name: &str) -> &str {
    name.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | ',' | ':' | '/'))
}

fn by_also_known_as(title: &str) -> Vec<&str> {
    pattern::ALSO_KNOWN_AS.split(title).collect()
}

fn by_brackets(title: &str) -> Vec<&str> {
    title
        .split(['(', ')', '[', ']'])
        .filter(|name| !pattern::YEAR.is_match(name) || *name == title)
        .collect()
}

fn by_signs(title: &str) -> Vec<&str> {
    pattern::BETWEEN_NAMES.split(title).collect()
}

/// Splits where the script changes: between words, or anywhere next to a script written without spaces. Numbers go
/// with the name before them.
fn by_script(title: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut start = 0;
    let mut current = None;
    let mut word_start = 0;
    let mut in_word = None;
    for (at, c) in title.char_indices() {
        if c.is_whitespace() {
            word_start = at + c.len_utf8();
            in_word = None;
            continue;
        }
        let Some(script) = Script::of(c) else {
            continue;
        };
        let glued = in_word.is_some_and(|before| before != script);
        let cut = match current {
            Some(before) if before == script => None,
            Some(_) if !glued => Some(word_start),
            Some(before) if before == Script::EastAsian || script == Script::EastAsian => Some(at),
            Some(_) => continue,
            None => None,
        };
        if let Some(cut) = cut {
            names.push(&title[start..cut]);
            start = cut;
        }
        current = Some(script);
        in_word = Some(script);
    }
    names.push(&title[start..]);
    names
}

/// The title, then the names it surely gives. A dash or a slash may as well stand inside one name, and another series
/// may be called by half of it: `Coral - Harbour Unit`.
pub fn given_names(title: &str) -> Vec<String> {
    split_up(title, &[by_also_known_as, by_brackets, by_script])
}

/// Whether two names are written in different scripts.
pub fn differ_in_script(a: &str, b: &str) -> bool {
    let first = |name: &str| name.chars().find_map(Script::of);
    matches!((first(a), first(b)), (Some(a), Some(b)) if a != b)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Latin,
    Greek,
    Cyrillic,
    Hebrew,
    Arabic,
    /// Chinese and Japanese, whose names mix their signs.
    EastAsian,
    Hangul,
    Other,
}

impl Script {
    /// The script of a letter; none for digits and signs.
    fn of(c: char) -> Option<Self> {
        if !c.is_alphabetic() {
            return None;
        }
        Some(match c {
            '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}' => Self::Latin,
            '\u{370}'..='\u{3ff}' | '\u{1f00}'..='\u{1fff}' => Self::Greek,
            '\u{400}'..='\u{52f}' => Self::Cyrillic,
            '\u{590}'..='\u{5ff}' => Self::Hebrew,
            '\u{600}'..='\u{6ff}' | '\u{750}'..='\u{77f}' => Self::Arabic,
            '\u{3005}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' => {
                Self::EastAsian
            }
            '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}' => {
                Self::Hangul
            }
            _ => Self::Other,
        })
    }
}
