//! Titles as words that can be compared, whatever their spelling, script or punctuation.

use unicode_normalization::UnicodeNormalization;

/// A word of a title, without case, accents and apostrophes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Word {
    pub text: String,
    /// The value of a number, however written: `2`, `02`, `II`, `Two`.
    pub number: Option<u32>,
    /// How much the word tells: nothing for `and`, little for `the`, else about its length.
    pub weight: usize,
}

/// Words that join two others and may be written `&` or left out.
const JOINING: [&str; 7] = ["and", "und", "et", "y", "e", "i", "и"];

/// Words often left out of a file's name, and names of studios put before a title.
const LIGHT: [&str; 60] = [
    "with",
    "from",
    "for",
    "by",
    "at",
    "mit",
    "von",
    "aus",
    "avec",
    "con",
    "the",
    "a",
    "an",
    "of",
    "or",
    "in",
    "on",
    "to",
    "der",
    "die",
    "das",
    "des",
    "dem",
    "den",
    "ein",
    "eine",
    "le",
    "la",
    "les",
    "l",
    "un",
    "une",
    "du",
    "de",
    "d",
    "el",
    "los",
    "las",
    "il",
    "lo",
    "gli",
    "di",
    "o",
    "s",
    "part",
    "teil",
    "partie",
    "parte",
    "часть",
    "vol",
    "volume",
    "chapter",
    "episode",
    "marvel",
    "marvels",
    "disney",
    "disneys",
    "pixar",
    "dc",
    "или",
];

/// Words after which a Roman `I` is a number.
const BEFORE_A_NUMBER: [&str; 9] = [
    "part",
    "teil",
    "partie",
    "parte",
    "часть",
    "vol",
    "volume",
    "chapter",
    "episode",
];

impl Word {
    fn new(text: String, previous: Option<&Word>) -> Self {
        let after_part = previous.is_some_and(|word| BEFORE_A_NUMBER.contains(&word.text.as_str()));
        let number = number(&text, after_part);
        let weight = if number.is_some() {
            2
        } else if JOINING.contains(&text.as_str()) {
            0
        } else if LIGHT.contains(&text.as_str()) {
            1
        } else {
            // A character of Chinese, Japanese or Korean tells about as much as two letters.
            text.chars()
                .map(|c| if is_dense(c) { 2 } else { 1 })
                .sum::<usize>()
                .max(2)
        };
        Self {
            text,
            number,
            weight,
        }
    }

    /// Whether the word tells one title from another.
    pub fn is_telling(&self) -> bool {
        self.weight > 1
    }

    pub fn same(&self, other: &Self) -> bool {
        match (self.number, other.number) {
            (Some(one), Some(other)) => one == other,
            (None, None) => {
                self.text == other.text
                    || self.weight == other.weight && self.weight == 0
                    || without_umlauts(&self.text) == without_umlauts(&other.text)
            }
            _ => self.text == other.text,
        }
    }
}

fn is_dense(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}')
}

/// `ü` loses its dots, but a name may spell it `ue`: this makes both the same.
fn without_umlauts(word: &str) -> String {
    word.replace("ae", "a")
        .replace("oe", "o")
        .replace("ue", "u")
}

fn number(word: &str, after_part: bool) -> Option<u32> {
    if word.bytes().all(|b| b.is_ascii_digit()) {
        return word.parse().ok();
    }
    let value = match word {
        "i" | "one" | "eins" if after_part => 1,
        "one" => 1,
        "ii" | "two" | "zwei" => 2,
        "iii" | "three" | "drei" => 3,
        "iv" | "four" | "vier" => 4,
        "v" | "five" => 5,
        "vi" | "six" => 6,
        "vii" | "seven" => 7,
        "viii" | "eight" => 8,
        "ix" | "nine" => 9,
        "x" | "ten" => 10,
        "xi" | "eleven" => 11,
        "xii" | "twelve" => 12,
        "xiii" => 13,
        _ => return None,
    };
    Some(value)
}

/// The words of `text`. Letters standing alone in a row are one word: `S.H.I.E.L.D.`, `U.S.`
pub(crate) fn words(text: &str) -> Vec<Word> {
    let mut parts: Vec<String> = Vec::new();
    let mut letters = 0;
    for part in fold(text).split_whitespace() {
        let is_letter = part.len() == 1 && part.as_bytes()[0].is_ascii_lowercase();
        if is_letter && letters > 0 {
            parts
                .last_mut()
                .expect("a letter came before")
                .push_str(part);
        } else {
            parts.push(part.to_owned());
        }
        letters = if is_letter { letters + 1 } else { 0 };
    }
    let mut words: Vec<Word> = Vec::new();
    for part in parts {
        words.push(Word::new(part, words.last()));
    }
    words
}

/// Lower case without accents and apostrophes, and spaces for all other signs.
fn fold(text: &str) -> String {
    let mut folded = String::with_capacity(text.len());
    // A raised number stands apart: `Alien³` is `Alien 3`.
    let raised = |c| match c {
        '²' => Some(" 2"),
        '³' => Some(" 3"),
        _ => None,
    };
    for c in text.chars() {
        if let Some(number) = raised(c) {
            folded.push_str(number);
            continue;
        }
        for c in std::iter::once(c).nfkd().flat_map(char::to_lowercase) {
            match c {
                '\u{300}'..='\u{36f}' | '\'' | '’' | '‘' | '`' | '´' | 'ʼ' => {}
                'ß' => folded.push_str("ss"),
                'æ' => folded.push_str("ae"),
                'œ' => folded.push_str("oe"),
                'ø' => folded.push('o'),
                'ł' => folded.push('l'),
                'đ' => folded.push('d'),
                'ı' => folded.push('i'),
                // The marks of Japanese and other scripts are part of the word.
                c if c.is_alphanumeric() || matches!(c, '\u{3099}' | '\u{309a}') => folded.push(c),
                _ => folded.push(' '),
            }
        }
    }
    folded
}

/// The words in Latin letters, for comparing `Брат` with `Brat`.
pub(crate) fn latin(text: &str) -> Vec<Word> {
    words(&deunicode::deunicode_with_tofu(text, " "))
}

pub(crate) fn is_latin(c: char) -> bool {
    matches!(c, '\0'..='\u{24f}' | '\u{1e00}'..='\u{1eff}')
}

/// Whether all letters of `text` are Latin ones.
pub(crate) fn is_all_latin(text: &str) -> bool {
    text.chars().all(|c| !c.is_alphabetic() || is_latin(c))
}

pub(crate) fn joined(words: &[Word]) -> String {
    words.iter().map(|word| word.text.as_str()).collect()
}

/// Gives both titles the same spaces: `Spider Man` and `Spiderman`, `WallE` and `WALL-E`.
pub(crate) fn join_alike(some: &[Word], other: &[Word]) -> Vec<Word> {
    let mut result: Vec<Word> = Vec::new();
    let mut at = 0;
    while at < some.len() {
        let run = (2..=6)
            .filter(|length| at + length <= some.len())
            .find(|length| {
                let run = joined(&some[at..at + length]);
                other.iter().any(|word| word.text == run && word.weight > 1)
            });
        match run {
            Some(length) => {
                result.push(Word::new(joined(&some[at..at + length]), None));
                at += length;
            }
            None => {
                result.push(some[at].clone());
                at += 1;
            }
        }
    }
    result
}
