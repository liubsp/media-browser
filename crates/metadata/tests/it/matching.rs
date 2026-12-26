//! What makes an entry the right one.

use std::time::Duration;

use media_browser_metadata::*;
use proptest::prelude::*;

use crate::world::{Known, World, film};

pub fn clues(titles: &[&str]) -> Clues {
    Clues {
        titles: titles.iter().map(|title| title.to_string()).collect(),
        year: None,
        kind: Kind::Film,
        running_time: None,
        episodes: Vec::new(),
        may_be_films: false,
        country: None,
        ids: Vec::new(),
        other: None,
        frame_rate: None,
    }
}

pub fn minutes(minutes: u64) -> Option<Duration> {
    Some(Duration::from_secs(minutes * 60))
}

pub async fn found(
    entries: impl IntoIterator<Item = Known>,
    clues: &Clues,
) -> Option<(String, u16)> {
    let found = find(&World::new(entries), clues).await.unwrap()?;
    Some((found.entry.title().to_owned(), found.entry.year().unwrap()))
}

pub fn is(title: &str, year: u16) -> Option<(String, u16)> {
    Some((title.to_owned(), year))
}

fn two_names() -> Vec<Known> {
    vec![
        film("The Silent Harbour", 1988, 104).original("Тихая гавань"),
        film("Silent Night", 1991, 90),
        film("Harbour Lights", 1988, 95),
    ]
}

