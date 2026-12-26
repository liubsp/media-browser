//! What the names of files and folders beside a video say about them. Whatever isn't named here is unknown and stays.

use std::ffi::OsStr;
use std::path::Path;

use media_browser_names::is_bonus_folder;

use crate::stream::{stem, subtitle_type, video_of_subtitles};

/// Subtitles that players on a computer read and the server doesn't give out.
const MORE_SUBTITLES: [&str; 4] = ["idx", "smi", "sub", "sup"];

const PICTURES: [&str; 8] = ["avif", "bmp", "gif", "jpeg", "jpg", "png", "tbn", "webp"];

/// Descriptions, checksums and advertisements, which nothing but a download has.
const DESCRIPTIONS: [&str; 7] = ["md5", "nfo", "nzb", "sfv", "srr", "torrent", "url"];

/// Films and episodes that the server doesn't play.
const UNPLAYED: [&str; 17] = [
    "3gp", "asf", "divx", "f4v", "flv", "iso", "m2v", "mpeg", "mpg", "mts", "ogm", "ogv", "rm",
    "rmvb", "vob", "wmv", "wtv",
];

/// Behind the name of a file that is still to come.
const UNFINISHED: [&str; 8] = [
    "!qb",
    "!ut",
    "bc!",
    "crdownload",
    "download",
    "filepart",
    "part",
    "partial",
];

/// In lower case, as all that follow.
const SUBTITLE_FOLDERS: [&str; 7] = [
    "sub",
    "subs",
    "subtitle",
    "subtitles",
    "untertitel",
    "vobsubs",
    "субтитры",
];

const PICTURE_FOLDERS: [&str; 9] = [
    "cover",
    "covers",
    "extrafanart",
    "extrathumbs",
    "proof",
    "screens",
    "screenshot",
    "screenshots",
    "thumbs",
];

/// The names of texts that come with downloads and that nobody else gives.
const ADVERTISEMENTS: [&str; 5] = [
    "ahashare.com",
    "downloaded from",
    "rarbg",
    "rarbg.com",
    "yifystatus.com",
];

/// What media programs call the pictures they keep beside a film or a series.
const USUAL: &str = "backdrop banner cdart characterart clearart clearlogo cover disc discart fanart folder keyart logo \
    movie poster series thumb tvshow";

/// These may stand with a usual name: `season01-poster`, `cover back`.
const USUAL_WITH: &str = "all back front season specials";

/// These stand behind the name of a video as well.
const BEHIND_VIDEO: &str = "landscape preview proof sample screen screens screenshot thumbs";

/// What may stand between a video's name and the ending of its subtitles: languages with their regions, and marks.
const LANGUAGES: &str = "ar bg bn bs ca cs cy da de el en es et eu fa fi fr ga gl he hi hr hu hy id is it ja ka kk ko lt lv mk \
    ml mn ms nb nl nn no pl pt ro ru sk sl sq sr sv ta te th tl tr uk ur uz vi zh \
    br cn gb hk la mx tw us hans hant \
    ara bul cat ces chi cze dan deu dut ell eng est fin fra fre ger gre heb hin hrv hun ind ita jpn \
    kor lat lav lit may mul nld nob nor pob pol por ron rum rus slk slo slv spa srp swe tha tur ukr und vie zho \
    arabic brazilian bulgarian chinese croatian czech danish deutsch dutch english español estonian finnish français \
    french german greek hebrew hindi hungarian italian italiano japanese korean latvian lithuanian nederlands \
    norwegian polish polski português portuguese romanian russian serbian simplified slovak slovenian spanish suomi \
    svenska swedish thai traditional turkish ukrainian vietnamese русский";

const MARKS: &str = "captions cc closed commentary default forced foreign full only sdh signs songs sub subs \
    subtitles";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Subtitles,
    Description,
    /// Or a media program's notes, which it names as it does pictures.
    Picture,
    Text,
    /// Another film or episode, or one that is still to come.
    Unplayed,
    /// What systems put into every folder.
    Litter,
    /// A file that was deleted while somebody still reads it, which goes by itself.
    Closing,
    Unknown,
}

pub fn kind(name: &str) -> Kind {
    let ending = ending(name);
    let is_one_of = |endings: &[&str]| endings.contains(&&*ending);
    if name.starts_with(".nfs") {
        Kind::Closing
    } else if name.starts_with("._") || matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini") {
        Kind::Litter
    } else if name.starts_with('.') {
        Kind::Unknown
    } else if subtitle_type(name).is_some() || is_one_of(&MORE_SUBTITLES) {
        Kind::Subtitles
    } else if is_one_of(&DESCRIPTIONS) {
        Kind::Description
    } else if is_one_of(&PICTURES) || ending == "xml" {
        Kind::Picture
    } else if ending == "txt" {
        Kind::Text
    } else if is_one_of(&UNPLAYED) || is_one_of(&UNFINISHED) {
        Kind::Unplayed
    } else {
        Kind::Unknown
    }
}

/// The name that the video in this file has or will have.
pub fn unplayed_name(name: &str) -> &str {
    if UNFINISHED.contains(&&*ending(name)) {
        stem(name)
    } else {
        name
    }
}

fn ending(name: &str) -> String {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    ending.unwrap_or_default().to_ascii_lowercase()
}

/// What a folder holds that comes with the video beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Companion {
    Subtitles,
    Pictures,
    Extras,
}

