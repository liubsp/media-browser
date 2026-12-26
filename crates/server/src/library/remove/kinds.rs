//! What the names of files and folders beside a video say about them. Whatever isn't named here is unknown and stays.

use std::ffi::OsStr;

use media_browser_names::is_bonus_folder;

use crate::stream::{stem, subtitle_type, video_of_subtitles};

/// Subtitles that players on a computer read and the server doesn't give out.
const MORE_SUBTITLES: [&str; 4] = ["idx", "smi", "sub", "sup"];

const PICTURES: [&str; 8] = ["avif", "bmp", "gif", "jpeg", "jpg", "png", "tbn", "webp"];

/// Descriptions, checksums and advertisements that come with downloads.
const TEXTS: [&str; 9] = [
    "md5", "nfo", "nzb", "sfv", "srr", "torrent", "txt", "url", "xml",
];

/// Folders beside a film for its subtitles and pictures, in lower case.
const FOLDERS: [&str; 18] = [
    "art",
    "artwork",
    "cover",
    "covers",
    "extrafanart",
    "extrathumbs",
    "proof",
    "screens",
    "screenshot",
    "screenshots",
    "sub",
    "subs",
    "subtitle",
    "subtitles",
    "thumbs",
    "untertitel",
    "vobsubs",
    "субтитры",
];

/// What may stand between a video's name and the ending of its subtitles, besides codes of two letters.
const MARKS: &str = "ara bul cat ces chi cze dan deu dut ell eng est fin fra fre ger gre heb hin hrv hun ind ita jpn \
    kor lat lav lit may mul nld nob nor pob pol por ron rum rus slk slo slv spa srp swe tha tur ukr und vie zho \
    arabic brazilian bulgarian chinese croatian czech danish deutsch dutch english español estonian finnish français \
    french german greek hebrew hindi hungarian italian italiano japanese korean latvian lithuanian nederlands \
    norwegian polish polski português portuguese romanian russian serbian simplified slovak slovenian spanish suomi \
    svenska swedish thai traditional turkish ukrainian vietnamese русский \
    closed captions commentary default forced foreign full only sdh signs songs sub subs subtitles";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subtitles,
    /// A picture or a text, of which a video has a few.
    Leftover,
    /// What systems put into every folder.
    Litter,
    /// A file that was deleted while somebody still reads it, which goes by itself.
    Closing,
    Unknown,
}

pub fn kind(name: &str) -> Kind {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let is_one_of = |endings: &[&str]| {
        ending.is_some_and(|e| endings.iter().any(|o| e.eq_ignore_ascii_case(o)))
    };
    if name.starts_with(".nfs") {
        Kind::Closing
    } else if name.starts_with("._") || matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini") {
        Kind::Litter
    } else if name.starts_with('.') {
        Kind::Unknown
    } else if subtitle_type(name).is_some() || is_one_of(&MORE_SUBTITLES) {
        Kind::Subtitles
    } else if is_one_of(&PICTURES) || is_one_of(&TEXTS) {
        Kind::Leftover
    } else {
        Kind::Unknown
    }
}

/// Whether a folder of this name holds what comes with the video beside it.
pub fn is_companion(folder: &OsStr) -> bool {
    let name = folder.to_string_lossy();
    FOLDERS.contains(&&*name.to_lowercase()) || is_bonus_folder(&name)
}

/// The videos, by their names, that subtitles surely belong to: several if they differ in nothing but the ending. None
/// if the name has more in it than languages and marks: `Alien 2.srt` and `Alien.Covenant.srt` aren't of `Alien.mkv`.
pub fn videos_of<'a>(videos: &[&'a str], subtitles: &str) -> Vec<&'a str> {
    let Some(video) = video_of_subtitles(videos.iter().copied(), subtitles) else {
        return Vec::new();
    };
    let between = stem(subtitles)
        .strip_prefix(stem(video))
        .unwrap_or_default();
    let mut words = between.split(|c: char| !c.is_alphabetic());
    if between.contains(char::is_numeric) || !words.all(is_mark) {
        return Vec::new();
    }
    let of_that_name = |other: &&&str| stem(other) == stem(video);
    videos.iter().filter(of_that_name).copied().collect()
}

fn is_mark(word: &str) -> bool {
    let is_code = word.len() == 2 && word.is_ascii() && !matches!(word, "II" | "IV" | "VI" | "IX");
    let word = word.to_lowercase();
    word.is_empty() || is_code || MARKS.split_whitespace().any(|mark| mark == word)
}
