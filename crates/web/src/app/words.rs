//! Numbers and names as a page says them.

use media_browser_api::{File, Item, Place, Track};
use time::format_description::well_known::Iso8601;
use time::{Date, OffsetDateTime};

/// `2 h 46 min`.
pub fn duration(seconds: u64) -> String {
    let minutes = (seconds + 30) / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{} min", minutes.max(1)),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

/// `14 March 2027` for `2027-03-14`.
pub fn date(date: &str) -> Option<String> {
    let date = Date::parse(date, &Iso8601::DATE).ok()?;
    Some(format!("{} {} {}", date.day(), date.month(), date.year()))
}

/// The same without this year.
pub fn date_to_come(date: &str) -> Option<String> {
    let whole = self::date(date)?;
    let this_year = format!(" {}", OffsetDateTime::now_utc().year());
    let without = whole.strip_suffix(&this_year).map(str::to_owned);
    Some(without.unwrap_or(whole))
}

/// `★ 7.8` for 78 tenths.
pub fn rating(tenths: u8) -> String {
    format!("★ {}.{}", tenths / 10, tenths % 10)
}

/// `Directed by Mia Holm · With Li Wei, Ivan Petrov`. `made` is what the first of them did.
pub fn people(made: &str, makers: &[String], actors: &[String]) -> Option<String> {
    let line = |what: &str, names: &[String]| {
        (!names.is_empty()).then(|| format!("{what} {}", names.join(", ")))
    };
    let lines = [line(made, makers), line("With", actors)];
    let lines: Vec<String> = lines.into_iter().flatten().collect();
    (!lines.is_empty()).then(|| lines.join(" · "))
}

/// `61.4 GiB`.
pub fn size(bytes: u64) -> String {
    let mut size = bytes as f64;
    let mut units = ["bytes", "KiB", "MiB", "GiB", "TiB"].into_iter();
    let mut unit = units.next().unwrap_or_default();
    for next in units {
        if size < 1000.0 {
            break;
        }
        size /= 1024.0;
        unit = next;
    }
    if unit == "bytes" || size >= 100.0 {
        format!("{size:.0} {unit}")
    } else {
        format!("{size:.1} {unit}")
    }
}

/// `1 film`, `1,200 films`.
pub fn count(number: usize, one: &str, many: &str) -> String {
    let digits = number.to_string();
    let mut grouped = String::new();
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{grouped} {}", if number == 1 { one } else { many })
}

pub fn season(number: u16) -> String {
    match number {
        0 => "Specials".to_owned(),
        number => format!("Season {number}"),
    }
}

/// `5`, or `5–6` where a file holds several.
pub fn numbers(episodes: &[u16]) -> String {
    match episodes {
        [] => String::new(),
        [only] => only.to_string(),
        [first, .., last] => format!("{first}–{last}"),
    }
}

/// `Episode 5`, `Episodes 5–6` or `Special 3`.
pub fn episode(place: &Place) -> String {
    let word = match (place.season, place.episodes.len()) {
        (0, 0 | 1) => "Special",
        (0, _) => "Specials",
        (_, 0 | 1) => "Episode",
        _ => "Episodes",
    };
    let number = numbers(&place.episodes);
    format!("{word} {number}").trim_end().to_owned()
}

/// `Season 2 · Episode 5`.
pub fn place(place: &Place) -> String {
    match place.season {
        0 => episode(place),
        number => format!("{} · {}", season(number), episode(place)),
    }
}

/// `5. The Lamp`, or `Episode 5` without a title.
pub fn titled(place: &Place, title: Option<&str>) -> String {
    match title {
        Some(title) if !place.episodes.is_empty() => {
            format!("{}. {title}", numbers(&place.episodes))
        }
        Some(title) => title.to_owned(),
        None => episode(place),
    }
}

pub fn file(item: &Item) -> &File {
    match item {
        Item::Film(film) => &film.file,
        Item::Episode(episode) => &episode.file,
        Item::Video(video) => &video.file,
    }
}

/// What a player shows.
pub fn player_title(item: &Item) -> String {
    match item {
        Item::Film(film) => film.title.clone(),
        Item::Video(video) => video.title.clone(),
        Item::Episode(episode) => {
            let place = &episode.place;
            let title = episode.title.as_deref().unwrap_or_default();
            let numbers: Vec<_> = place.episodes.iter().map(|n| format!("E{n:02}")).collect();
            let words = format!(
                "{} S{:02}{} {title}",
                place.series,
                place.season,
                numbers.concat()
            );
            words.trim_end().to_owned()
        }
    }
}

/// `3840 × 2160, HEVC, HDR10`.
pub fn picture(file: &File) -> Option<String> {
    let size = file.width.zip(file.height);
    let parts = [
        size.map(|(width, height)| format!("{width} × {height}")),
        file.video_codec.as_deref().map(codec),
        file.hdr.clone(),
    ];
    let parts: Vec<String> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn codec(name: &str) -> String {
    match name {
        "h264" => "H.264".to_owned(),
        "mpeg2video" => "MPEG-2".to_owned(),
        "mpeg4" => "MPEG-4".to_owned(),
        name => name.to_uppercase(),
    }
}

/// `English 7.1, Norwegian 5.1`; what sounds the same only once.
pub fn sound(tracks: &[Track]) -> Option<String> {
    listed(tracks.iter().map(|track| {
        let language = language(track);
        match track.channels {
            None => language,
            Some(1) => format!("{language} mono"),
            Some(2) => format!("{language} stereo"),
            Some(6) => format!("{language} 5.1"),
            Some(8) => format!("{language} 7.1"),
            Some(channels) => format!("{language} {channels} channels"),
        }
    }))
}

pub fn subtitles(tracks: &[Track]) -> Option<String> {
    listed(tracks.iter().map(language))
}

fn listed(names: impl Iterator<Item = String>) -> Option<String> {
    let mut different: Vec<String> = Vec::new();
    for name in names {
        if !different.contains(&name) {
            different.push(name);
        }
    }
    (!different.is_empty()).then(|| different.join(", "))
}

/// Its English name for a code of two or three letters.
fn language(track: &Track) -> String {
    let Some(code) = track.language.as_deref().filter(|code| *code != "und") else {
        return "Unknown language".to_owned();
    };
    let code = code.split('-').next().unwrap_or(code);
    let known = rust_iso639::from_code_2b(code)
        .or_else(|| rust_iso639::from_code_3(code))
        .or_else(|| rust_iso639::from_code_1(code));
    match known {
        // "Greek, Modern (1453–)"
        Some(known) => known
            .name
            .split([',', '(', ';'])
            .next()
            .unwrap_or(known.name)
            .trim()
            .to_owned(),
        None => code.to_owned(),
    }
}

/// Signs of these scripts are twice as wide.
pub fn is_long(title: &str) -> bool {
    let width = |sign: char| match u32::from(sign) {
        0x1100..=0x11FF | 0x2E80..=0xD7AF | 0xF900..=0xFAFF | 0xFF00..=0xFF60 => 2,
        0x20000..=0x3FFFF => 2,
        _ => 1,
    };
    title.chars().map(width).sum::<usize>() > 44
}
