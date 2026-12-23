//! The patterns that decide what hunch's reading leaves open. The `regex` crate matches in linear time.

use std::sync::LazyLock;

use regex::Regex;

macro_rules! patterns {
    ($($(#[$doc:meta])* $name:ident = $pattern:expr;)*) => {
        $($(#[$doc])* pub static $name: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($pattern).expect("a valid pattern"));)*
    };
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
    /// A shelf for a year. A series may be named like an older one.
    YEAR_FOLDER = r"^20[012]\d$";
    BRACKETED_YEAR = r"[(\[](19|20)\d\d[)\]]";
    /// A number that says it is an episode's: `S01E02`, `1x02`, `Episode 2`, `第02話`, `2 серия`.
    NUMBERED = r"(?ix) (?:^|[^\pL\pN]) (?:
        s\d{1,4} [\s._-]* ep? \d+ (?: [\s._-]* s?\d* e\d+ )*
        | \d{1,2}x\d{2,3} (?: x\d{2,3} )* \b
        | (?: e | ep | episode | episodio | épisode | folge | afsnit | avsnitt | aflevering | odcinek | серия | эпизод )
          [\s._]* \d+ \b
        | \d+ [\s._]* серия
        | 第 \d+ [話话集回]
        ) | 第 \d+ [話话集回]";
    EPISODE_WORD = r"(?i)^[^\pL\pN]*e\pL*[\s._]*\d+$";
    /// A word and one digit; `Episode 04` is written so for an episode alone.
    SINGLE_EPISODE_WORD = r"(?i)^[^\pL\pN]*ep\pL*[\s._]*[1-9]$";
    SHORT_SEASON = r"(?i)\bs\d{1,2}\b";
    /// Seven and a half: a recap between two episodes.
    HALF_NUMBER = r"(^|\s-\s)\d{1,4}\.\d\b";
    /// `- 07`, as nobody writes a number inside a film's title.
    DASH_COUNT = r"[\s_]-[\s_]0\d";
    STARTS_WITH_YEAR = r"^((?:19|20)\d\d)[\s._]+\pL";
    /// `05`, `05 - The Storm`, `05. The Storm`, `05-06 - The Storm`.
    COUNTED = r"^(?P<first>\d{1,4})(?:(?:-|\s*[&+]\s*)(?P<last>\d{1,3}))?(?:\s*-\s+|\.\s*|[\s_]+|-|$)(?P<rest>.*)$";
    /// What may follow a series' title in a season's folder for the number to count.
    COUNT_ALONE = r"^\d{2,4}(-\d{2,4})?(\s-\s.*)?$";
    PADDED_COUNT = r"^0\d[\s._-]+";
    STARTS_WITH_COUNT = r"^(0\d|\d{2,3}\s-\s)";
    /// `Lecture 01`: one of several files, not a film.
    HOLDS_COUNT = r"\s0\d+\b";
    PART = r"(?i)\bpart\s+\w+$";
    /// A title can't end so: hunch took what follows for something else.
    DANGLING_END = r"(?i)(^|\s)(or|and|of|the|a|an|&)$";
    /// `3D Sailing`: hunch takes the word for a release tag.
    STARTS_WITH_TAG = r"(?i)^(3d|4k|8k|hd|uhd|hdr|dvd|vhs|tv)\s+\pL";

    SAMPLES_FOLDER = r"(?i)^(samples?|trailers?)$";
    /// Folders that can hold nothing but bonus material.
    BONUS_FOLDER = r"(?ix)^( bonus[\s._-]?(features?|material|disc|dvd) | special[\s._-]features? | featurettes?
        | behind[\s._-]?the[\s._-]?scenes | deleted[\s._-]?scenes? | making[\s._-]of | backdrops )$";
    /// Folders that hold bonus material beside a film, and something else on a shelf.
    EXTRAS_FOLDER = r"(?i)^(extras?|bonus|interviews?|shorts?|scenes?|clips?|others?)$";
    SHORTS_FOLDER = r"(?i)^(shorts?|scenes?|clips?|others?)$";

    SAMPLE_START = r"(?i)^sample(-.*)?$";
    /// `Film-trailer`, `Film-behindthescenes2`: how media servers want bonus files named.
    TIGHT_MARK = r"(?x)^(?P<rest>.+)-(?P<word> (?i:sample|trailer) | teaser | featurette | interview | scene | short
        | clip | deleted | other | extra | bts | behindthescenes )\d*$";
    MARK = r"(?ix)^ (?: (?P<rest>.*?[^\s._(\[-]) (?P<separator>[\s._(\[-]+) )?
        (?P<word> sample | (?:trailer|teaser|featurette|interview|extra|blooper|outtake)s? | bonus | promo | bts | making[\s._-]of
            | behind[\s._-]the[\s._-]scenes | deleted[\s._-]scenes? | gag[\s._-]reel )
        [\s._\#-]* \d{0,2} [)\]]? $";
    /// The words that by themselves name no film.
    CLEAR_MARK = r"(?i)^(sample|trailers?|teasers?|featurettes?|deleted.*|gag.*|bloopers?|outtakes?)$";
    MARK_START = r"(?i)^(trailer|teaser|featurette|bonus)(?P<separator>[\s._-]+)(?P<rest>.+)$";
    ANY_MARK = r"(?ix)(?:^|[^\pL\pN]) ( (sample|trailer|teaser|featurette|interview|blooper|outtake|extra)s? | bonus | promo
        | bts | commentary | alternate[\s._-]ending | deleted[\s._-]scenes? | gag[\s._-]reel ) (?:$|[^\pL\pN])";
    /// The end of a release name: a tag, a year, an episode's number, a closing bracket or a group.
    RELEASE_END = r"(?ix)( \d{3,4}[pi] | [xh][.\s]?26[45] | hevc | bluray | web | web-?dl | webrip | hdtv | (19|20)\d\d
        | e\d+ | [)\]] | -[a-z0-9]+ )$";
    YEAR_OR_TAG_END = r"(?i)(\d{3,4}[pi]|(19|20)\d\d|[)\]])$";
    PHRASE_END = r"(?i)\b(official|teaser)$";
    MAKING_OF = r"(?i)\bmaking[\s-]of\b";
    BONUS_START = r"(?i)^(behind the scenes|deleted scenes?|gag reel|bloopers|outtakes)\b";
    /// Adverts left in downloads.
    ADVERT = r"(?i)^(www\.[a-z0-9-]+\.[a-z]{2,4}|(rarbg|yts|yify|etrg|ettv|eztv|1337x|ganool|torrentgalaxy|tgx)(\.[a-z]{2,3})?)$";
    /// The group behind a release name: capitals, with at least one letter.
    RELEASE_GROUP = r"-([A-Z0-9]*[A-Z][A-Z0-9]*)$";

    DISC_STRUCTURE = r"(?i)^(VIDEO_TS|BDMV)$";
    DISC_FOLDER = r"(?i)^(cd|dis[ck]|dvd|part)[\s._-]*\d{1,2}$";
    COLLECTION = r"(?i)\b(collection|trilogy|quadrilogy|anthology|saga|box\s?set|filmography|films|movies)\b";
    /// Folders that sort a library and name no series.
    SHELF = r"(?ix)^( tv([\s._-]?(shows?|series|serien))? | shows? | series | serien | anime | films? | filme | movies?
        | videos? | downloads? | media | kids | documentar(y|ies) | сериалы | фильмы | мультфильмы )$";
    /// One of several folders of the same work.
    PIECE_FOLDER = r"(?i)^((book|volume|vol|part|module|chapter|cd|dis[ck]|dvd)[\s._-]*)?\d+$";

    /// What cameras, phones and screen recorders call their files.
    CAMERA = r"(?ix)^( (img|vid|mvi|mov|dsc[nf]?|pxl|dji|gopr|g[hxp]\d\d|p\d{3})[\s_-]?\d{3,}
        | \d{8}[\s_-]\d{4,6} | \d{4}-\d\d-\d\d[\s_-]+\d\d[._-]\d\d
        | (whatsapp\ video|screen[\s_-]?recording).*\d )";
    /// Names a program or a hurried hand gives, which say nothing about the film.
    GENERIC = r"(?i)^(video|movie|film|main|feature|untitled|clip|track|title|part|cd|dis[ck])([\s._-]*t?\d{1,3})?$";
    NOTHING_SAID = r"(?i)^(video|movie|film|main|feature|untitled|clip|track|title)$";
    TAG = r"(?i)[\s._(\[-]+(\d{3,4}[pi]|[48]k|uhd|blu-?ray|bd|bdrip|brrip|web(?:[\s._-]+(?:[xh]\.?26[45]|hevc|\d{3,4}p)|$)|web-?dl|web-?rip|hdtv|dvd|dvdrip|remux|[xh]\.?26[45]|hevc)\b";
    TAG_GROUP = r"\[(?:[^\[\]]*[^\d\[\]][^\[\]]*)?\]|\{[^{}]*\}";

    LONG_HASH = r"(?i)^([0-9a-f]{12,}|[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}|[a-z0-9]{20,})$";
    COUNTRY = r"(?i)\b(U\.?S\.?A|U\.?S|U\.?K|GB|AU|NZ|CA)\b|\(((?-i:\p{Lu}{2})|America|Australia|Canada|Denmark|France|Germany|India|Ireland|Israel|Italy|Japan|Korea|Netherlands|New Zealand|Norway|Spain|Sweden|Turkey)\)";
    /// `[2x05]`: hunch takes a number in brackets for the end of the series' name.
    BRACKETED_NUMBER = r"(?i)\[(\d{1,2}x\d{2,3}|s\d{1,2}e\d{1,3})\]";
    /// `S01E05 & E06`, `S01E05 - E06`: hunch knows them only without what is between.
    BOTH_NUMBERS = r"(?i)(s\d{1,4}e\d+)\s*[&+_]\s*(e\d+)";
    NUMBER_RANGE = r"(?i)(s\d{1,4}e\d+)\s+-\s+(e\d+)";
    /// `[FOG] (2007)`, `[FOG] 2 (2009)`: a title in brackets, with nothing but a small number behind it.
    BRACKETED_TITLE = r"^\[([^\[\]]+)\](\s*[²³]?\s*[(\[](?:19|20)\d\d[)\]]|\s*[2-9]\s*[(\[](?:19|20)\d\d[)\]](?:\.\w+)?$)";
    LEADING_YEAR = r"^(?:[(\[]((?:19|20)\d\d)[)\]])[\s._-]*(\S.*)$";
    /// Season folders hunch doesn't know. "Series 2" is one only by itself.
    SEASON_FOLDER = r"(?i)^(?:сезон\s*(?P<n>\d+)|series\s*(?P<m>\d{1,2})$)";
    EAST_ASIAN_SEASON = r"第(\d+)[期季]";
    COMPLETE_SERIES = r"(?i)[\s(-]+(the\s)?complete(\sseries)?\)?$";
    /// The word hunch cuts out of titles; see `name::read`.
    SAMPLE_WORD = r"(?i)\b(sam)p(le)\b";
    MASKED_SAMPLE = r"(?i)\b(sam)q(le)\b";
    ALSO_KNOWN_AS = r"(?i)\s(?:aka|a\.\s?k\.\s?a\.?)\s";
    BETWEEN_NAMES = r"\s+[-–—|]+\s+|\s*/\s*";
    BRACKET_EDGE = r"([^\s\[\]])\[";
    BRACKET_END = r"\]([^\s\[\].-])";
}

/// Whether a folder only sorts a library.
pub fn is_shelf(folder: &str) -> bool {
    SHELF.is_match(folder)
}

/// A name made of a checksum or a random id.
pub fn is_hash(stem: &str) -> bool {
    LONG_HASH.is_match(stem)
        && stem.contains(|c: char| c.is_ascii_digit())
        && stem.contains(char::is_alphabetic)
}
