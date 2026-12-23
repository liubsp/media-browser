//! What each name in `names.ron` is read as, and that no path at all breaks the reading.

use std::path::Path;
use std::time::{Duration, Instant};

use media_browser_names::{Recognised, recognise};
use proptest::prelude::*;
use serde::Deserialize;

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

/// The title the reading would show, if it shows one.
fn shown(read: &Recognised) -> Option<&str> {
    match read {
        Recognised::Film { title, .. } | Recognised::Unknown { title } => Some(title),
        Recognised::Episode { series, .. } => Some(series),
        Recognised::Extra => None,
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 2000, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn any_path_is_read(pieces in prop::collection::vec(piece(), 1..12)) {
        let path = pieces.concat() + ".mkv";
        let read = recognise(Path::new(&path));
        if let Some(title) = shown(&read) {
            prop_assert!(!title.trim().is_empty(), "nothing to show for {path:?}");
        }
        if let Recognised::Episode { episodes, .. } = &read {
            prop_assert!(!episodes.is_empty(), "an episode without a number for {path:?}");
        }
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
        recognise(Path::new(&path));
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
