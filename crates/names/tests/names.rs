//! What each name in `names.ron` is read as, and that no path at all breaks the reading.

use std::path::Path;
use std::time::{Duration, Instant};

use media_browser_names::{
    Recognised, is_bonus_folder, is_piece_folder, is_release_of, is_series_folder, other_reading,
    recognise, title_variants,
};
use proptest::prelude::*;
use serde::Deserialize;
use unicode_normalization::UnicodeNormalization;

#[derive(Deserialize)]
enum Expected {
    Film(String, Option<u16>),
    Episode(String, Option<u16>, u16, Vec<u16>, Option<String>),
    Extra,
    Unknown(String),
}

impl From<Expected> for Recognised {
    fn from(expected: Expected) -> Self {
        match expected {
            Expected::Film(title, year) => Self::Film { title, year },
            Expected::Episode(series, year, season, episodes, title) => Self::Episode {
                series,
                year,
                season,
                episodes,
                title,
            },
            Expected::Extra => Self::Extra,
            Expected::Unknown(title) => Self::Unknown { title },
        }
    }
}

#[test]
fn names_are_read_as_people_read_them() {
    let table: Vec<(String, Expected)> = ron::from_str(include_str!("names.ron")).unwrap();
    let count = table.len();
    let wrong: Vec<String> = table
        .into_iter()
        .filter_map(|(path, expected)| {
            let expected = Recognised::from(expected);
            let read = recognise(Path::new(&path));
            (read != expected)
                .then(|| format!("{path}\n     read {read:?}\n expected {expected:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} of {count} names read wrongly:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Where a number may count something or belong to the title, the lookup is to try both.
#[test]
fn a_number_that_can_be_read_in_two_ways_gives_a_second_reading() {
    let film = |title: &str| Some(Expected::Film(title.to_owned(), None));
    let episode = |series: &str, season, episode| {
        let episodes = vec![episode];
        Some(Expected::Episode(
            series.to_owned(),
            None,
            season,
            episodes,
            None,
        ))
    };
    for (path, expected) in [
        ("Space 1999.mkv", film("Space 1999")),
        ("Wonder.Woman.1984.1080p.mkv", film("Wonder Woman 1984")),
        ("Space (1999).mkv", None),
        ("Wonder.Woman.1984.2020.mkv", film("Wonder Woman 1984 2020")),
        ("Harbour.mkv", None),
        ("Scam 1992/Scam 1992 S01E03.mkv", episode("Scam 1992", 1, 3)),
        ("Scam 1992/Season 2/03.mkv", episode("Scam 1992", 2, 3)),
        ("Scam (1992)/Scam S01E03.mkv", None),
        ("Babylon 5/05.mkv", episode("Babylon 5", 1, 5)),
        ("Babylon/Babylon 5/05.mkv", None),
        ("Babylon Season 5/05.mkv", None),
        ("Babylon 5/Babylon 5 S01E05.mkv", None),
        ("Rocky/Rocky 2.mkv", film("Rocky 2")),
        ("Rocky/02 - Rocky II.mkv", film("Rocky II")),
        ("Rocky/Rocky 02.mkv", None),
        ("Rocky/02.mkv", None),
        ("Rocky/Rocky E2.mkv", None),
        ("Rocky/Season 1/Rocky 2.mkv", None),
    ] {
        let path = Path::new(path);
        let other = other_reading(path, &recognise(path));
        assert_eq!(other, expected.map(Recognised::from), "{path:?}");
    }
}

/// Pieces that mean something in a name, so that random paths reach deeper than noise does.
fn piece() -> impl Strategy<Value = String> {
    prop_oneof![
        prop::sample::select(vec![
            "S01E02",
            "s1e",
            "1x02",
            "E05",
            "-E9999",
            "S70000E70000",
            "Season 2",
            "Specials",
            "Сезон 3",
            "2019",
            "(2019)",
            "(",
            ")",
            "[",
            "]",
            "【",
            "】",
            "{",
            "1080p",
            "x264",
            "WEB-DL",
            "sample",
            "Sample",
            "-trailer",
            "Extras",
            "CD1",
            "VIDEO_TS",
            "07",
            "300",
            "第07話",
            "US",
            "The",
            "Harbour",
            "END",
            "IMG_2041",
            " - ",
            ".",
            "_",
            "-",
            " ",
            "/",
            "\\",
            "&",
            "E06",
            "İ",
            "ß",
            "é",
            "🚢",
            "\u{0}",
            "\n",
            "a81f0c97fc4457cf",
        ])
        .prop_map(String::from),
        any::<String>(),
    ]
}

/// Titles made of ordinary words and of words that also mark bonus material and releases.
fn title() -> impl Strategy<Value = String> {
    let words = vec![
        "Amber",
        "Harbour",
        "The",
        "and",
        "Me",
        "Net",
        "Interview",
        "Trailer",
        "Sample",
        "Extras",
        "Bonus",
        "Making",
        "Part",
        "Scenes",
        "Final",
        "Special",
        "Web",
        "Us",
        "2",
        "300",
        "1917",
    ];
    prop::collection::vec(prop::sample::select(words), 1..5).prop_map(|words| words.join(" "))
}

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 500, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_path_is_read(pieces in prop::collection::vec(piece(), 1..12)) {
        let path = pieces.concat() + ".mkv";
        let title = match recognise(Path::new(&path)) {
            Recognised::Film { title, .. } | Recognised::Unknown { title } => {
                let known: String = path.nfc().collect::<String>().to_lowercase();
                for word in words(&title) {
                    prop_assert!(known.contains(&*word), "{word:?} of {title:?} isn't in {path:?}");
                }
                title
            }
            Recognised::Episode { series, episodes, .. } => {
                prop_assert!(!episodes.is_empty(), "an episode without a number for {path:?}");
                series
            }
            Recognised::Extra => return Ok(()),
        };
        prop_assert!(!title.trim().is_empty(), "nothing to show for {path:?}");
    }

    #[test]
    fn variants_start_with_the_title(pieces in prop::collection::vec(prop_oneof![
        prop::sample::select(vec![" ", " aka ", " - ", "/", "(", ")", "[", "Harbour", "Гавань", "港", "항구", "2", "2001"])
            .prop_map(String::from),
        any::<String>(),
    ], 0..12)) {
        let title = pieces.concat();
        let variants = title_variants(&title);
        prop_assert_eq!(variants.first().map_or("", String::as_str), title.trim());
        for (at, name) in variants.iter().enumerate() {
            prop_assert!(!name.trim().is_empty() && title.contains(name), "{name:?}");
            prop_assert!(!variants[..at].contains(name), "{name:?} twice");
        }
    }

    #[test]
    fn a_file_named_like_its_folders_film_is_that_film(title in title(), tags in prop::bool::ANY) {
        let file = if tags {
            format!("{}.2001.1080p.BluRay.x264-GRP", title.replace(' ', "."))
        } else {
            title.clone()
        };
        let read = recognise(Path::new(&format!("{title} (2001)/{file}.mkv")));
        prop_assert_eq!(read, Recognised::Film { title, year: Some(2001) });
    }

    #[test]
    fn a_sample_or_trailer_beside_a_film_is_never_the_film(
        title in title(),
        mark in prop::sample::select(vec!["-sample", ".sample", "_sample", " Sample", "-trailer", " Trailer 2"]),
        tags in prop::bool::ANY,
    ) {
        let tags = if tags { ".2001.1080p.x264-GRP" } else { "" };
        let path = format!("{title} (2001)/{title}{tags}{mark}.mkv");
        let read = recognise(Path::new(&path));
        prop_assert!(matches!(read, Recognised::Extra | Recognised::Unknown { .. }), "{path} is read as {read:?}");
    }

    #[test]
    fn a_trailer_marked_behind_the_year_is_never_the_film(
        title in title(),
        mark in prop::sample::select(vec!["Trailer", "trailer 2", "Teaser", "Bande-annonce", "Трейлер", "Featurette"]),
        behind in prop::sample::select(vec!["", " HD", " German", " Deutsch 1080p", " - The Coast"]),
        beside in prop::bool::ANY,
    ) {
        let folder = if beside { format!("{title} (2001)/") } else { String::new() };
        let path = format!("{folder}{title} (2001) {mark}{behind}.mkv");
        let read = recognise(Path::new(&path));
        prop_assert!(matches!(read, Recognised::Extra | Recognised::Unknown { .. }), "{path} is read as {read:?}");
    }
}

#[test]
fn both_names_of_a_title_are_suggested() {
    for (title, names) in [
        ("The Quiet Harbour", &[][..]),
        ("El puerto Quiet Harbour", &[]),
        ("Hafen AKA Harbour", &["Hafen", "Harbour"]),
        ("Hafen a.k.a. Harbour", &["Hafen", "Harbour"]),
        ("Гавань (The Harbour)", &["Гавань", "The Harbour"]),
        ("Гавань / Harbour", &["Гавань", "Harbour"]),
        ("Der Hafen - The Harbour", &["Der Hafen", "The Harbour"]),
        ("Гавань 2 Harbour 2", &["Гавань 2", "Harbour 2"]),
        ("静かな港Quiet Harbour", &["静かな港", "Quiet Harbour"]),
        (
            "고요한 항구 Quiet Harbour",
            &["고요한 항구", "Quiet Harbour"],
        ),
        ("Λιμάνι Harbour", &["Λιμάνι", "Harbour"]),
        (
            "Гавань - The Quiet Harbour (Der Hafen)",
            &["Гавань", "The Quiet Harbour", "Der Hafen"],
        ),
        ("Harbour (2001)", &["Harbour"]),
        ("Spider-Tide", &[]),
        ("1917", &[]),
    ] {
        let variants = title_variants(title);
        assert_eq!(variants[0], title);
        for name in names {
            assert!(
                variants.iter().any(|known| known == name),
                "{name} isn't in {variants:?}"
            );
        }
        assert_eq!(names.is_empty(), variants.len() == 1, "{variants:?}");
    }
    assert!(title_variants("  ").is_empty());
}

#[test]
fn a_folder_around_a_season_is_the_series_own_only_if_nothing_speaks_against_it() {
    for (folder, inner) in [
        ("Coral", "Season 1"),
        ("Coral (2017)", "Staffel 2"),
        ("Coral", "Coral.S01.1080p.WEB"),
        ("Season 1", "Coral.S01E02.1080p"),
        ("Коралл", "Сезон 1"),
    ] {
        assert!(is_series_folder(folder, inner), "{folder}/{inner}");
    }
    for (folder, inner) in [
        ("Serien", "Season 1"),
        ("Holidays", "Coral S01"),
        ("Coral", "Bonus"),
        ("Coral", "Harbour (2019)"),
        ("Holidays", "Coral.S01E02.1080p"),
        ("Coral", "2017"),
        ("Coral", "2"),
    ] {
        assert!(!is_series_folder(folder, inner), "{folder}/{inner}");
    }
    for name in [
        "Sample",
        "Extras",
        "Trailers",
        "Featurettes",
        "Behind the Scenes",
    ] {
        assert!(is_bonus_folder(name), "{name}");
    }
    for name in ["Photos", "Season 1", "Coral", "Documents"] {
        assert!(!is_bonus_folder(name), "{name}");
    }
}

#[test]
fn a_release_is_named_by_a_title_with_a_quality_or_a_season() {
    for (folder, stem) in [
        ("Coral.2019.1080p.WEB-GROUP", "Coral.2019.1080p.WEB-GROUP"),
        ("Coral 1080p", "coral.1080p"),
        ("Coral.S01.1080p.WEB-GROUP", "Coral.S01E02.Low.Tide.1080p"),
        ("Coral 2019 1080p", "Coral S01E02"),
        ("Coral S01", "Coral S01E02"),
        ("Coral.S01E02-GROUP", "Coral.S01E02-GROUP"),
        ("Coral [1080p] [BluRay]", "Coral.1080p.BluRay"),
    ] {
        assert!(is_release_of(folder, stem), "{folder}/{stem}");
    }
    for (folder, stem) in [
        ("Coral", "Coral"),
        ("Coral (2019)", "Coral (2019)"),
        ("Coral 2019", "Coral 2019"),
        ("Coral-GROUP", "Coral-GROUP"),
        ("Coral CD1", "Coral CD1"),
        ("Coral DVD", "Coral DVD"),
        ("Coral Season 3", "Coral"),
        ("Coral Season 3", "Coral Season 3 Finale"),
        ("Coral S10", "Coral"),
        ("Coral S10", "Coral S10"),
        ("Season 1", "Coral S01E02"),
        ("Coral 1080p", "Harbour 1080p"),
        ("Coral 1080p", "01"),
        ("Coral 1080p", "The tram"),
        ("Films 2019", "Films"),
        ("2019", "2019"),
    ] {
        assert!(!is_release_of(folder, stem), "{folder}/{stem}");
    }
}

#[test]
fn a_disc_a_season_or_a_number_is_a_piece() {
    for name in ["CD1", "Disc 2", "1080p", "Season 1", "S02", "3", "2019"] {
        assert!(is_piece_folder(name), "{name}");
    }
    for name in ["Coral", "Coral S01", "Coral (2019)", "Photos"] {
        assert!(!is_piece_folder(name), "{name}");
    }
}

#[test]
fn the_longest_paths_are_read_quickly() {
    // The longest path Linux opens holds 4096 bytes.
    for piece in [
        "a",
        "1",
        ".",
        "[",
        "(2019)",
        "S01E02",
        "1x02",
        "- 07 ",
        "Season 2/",
        "sample-",
        "港",
        "E01-",
    ] {
        let path = piece.repeat(4096 / piece.len());
        let start = Instant::now();
        other_reading(Path::new(&path), &recognise(Path::new(&path)));
        let took = start.elapsed();
        assert!(
            took < Duration::from_secs(2),
            "{piece:?} repeated took {took:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_name_that_is_not_text_is_still_shown() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let read = recognise(Path::new(OsStr::from_bytes(
        b"The Quiet H\xe4rbour (2019).mkv",
    )));
    assert_eq!(
        read,
        Recognised::Film {
            title: "The Quiet H\u{fffd}rbour".into(),
            year: Some(2019)
        }
    );
}
