//! The patterns that decide what hunch's reading leaves open. The `regex` crate matches in linear time.

use std::sync::LazyLock;

use regex::Regex;

macro_rules! patterns {
    ($($(#[$doc:meta])* $name:ident = $pattern:expr;)*) => {
        $($(#[$doc])* pub static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(&with_words($pattern)).expect("a valid pattern"));)*
    };
}

/// The words for a season, wherever they stand in a name.
const SEASON: &str =
    "seasons?|series|s[eé]rie|s[eé]ria|staffel|saison|temporada|tempada|stagione|sezon|sezonul
    |se[zs][oó]na|sezonas|[řr]ada|[ée]vad|seizoen|s[æa]e?son|s[äa]song|sesong|kausi|hooaeg|sezoni
    |sería|séasúr|сезон|сезона|σεζόν|σαιζόν|κύκλος|עונה|الموسم|موسم|シーズン|시즌|सीज़न|सीजन";
/// The words for an episode, wherever they stand in a name.
const EPISODE: &str =
    "e|ep|episodes?|epis[oó]dio|épisode|episod(?:ul)?|epizod(?:a|as|e)?|epizód|folge|afsnit|avsnitt
    |aflevering|odcinek|odc|jakso|r[ée]sz|b[öo]l[üu]m|puntata|сер(?:и[ийяї]|ія|ії)|seri[jy]a|sērija
    |эпизод|епізод|епизод|выпуск|випуск|επεισόδιο|eipeasóid|þáttur|פרק|الحلقة|حلقة|एपिसोड";
/// The words that may also count parts of a film, or mean something else.
const PART: &str =
    "part|pt|teil|deel|del|d[íi]l|diel|osa|partie|parte|cap|cap[íi]tulo|cap[íi]tol|capitolo|chapter
    |chapitre|kapitel|kapitola|часть|глава|частина|deo|dio|daļa|dalis|części?|cz|μέρος|भाग|#";
/// The words that count seasons only as a folder's name.
const BOOK: &str =
    "book|buch|livre|libro|kniha|raamat|boek|bok|bog|volume|vol|module|chapter|partie|parte|tome|tomo
    |том|книга|глава";
/// The words for a trailer or teaser.
const TRAILER: &str = "tr[aá]iler|treiler|traileri|bande[\\s._-]?annonce|zwiastun|fragman|el[őo]zetes|upout[áa]vka|vorschau
    |трейлер|анонс|τρέιλερ|טריילר|预告片?|預告片?|予告編?|예고편|ट्रेलर";

/// The words for a version of a film.
const VERSION: &str = "(?:the\\s)?complete(?:\\sseries)?|extended|theatrical|unrated|uncut|remastered
    |(?:the\\s)?(?:director'?s|extended|theatrical|final|special|ultimate|unrated|uncut|international|collector'?s|anniversary)
    \\s(?:cut|edition|version)";

fn with_words(pattern: &str) -> String {
    [
        ("<SEASON>", SEASON),
        ("<EPISODE>", EPISODE),
        ("<PART>", PART),
        ("<BOOK>", BOOK),
        ("<TRAILER>", TRAILER),
        ("<VERSION>", VERSION),
    ]
    .iter()
    .fold(pattern.to_owned(), |pattern, (name, words)| {
        let words: String = words.split_whitespace().collect();
        pattern.replace(name, &words)
    })
}

patterns! {
    EXTENSION = r"(?i)\.[a-z0-9]{0,4}[a-z][a-z0-9]{0,3}$";
    YEAR = r"^(19|20)\d\d$";
    /// `14.03.2024` or `03.14.2024`, which hunch reads as a title and a year.
    DAY = r"(?x)(?:^|[\s_(]|[^\d][.-]) (?: (0?[1-9]|[12]\d|3[01]) [._-] (0?[1-9]|1[0-2])
        | (0?[1-9]|1[0-2]) [._-] (0?[1-9]|[12]\d|3[01]) ) [._-] (19|20)\d\d \b";
    YEAR_END = r"[\s(\[]+(19|20)\d\d[)\]]?$";
    /// The first year of a series that ran for several.
    YEARS = r"[(\[]((?:19|20)\d\d)\s*[-–]";
    BRACKETED_YEAR = r"[(\[](19|20)\d\d[)\]]";
    /// A word that counts, or a sign that does behind a number.
    COUNTING_WORD = r"(?i)(?:^|[^\pL]|[一二三四五六七八九十])(?:(?:(?P<season><SEASON>)|(?P<episode><EPISODE>)|(?P<part><PART>)|(?P<book><BOOK>))(?:$|[^\pL])|(?P<season_sign>[季期])|(?P<episode_sign>[話话集回화회]))";
    NUMBER_BEFORE = r"(?i)((?:^|[^\pL\pN]|第\s*)(?:(?P<from>\d{1,3})\s?-\s?)?(?P<number>\d{1,4}|[一二三四五六七八九十]))(?P<ordinal>st|nd|rd|th|[eè]me|\.\s|[ºª]|-?(?:й|я|ый|ая|ой))?[\s._-]*$";
    NUMBER_AFTER = r"(?i)^(?:[\s._]{0,2}|-)(\d{1,4}|[ivx]{1,4}|one|two|three|four|five|six|seven|eight|nine|ten)(?:$|[^\pL\pN]|[ev]\d)";
    /// Words behind their number even without a full stop. `Area 51 Season 1` is no season 51.
    NUMBER_FIRST = r"(?i)^(сезон.*|сер[иі].*|эпизод|епізод|епизод|выпуск|випуск|se[zs].*|[ée]vad|r[ée]sz|epiz[oó]d|b[öo]l[üu]m|hooaeg|osa|jakso|kausi|[řr]ada|d[íi]l|diel|odc.*|seri[jy]a|[季期話话集回화회]|시즌|シーズン)$";
    /// `05 of 10`
    OF_ALL = r"(?i)^[\s._]*(?:of|из|з|von|sur|z)[\s._]*\d{1,3}\b";
    /// Also "series" alone, or a film's `Serie`: a season only if a folder's name is nothing else.
    SERIES_WORD = r"(?i)^(series|s[eé]rie|s[eé]ria)$";
    BOOK_WORD = r"(?i)^(<BOOK>)$";
    /// Words that say how many episodes there are, unless a range is before them.
    PLURAL_WORD = r"(?i)^сер(ии|ий|ії)$";
    CHAPTER_WORD = r"(?i)^(chap|cap|kap|глава)";
    CODE = r"(?i)(?:^|[^\pL\pN])(s\d{1,4}[\s._-]*ep?\d+(?:[\s._-]*s?\d*e\d+)*|\d{1,2}x\d{2,3}(?:x\d{2,3})*\b)";
    SEASON_CODE = r"(?i)(?:^|[^\pL\pN])(s(\d{1,4})(?:$|[^\pL\pN]|[\s._-]*e)|(\d{1,2})x\d\d)";
    SPECIALS_FOLDER = r"(?i)^specials$";
    /// Seven and a half: a recap between two episodes.
    HALF_NUMBER = r"(^|\s-\s)\d{1,4}\.\d\b";
    WORD_AND_NUMBER = r"^\pL+[\s._-]*\d{1,3}$";
    /// `- 07`, as nobody writes a number inside a film's title.
    DASH_COUNT = r"[\s_]-[\s_]0\d";
    /// `05`, `05 - The Storm`, `05. The Storm`, `05-06 - The Storm`.
    COUNTED = r"(?ix)^ [\#(\[]? (?P<first>\d{1,4}) (?:v\d)? [)\]]? (?: (?:-|\s*[&+]\s*) (?P<last>\d{1,3}) )? (?: \s of \s \d+ )?
        (?P<separator> \s*-\s+ | \.\s* | [\s_]+ | - | $ ) (?P<rest>.*) $";
    /// `Low Tide 03`, `crl203`, `Lecture 03 - Low Tide`: a number behind other words than the series' title.
    END_COUNT = r"^(?P<name>.*?\pL)(?i:[\s._-]+(?:e|ep|episode))?[^\pL\d]*(?P<first>\d{2,4})[)\]]?(?:\s+-\s+(?P<rest>.*))?$";

    SAMPLES_FOLDER = r"(?i)^!?(samples?|(<TRAILER>)\pL{0,2})$";
    /// Folders that can hold nothing but bonus material.
    BONUS_FOLDER = r"(?ix)^( bonus[\s._-]?(features?|material|disc|dvd) | special[\s._-]features? | featurettes?
        | behind[\s._-]?the[\s._-]?scenes | deleted[\s._-]?scenes? | making[\s._-]of | backdrops
        | доп(\.|олнительные)[\s._-]*материалы )$";
    /// Folders that hold bonus material beside a film, and something else on a shelf.
    EXTRAS_FOLDER = r"(?i)^(extras?|bonus|bonusy|dodatki|бонусы?|интервью|interviews?|shorts?|scenes?|clips?|others?|proof|s)$";
    SHORTS_FOLDER = r"(?i)^(shorts?|scenes?|clips?|others?|proof|s)$";

    SAMPLE_START = r"(?i)^sample(-.*)?$";
    /// `Film-trailer`, `Film-behindthescenes2`: how media servers want bonus files named.
    TIGHT_MARK = r"(?x)^(?P<rest>.+)-(?P<word> (?i:sample|teaser|<TRAILER>) | featurette | interview | scene | short
        | clip | deleted | other | extra | bts | behindthescenes )\d*$";
    MARK = r"(?ix)^ (?: (?P<rest>.*?[^\s._(\[-]) (?P<separator>[\s._(\[-]+) )?
        (?P<word> sample | (?:<TRAILER>)\pL{0,2} | (?:teaser|featurette|interview|extra|blooper|outtake)s? | тизер | интервью | bonus | promo | bts | making[\s._-]of
            | behind[\s._-]the[\s._-]scenes | deleted[\s._-]scenes? | gag[\s._-]reel )
        [\s._\#-]* \d{0,2} [)\]]? $";
    /// The words that by themselves name no film.
    CLEAR_MARK = r"(?i)^(sample|(<TRAILER>)\pL{0,2}|teasers?|тизер|featurettes?|deleted.*|gag.*|bloopers?|outtakes?)$";
    MARK_START = r"(?i)^(?:the[\s._]+)?(<TRAILER>|teaser|featurette|bonus|(?P<making>making[\s._-]+of))(?P<separator>[\s._-]+)(?P<rest>.+)$";
    /// A mark behind a film's year or title, unless the file only comes with it.
    MARK_BEHIND = r"(?ix)(?:^|[^\pL\pN]) (?P<with> (?: with | incl(?:uding|\.)? | plus | and | mit | avec | con | [+&] ) [\s._-]+ )?
        (?: sample | (?:<TRAILER>)\pL{0,2} | (?:teaser|featurette|blooper|outtake)s? | тизер | gag[\s._-]reel
            | behind[\s._-]the[\s._-]scenes | deleted[\s._-]scenes?
            | (?P<weak> interviews? | интервью | extras? | bonus | promo | making[\s._-]of ) ) (?:$|[^\pL\pN])";
    /// The end of a release name: a tag, a year, an episode's number, a closing bracket or a group.
    RELEASE_END = r"(?ix)( \d{3,4}[pi] | [xh][.\s]?26[45] | hevc | bluray | web | web-?dl | webrip | hdtv | (19|20)\d\d
        | e\d+ | [)\]] | -[a-z0-9]+ )$";
    PHRASE_END = r"(?i)\b(official|teaser)$";
    /// Adverts left in downloads.
    ADVERT = r"(?i)^(www\.[a-z0-9-]+\.[a-z]{2,4}|(rarbg|yts|yify|etrg|ettv|eztv|1337x|ganool|torrentgalaxy|tgx)(\.[a-z]{2,3})?)$";
    /// The group behind a release name: capitals, with at least one letter.
    RELEASE_GROUP = r"-([A-Z0-9]*[A-Z][A-Z0-9]*)$";

    DISC_FOLDER = r"(?i)^(cd|dis[ck]|dvd|part)[\s._-]*\d{1,2}$";
    COLLECTION = r"(?i)\b(collection|trilogy|quadrilogy|anthology|box\s?set|filmography|films|movies)\b";
    /// Folders that sort a library and name no series.
    SHELF = r"(?ix)^( tv([\s._-]?(shows?|series|serien))? | shows? | series | serien | anime | films? | \pL*filme | movies?
        | videos? | downloads? | media | kids | documentar(y|ies) | сериалы | фильмы | мультфильмы )$";
    /// What folders for a quality are named by.
    QUALITY = r"(?i)\b(\d{3,4}[pi]|[48]k|uhd|fhd|hd|sd|hdr(10)?|dv|blu-?ray|bd|bdrip|brrip|web(-?dl|-?rip)?|hdtv|dvd(rip)?|remux|[xh]\.?26[45]|hevc|avc|10bit)\b";
    /// One of several folders of the same work.
    PIECE_FOLDER = r"(?i)^((book|volume|vol|part|module|chapter|cd|dis[ck]|dvd)[\s._-]*)?\d+$";

    /// What cameras, phones and screen recorders call their files.
    CAMERA = r"(?ix)^( (img|vid|mvi|mov|dsc[nf]?|pxl|dji|gopr|g[hxp]\d\d|p\d{3})[\s_-]?\d{3,}
        | \d{8}[\s_-]\d{4,6} | \d{4}-\d\d-\d\d[\s_-]+\d\d[._-]\d\d
        | (whatsapp\ video|screen[\s_-]?recording).*\d )";
    /// Names a program or a hurried hand gives, which say nothing about the film.
    GENERIC = r"(?i)^(video|movie|film|main|feature|untitled|clip|track|title|part|cd|dis[ck])([\s._-]*t?\d{1,3})?$";
    NOTHING_SAID = r"(?i)^(video|movie|film|main|feature|untitled|clip|track|title)$";
    /// The release tags that end a title.
    TAG = r"(?i)[\s._(\[-]+(\d{3,4}[pi]|[48]k|uhd|blu-?ray|bd|bdrip|bdremux|brrip|web(?:[\s._-]+(?:[xh]\.?26[45]|hevc|\d{3,4}p))|web-?dl|web-?rip|hdtv|hdtvrip|hdrip|satrip|dvd|dvdrip|dvdscr|pdtv|remux|xvid|divx|[xh]\.?26[45]|hevc|(?:cd|dis[ck])\d)\b";
    /// Tags that people's own discs bear as well.
    DISC_TAG = r"(?i)^(dvd|(cd|dis[ck])\d)$";
    TAG_GROUP = r"\[(?:[^\[\]]*[^\d\[\]][^\[\]]*)?\]|\{[^{}]*\}";
    /// With one left open, as in `Harbour (TV Movie 2011)` before the year.
    BRACKETS = r"\(([^()]*)\)|\[([^\[\]]*)\]|\{[^{}]*\}|[(\[][^)\]]*$";
    /// The version of a film, behind its title.
    EDITION = r"(?i)[\s(-]+(<VERSION>)$";
    /// What stands between a title without a year and its release tags.
    EDITION_OR_LANGUAGE = r"(?ix)[\s(-]+( <VERSION> | proper | repack | rerip | internal | limited | imax | criterion | hybrid
        | multi | dual | dl | ml | dubbed | subbed | german | french | italian | spanish | english | russian | japanese | korean
        | hindi | polish | dutch | swedish | danish | norwegian | finnish | czech | hungarian | greek | turkish | hebrew | arabic
        | chinese | portuguese | ukrainian | deutsch | hd | vostfr | truefrench | vf[fiq]? | vof | ita | eng | rus )$";
    /// `[ www.example.org ] - `, and an IMDb number.
    SITE = r"(?i)^([\s\[]*www\.[a-z0-9-]+\.[a-z]{2,4}[\s\]]*-?\s*|tt\d{7,8}[\s._-]+)";
    /// `07 Boats`, `1. Boats`: the place of a film in its collection.
    LEADING_COUNT = r"^(0\d[\s._-]+|\d{1,2}(\.\s+|\s+-\s+))";
    ANY_YEAR = r"(19|20)\d\d";
    ACRONYM = r"(^|[\s._(-])((?:\pL\.){2,}(?:\pL\b)?|\p{Lu}\.\p{Lu}\b)";
    /// A full stop that ends more than an abbreviation, which keeps its own: `Vol. 2`.
    SENTENCE_END = r"(\pL{4}|[)\]])\.$";

    LONG_HASH = r"(?i)^([0-9a-f]{12,}|[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}|[a-z0-9]{20,})$";
    COUNTRY = r"(?i)\b(U\.?S\.?A|U\.?S|U\.?K|GB|AU|NZ|CA)\b|\(((?-i:\p{Lu}{2})|America|Australia|Canada|Denmark|France|Germany|India|Ireland|Israel|Italy|Japan|Korea|Netherlands|New Zealand|Norway|Spain|Sweden|Turkey)\)";
    /// `corals02e03`, `coral2x03`, and the folder `corals02`.
    GLUED_NUMBER = r"(?i)(\pL{3})(s\d{1,2}[\s._-]?e\d{1,3}|\d{1,2}x\d\d|s0\d$)($|[^\pL\d])";
    GLUED_PART = r"(?i)\b(part)(\d)";
    /// `2-03`, `2.03`
    SEASON_COUNT = r"^([1-9])[.-](\d\d)$";
    /// `Season 2 - Coral`, `S02 Coral`
    LEADING_SEASON = r"(?i)^(?:season[\s._]*\d{1,2}|s\d\d)[\s._-]+(\pL[^\[(]*)$";
    /// More episodes of the same file, and the version of an anime's: `S01E01-03`, `1x01-1x02`, `07v2`.
    MORE_NUMBERS = r"(?i)^(v\d\b|[)\]]|\s*[-–&+_]?\s*(\d{1,2}x|s\d{1,2}e|e)\d{1,3}\b|[-+]\d{1,3}\b)*";
    /// `S01E05 & E06`, `S01E05 - E06`: hunch knows them only without what is between.
    BOTH_NUMBERS = r"(?i)(s\d{1,4}e\d+)(?:\s*[&+_]\s*|\s+-\s+)(e\d+)";
    /// `[FOG] (2007)`, `[FOG] 2 (2009)`: a title in brackets, with nothing but a small number behind it.
    BRACKETED_TITLE = r"^\[([^\[\]]+)\](\s*[²³]?\s*[(\[](?:19|20)\d\d[)\]]|\s*[2-9]\s*[(\[](?:19|20)\d\d[)\]](?:\.\w+)?$)";
    LEADING_YEAR = r"^[(\[]?((?:19|20)\d\d)(?:[)\]][\s._-]*|\s+-\s+)(.*\pL.*)$";
    /// `Amber_Coast_t01`: a disc's title, as ripping programs number them.
    DISC_TITLE = r"(?i)(^|[\W_])t\d\d$";
    /// `Coral 2`, a season's folder or a film.
    TITLE_AND_DIGIT = r"^(.*\pL)(?:\s-\s|\s)([1-9])$";
    ALSO_KNOWN_AS = r"(?i)\s(?:aka|a\.\s?k\.\s?a\.?)\s";
    SCRIPT = r"([\p{Han}\p{Hiragana}\p{Katakana}々ー]+)|(\p{Latin}+)|(\p{Cyrillic}+)|(\p{Greek}+)|(\p{Hebrew}+)|(\p{Arabic}+)|(\p{Hangul}+)|(\pL)";
    BETWEEN_NAMES = r"\s+[-–—|]+\s+|\s*/\s*";
    /// The group in front of a cryptic name, as in `grp-crl`.
    GROUP_START = r"^[A-Za-z0-9]+-";
}

/// Whether a folder only sorts a library, perhaps by quality.
pub fn is_shelf(folder: &str) -> bool {
    SHELF.is_match(folder) || is_quality(folder) || SHELF.is_match(&without_quality(folder))
}

/// Whether a folder is named by nothing but a quality.
pub fn is_quality(folder: &str) -> bool {
    without_quality(folder).is_empty() && QUALITY.is_match(folder)
}

fn without_quality(folder: &str) -> String {
    let rest = QUALITY.replace_all(folder, "");
    rest.trim_matches(|c: char| !c.is_alphanumeric()).to_owned()
}

/// A name made of a checksum or a random id.
pub fn is_hash(stem: &str) -> bool {
    LONG_HASH.is_match(stem)
        && stem.contains(|c: char| c.is_ascii_digit())
        && stem.contains(char::is_alphabetic)
}