pub fn companion(folder: &str) -> Option<Companion> {
    let name = folder.to_lowercase();
    if SUBTITLE_FOLDERS.contains(&&*name) {
        Some(Companion::Subtitles)
    } else if PICTURE_FOLDERS.contains(&&*name) {
        Some(Companion::Pictures)
    } else {
        is_bonus_folder(folder).then_some(Companion::Extras)
    }
}

/// Whether media programs name pictures like this beside whatever film or series: `poster`, `fanart2`, `season01-poster`.
pub fn is_usual(name: &str) -> bool {
    let is_usual = |word: &str| has(USUAL, word);
    let mut words = words(stem(name));
    says(stem(name), |word| is_usual(word) || has(USUAL_WITH, word))
        && words.any(|(word, _)| is_usual(&word))
}

/// The place among the names of what goes along: the less surely a file is the video's, the sooner it is told of.
pub fn place(inside: &Path, is_named_after_video: bool) -> u8 {
    let text = |name: Option<&OsStr>| name.and_then(OsStr::to_str).unwrap_or_default().to_owned();
    let name = text(inside.file_name());
    let folder = text(inside.parent().and_then(Path::file_name));
    match kind(&name) {
        Kind::Litter => 6,
        _ if is_named_after_video => 5,
        Kind::Text if ADVERTISEMENTS.contains(&&*stem(&name).to_lowercase()) => 2,
        Kind::Text => 0,
        Kind::Picture | Kind::Description if is_usual(&name) || name == "season.nfo" => 4,
        Kind::Picture if companion(&folder) == Some(Companion::Pictures) => 2,
        Kind::Picture | Kind::Description => 1,
        _ => 3,
    }
}

/// Whether a picture or a text is named after this video: `Alien-poster.jpg` for `Alien.mkv`, but neither `Alien 2.jpg`
/// nor `Alien landscape.jpg`, which may be a photo's title.
pub fn is_named_after(video: &str, name: &str) -> bool {
    let is_telling = |word: &str| has(USUAL, word) || has(BEHIND_VIDEO, word);
    stem(name).strip_prefix(stem(video)).is_some_and(|rest| {
        rest.is_empty()
            || rest.starts_with(['-', '.'])
                && says(rest, |word| is_telling(word) || has(USUAL_WITH, word))
                && words(rest).any(|(word, _)| is_telling(&word))
    })
}

/// The videos, by their names, that a picture or a text is named after: several if they differ in nothing but the ending.
pub fn videos_of_picture<'a>(videos: &[&'a str], name: &str) -> Vec<&'a str> {
    let fitting = videos.iter().filter(|video| is_named_after(video, name));
    let nearest = fitting.max_by_key(|video| stem(video).len());
    nearest.map_or_else(Vec::new, |video| videos_named(videos, stem(video)))
}

/// What a name has in common with others that are numbered like it.
pub fn shape(name: &str) -> String {
    let mut shape = String::new();
    for letter in stem(name).chars() {
        if !letter.is_ascii_digit() {
            shape.push(letter);
        } else if !shape.ends_with('#') {
            shape.push('#');
        }
    }
    shape
}

/// Whether a text has only such words in it, perhaps with small numbers behind them.
fn says(text: &str, is_known: impl Fn(&str) -> bool) -> bool {
    let mut is_first = true;
    words(text).all(|(word, number)| {
        let has_word = is_known(&word) || word.is_empty() && !is_first;
        is_first = false;
        has_word && number.len() <= 2 && number.bytes().all(|digit| digit.is_ascii_digit())
    })
}

/// The words of a text in lower case, each with what follows from its first digit on.
fn words(text: &str) -> impl Iterator<Item = (String, &str)> {
    let words = text.split(|letter: char| !letter.is_alphanumeric());
    words.filter(|word| !word.is_empty()).map(|word| {
        let (word, number) = word.split_at(word.find(char::is_numeric).unwrap_or(word.len()));
        (word.to_lowercase(), number)
    })
}

fn has(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|known| known == word)
}

/// The videos, by their names, that subtitles surely belong to: several if they differ in nothing but the ending. None
/// if the name has more in it than languages and marks: `Alien 2.srt` and `Alien.Covenant.srt` aren't of `Alien.mkv`, but
/// `Alien.en.2.srt` is.
pub fn videos_of<'a>(videos: &[&'a str], subtitles: &str) -> Vec<&'a str> {
    let Some(video) = video_of_subtitles(videos.iter().copied(), subtitles) else {
        return Vec::new();
    };
    let between = stem(subtitles)
        .strip_prefix(stem(video))
        .unwrap_or_default();
    let is_language = |word: &str| has(LANGUAGES, &word.to_lowercase());
    let is_mark = |word: &str| is_language(word) || has(MARKS, &word.to_lowercase());
    // Behind a language, a small number counts several of it.
    let counted = between.rsplit_once('.').filter(|(before, number)| {
        let word = before.rsplit('.').next().unwrap_or_default();
        is_language(word) && matches!(number.as_bytes(), [b'0'..=b'9'])
    });
    let between = counted.map_or(between, |(before, _)| before);
    let mut words = between.split(|letter: char| !letter.is_alphanumeric());
    if !words.all(|word| word.is_empty() || is_mark(word)) {
        return Vec::new();
    }
    videos_named(videos, stem(video))
}

pub fn videos_named<'a>(videos: &[&'a str], name: &str) -> Vec<&'a str> {
    let of_that_name = |video: &&&str| stem(video) == name;
    videos.iter().filter(of_that_name).copied().collect()
}
