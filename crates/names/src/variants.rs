//! The names a title may consist of, when it gives the film's name in two languages.

use std::ops::Range;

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
    let mut variants = vec![title.to_owned()];
    let mut names = vec![title];
    for split in splits {
        names = names.into_iter().flat_map(split).map(trimmed).collect();
        for &name in &names {
            let known = variants.iter().any(|known| known == name);
            if name.contains(char::is_alphanumeric) && !known {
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
    let mut before: Option<Run> = None;
    for run in runs(title) {
        if let Some(before) = &mut before
            && before.script != run.script
        {
            let space = title[..run.at.start].rfind(char::is_whitespace);
            let cut = match space.filter(|&space| space >= before.at.end) {
                Some(space) => space + title[space..].chars().next().map_or(0, char::len_utf8),
                None if before.script == EAST_ASIAN || run.script == EAST_ASIAN => run.at.start,
                None => {
                    before.at.end = run.at.end;
                    continue;
                }
            };
            names.push(&title[start..cut]);
            start = cut;
        }
        before = Some(run);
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
    let first = |name| runs(name).next().map(|run| run.script);
    matches!((first(a), first(b)), (Some(a), Some(b)) if a != b)
}

/// Letters of one script in a row.
struct Run {
    /// Which of the pattern's groups they are.
    script: usize,
    at: Range<usize>,
}

/// The group of Chinese and Japanese, whose names mix their signs.
const EAST_ASIAN: usize = 1;

fn runs(text: &str) -> impl Iterator<Item = Run> {
    pattern::SCRIPT.captures_iter(text).filter_map(|found| {
        let groups = found.iter().enumerate().skip(1);
        let (script, letters) = groups.into_iter().find(|(_, group)| group.is_some())?;
        Some(Run {
            script,
            at: letters?.range(),
        })
    })
}