#[tokio::test]
async fn a_name_holding_the_original_and_a_translated_title_leads_to_the_entry() {
    for name in [
        "Тихая гавань - The Silent Harbour",
        "The Silent Harbour - Тихая гавань",
        "Тихая гавань The Silent Harbour",
        "The Silent Harbour AKA Тихая гавань",
        "The Silent Harbour (Тихая гавань)",
        "Тихая гавань",
    ] {
        assert_eq!(
            found(two_names(), &clues(&[name])).await,
            is("The Silent Harbour", 1988),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_second_name_the_provider_does_not_know_does_no_harm_when_the_length_fits() {
    let clues = Clues {
        running_time: minutes(104),
        ..clues(&["Der stille Hafen AKA The Silent Harbour"])
    };
    assert_eq!(
        found(two_names(), &clues).await,
        is("The Silent Harbour", 1988)
    );
}

#[tokio::test]
async fn full_stops_part_the_words_of_a_name_that_also_holds_spaces() {
    for (name, title) in [
        ("Тихая гавань.The.Silent.Harbour", "The Silent Harbour"),
        ("Der stille Hafen.Тихая.гавань", "Тихая гавань"),
        ("The Secret of S.H.O.R.E.S", "The Secret of S.H.O.R.E.S."),
        ("Harbour Nights 4.5", "Harbour Nights 4.5"),
        ("Harbour Vol. 2", "Harbour Vol. 2"),
    ] {
        let clues = Clues {
            running_time: minutes(104),
            ..clues(&[name])
        };
        let found = found([film(title, 1988, 104)], &clues).await;
        assert_eq!(found, is(title, 1988), "{name}");
    }
}

#[tokio::test]
async fn names_leading_to_different_films_give_no_match() {
    let entries = [
        film("The Silent Harbour", 1988, 104),
        film("Harbour Lights", 1988, 95),
    ];
    let clues = clues(&["The Silent Harbour", "Harbour Lights"]);
    assert_eq!(found(entries, &clues).await, None);
}

#[tokio::test]
async fn an_embedded_advertisement_never_wins() {
    let entries = [
        film("The Silent Harbour", 1988, 104),
        film("Joe", 1970, 107),
    ];
    let clues = Clues {
        running_time: minutes(107),
        ..clues(&["The Silent Harbour", "Ripped by Joe"])
    };
    let found = found(entries, &clues).await;
    assert_ne!(found, is("Joe", 1970));
}

fn remakes() -> [Known; 2] {
    [
        film("The Long Road", 1974, 100),
        film("The Long Road", 2012, 124),
    ]
}

#[tokio::test]
async fn the_year_tells_a_film_from_its_remake() {
    for (year, right) in [
        (1974, Some(1974)),
        (2012, Some(2012)),
        (2011, Some(2012)),
        (1990, None),
    ] {
        let clues = Clues {
            year: Some(year),
            ..clues(&["The Long Road"])
        };
        let right = right.and_then(|year| is("The Long Road", year));
        assert_eq!(found(remakes(), &clues).await, right, "{year}");
    }
}

#[tokio::test]
async fn without_a_year_the_length_tells_a_film_from_its_remake() {
    for (length, right) in [(100, 1974), (98, 1974), (122, 2012), (124, 2012)] {
        let clues = Clues {
            running_time: minutes(length),
            ..clues(&["The Long Road"])
        };
        assert_eq!(
            found(remakes(), &clues).await,
            is("The Long Road", right),
            "{length} min"
        );
    }
}

#[tokio::test]
async fn nothing_is_taken_when_only_a_guess_would_choose() {
    assert_eq!(found(remakes(), &clues(&["The Long Road"])).await, None);
}

#[tokio::test]
async fn a_title_and_year_are_enough_for_a_faster_or_extended_version() {
    for length in [96, 100, 135] {
        let clues = Clues {
            year: Some(1974),
            running_time: minutes(length),
            ..clues(&["The Long Road"])
        };
        assert_eq!(
            found(remakes(), &clues).await,
            is("The Long Road", 1974),
            "{length} min"
        );
    }
}

#[tokio::test]
async fn the_episodes_present_tell_series_of_the_same_name_apart() {
    let entries = || {
        [
            film("Night Shift", 1995, 45).seasons(&[(1, 8)]),
            film("Night Shift", 2015, 45).seasons(&[(1, 10), (2, 10), (3, 10)]),
        ]
    };
    let clues = |episodes: &[(u16, u16)]| Clues {
        kind: Kind::Series,
        episodes: episodes.to_vec(),
        ..clues(&["Night Shift"])
    };
    assert_eq!(
        found(entries(), &clues(&[(3, 4), (3, 9)])).await,
        is("Night Shift", 2015)
    );
    assert_eq!(found(entries(), &clues(&[(1, 1)])).await, None);
}

#[tokio::test]
async fn a_found_series_brings_the_episodes_of_all_its_seasons() {
    let world = World::new([film("Night Shift", 2015, 45).seasons(&[(1, 10), (2, 6)])]);
    let clues = Clues {
        kind: Kind::Series,
        episodes: vec![(2, 1)],
        ..clues(&["Night Shift"])
    };
    let Some(Entry::Series(series)) = find(&world, &clues).await.unwrap().map(|found| found.entry)
    else {
        panic!("the series is found");
    };
    let episodes: Vec<_> = series
        .seasons
        .iter()
        .map(|season| season.episodes.len())
        .collect();
    assert_eq!(episodes, [10, 6]);
}

#[tokio::test]
async fn an_id_in_the_name_is_used_directly() {
    let world = World::new([
        film("Some Title", 1990, 90),
        film("Another Title", 1991, 91),
    ]);
    for id in ["xyz tt0000002", "xyz [TMDB-2]", "xyz {tmdbid=2}"] {
        let clues = Clues {
            ids: ExternalId::in_name(id),
            ..clues(&["xyz"])
        };
        let found = find(&world, &clues).await.unwrap().expect(id);
        assert_eq!(found.entry.id(), EntryId::Film(2), "{id}");
    }
    assert_eq!(world.searches(), 0);
}

#[tokio::test]
async fn a_score_tells_what_spoke_for_and_against_the_entry() {
    let world = World::new([film("The Long Road", 1974, 100)]);
    let clues = Clues {
        year: Some(1974),
        running_time: minutes(140),
        ..clues(&["The Long Road"])
    };
    let score = find(&world, &clues)
        .await
        .unwrap()
        .unwrap()
        .score
        .to_string();
    for part in ["The Long Road", "1974", "100 min", "140 min"] {
        assert!(score.contains(part), "{part} is missing in: {score}");
    }
}

proptest! {
    #[test]
    fn any_name_gives_few_distinct_searches(
        titles in prop::collection::vec(".{0,60}|([A-Za-z0-9]{1,9}[ ._()\\[\\]-]{1,2}){0,12}", 0..5),
        year in prop::option::of(any::<u16>()),
        kind in prop_oneof![Just(Kind::Film), Just(Kind::Series), Just(Kind::Unsure)],
    ) {
        let clues = Clues { titles, year, kind, ..clues(&[]) };
        let searches: Vec<Query> = searches(&clues).collect();
        prop_assert!(searches.len() <= MAX_SEARCHES);
        for (at, query) in searches.iter().enumerate() {
            prop_assert!(!query.title.trim().is_empty());
            prop_assert!(!searches[..at].contains(query), "{:?} is asked twice", query);
        }
    }
}

#[tokio::test]
async fn brackets_may_be_part_of_a_title() {
    for (name, title) in [
        ("(500) Nights of Harbour", "(500) Nights of Harbour"),
        (
            "(500).Nights.of.Harbour.(2009).1080p",
            "(500) Nights of Harbour",
        ),
        ("[REC]²", "[REC]²"),
    ] {
        let clues = Clues {
            year: Some(2009),
            running_time: minutes(95),
            ..clues(&[name])
        };
        assert_eq!(
            found([film(title, 2009, 95)], &clues).await,
            is(title, 2009),
            "{name}"
        );
    }
}
