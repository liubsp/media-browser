//! When an entry only seems to be the right one. A wrong entry is worse than none.

use media_browser_metadata::*;

use crate::matching::{clues, found, is, minutes};
use crate::world::{Known, World, film};

fn dated(title: &str, year: u16, length: u64) -> Clues {
    Clues {
        year: Some(year),
        running_time: minutes(length),
        ..clues(&[title])
    }
}

fn timed(title: &str, length: u64) -> Clues {
    Clues {
        running_time: minutes(length),
        ..clues(&[title])
    }
}

fn episodes(title: &str, length: u64, episodes: &[(u16, u16)]) -> Clues {
    Clues {
        kind: Kind::Series,
        episodes: episodes.to_vec(),
        ..timed(title, length)
    }
}

#[tokio::test]
async fn a_title_that_is_only_part_of_the_other_is_never_taken_for_its_year_and_length() {
    for (name, title) in [
        ("Holiday in Split", "Split"),
        ("Drive Angri", "Drive"),
        ("The Lost Orchard", "The Lost"),
        ("Nordic Night Concert", "Night Concert"),
        (
            "Winter Concert of the Northern Harbour Choir",
            "Harbour Choir",
        ),
        ("Split", "Holiday in Split"),
        ("Night Concert", "Nordic Night Concert"),
        ("The Long Road 2", "The Long Road"),
        ("The Long Road", "The Long Road 2"),
        ("It", "Inside Track"),
    ] {
        let found = found([film(title, 2015, 95)], &dated(name, 2015, 95)).await;
        assert_eq!(found, None, "{name:?} is not {title:?}");
    }
}

#[tokio::test]
async fn part_of_a_series_title_is_not_enough_either() {
    let entry = || film("Dark", 2022, 50).seasons(&[(1, 10), (2, 10), (3, 8)]);
    let clues = Clues {
        year: Some(2022),
        ..episodes("Dark Winds", 50, &[(3, 1), (3, 8)])
    };
    assert_eq!(found([entry()], &clues).await, None);
}

#[tokio::test]
async fn a_subtitle_left_out_or_a_series_of_films_put_before_the_title_is_explained() {
    for (name, title) in [
        ("The Long Road", "The Long Road: A Journey Home"),
        ("Harbour Stories - The Long Road", "The Long Road"),
    ] {
        let found = found([film(title, 2015, 95)], &dated(name, 2015, 95)).await;
        assert_eq!(found, is(title, 2015), "{name:?} is {title:?}");
    }
}

/// Of the same length, so that nothing but the title differs.
fn titled(title: &str, other: &str, year: u16, length: u64) -> Known {
    Known {
        also: vec![other.to_owned()],
        ..film(title, year, length)
    }
}

#[tokio::test]
async fn a_rival_known_by_another_title_is_looked_at_before_an_entry_is_taken() {
    let entries = [
        film("The Expert", 1981, 108),
        titled("Anton: The Expert", "The Expert", 1994, 111),
    ];
    assert_eq!(found(entries, &timed("The Expert", 110)).await, None);
}

#[tokio::test]
async fn the_ninth_of_nine_namesakes_is_found_by_its_length() {
    let lengths = [70, 75, 60, 99, 120, 130, 140, 150, 97];
    let entries = lengths
        .iter()
        .zip(1990..)
        .map(|(length, year)| film("The Long Road", year, *length));
    let found = found(entries, &timed("The Long Road", 97)).await;
    // 99 minutes fit nearly as well.
    assert_eq!(found, None);

    let entries = [70, 75, 60, 90, 120, 130, 140, 150, 97]
        .iter()
        .zip(1990..)
        .map(|(length, year)| film("The Long Road", year, *length));
    let found = crate::matching::found(entries, &timed("The Long Road", 97)).await;
    assert_eq!(found, is("The Long Road", 1998));
}

/// As many entries as a search gives share a word with the name, more than anybody would look at one by one.
#[tokio::test]
async fn nothing_is_taken_while_rivals_remain_that_nobody_looked_at() {
    struct Endless(World);
    impl Provider for Endless {
        async fn search(&self, query: &Query) -> Result<Vec<Candidate>, ProviderError> {
            let mut found = self.0.search(query).await?;
            let model = found[0].clone();
            found.extend((0..500).map(|n| Candidate {
                id: EntryId::Film(1000 + n),
                ..model.clone()
            }));
            Ok(found)
        }
        async fn by_imdb(&self, id: &str) -> Result<Option<EntryId>, ProviderError> {
            self.0.by_imdb(id).await
        }
        async fn film(&self, id: u64) -> Result<Option<Film>, ProviderError> {
            let film = self.0.film(1).await?.unwrap();
            let is_right = id == 1;
            Ok(Some(Film {
                id,
                running_time: minutes(if is_right { 95 } else { 60 }),
                ..film
            }))
        }
        async fn series(&self, id: u64) -> Result<Option<Series>, ProviderError> {
            self.0.series(id).await
        }
        async fn seasons(&self, id: u64, of: &[u16]) -> Result<Vec<Season>, ProviderError> {
            self.0.seasons(id, of).await
        }
        async fn picture(
            &self,
            id: &PictureId,
            used_as: PictureUse,
        ) -> Result<Option<Vec<u8>>, ProviderError> {
            self.0.picture(id, used_as).await
        }
    }
    let world = Endless(World::new([film("The Long Road", 2015, 95)]));
    let found = find(&world, &timed("The Long Road", 95)).await.unwrap();
    assert_eq!(found, None);
    let pages = world.0.asked().len() - world.0.searches();
    assert!(pages <= 60, "{pages} pages for one video");
}

#[tokio::test]
async fn of_two_films_of_one_name_neither_is_taken_unless_only_one_has_the_length() {
    for (length, right) in [
        (100, None),
        (104, Some(1988)),
        (108, None),
        (124, Some(2012)),
    ] {
        let entries = [
            film("The Long Road", 1974, 100),
            film("The Long Road", 1988, 104),
            film("The Long Road", 2012, 124),
        ];
        let right = right.and_then(|year| is("The Long Road", year));
        let found = found(entries, &timed("The Long Road", length)).await;
        assert_eq!(found, right, "{length} min");
    }
}

#[tokio::test]
async fn a_namesake_alone_is_not_taken_when_the_length_speaks_for_another() {
    // 96 minutes may be the film of 100 played faster, or another film of that name.
    let film_of_100 = || [film("The Long Road", 1974, 100)];
    assert_eq!(
        found(film_of_100(), &timed("The Long Road", 96)).await,
        None
    );
    // Half as long and twice as long are not the film, whatever the year says.
    for length in [50, 190] {
        let found = found(film_of_100(), &dated("The Long Road", 1974, length)).await;
        assert_eq!(found, None, "{length} min");
    }
    let half = dated("The Long Road CD1", 1974, 50);
    assert_eq!(found(film_of_100(), &half).await, is("The Long Road", 1974));
}

#[tokio::test]
async fn a_series_of_the_same_name_with_episodes_of_another_length_is_not_taken() {
    let entries = || [film("Night Shift", 2015, 43).seasons(&[(1, 13), (2, 13)])];
    for length in [29, 52, 58] {
        let found = found(entries(), &episodes("Night Shift", length, &[(1, 2)])).await;
        assert_eq!(found, None, "{length} min");
    }
    let found = found(entries(), &episodes("Night Shift", 44, &[(1, 2)])).await;
    assert_eq!(found, is("Night Shift", 2015));
}

/// A series whose length is told by its latest episode alone, as TMDB does for many.
fn told_by_last(minutes: u64) -> [Known; 1] {
    let series = film("Night Shift", 2015, minutes).seasons(&[(1, 13), (2, 13)]);
    [series.told_by_last()]
}

#[tokio::test]
async fn a_long_finale_speaks_against_no_series() {
    for last in [40, 52, 75, 130] {
        let clues = episodes("Night Shift", 50, &[(1, 1)]);
        let found = found(told_by_last(last), &clues).await;
        assert_eq!(found, is("Night Shift", 2015), "{last} min");
    }
}

#[tokio::test]
async fn a_namesake_whose_length_fits_is_looked_for_beside_a_long_finale() {
    let clues = Clues {
        year: Some(2003),
        ..episodes("Night Shift", 43, &[(1, 1)])
    };
    let mini = film("Night Shift", 2003, 90)
        .seasons(&[(1, 2)])
        .told_by_last();
    // No search for 2003 shows this one, which is as likely.
    let other = film("Night Shift", 2004, 43).seasons(&[(1, 13), (2, 20)]);
    assert_eq!(found([mini, other], &clues).await, None);
}

#[tokio::test]
async fn a_long_finale_tells_no_length_for_files_that_may_be_films() {
    for (last, right) in [(75, None), (52, is("Night Shift", 2015))] {
        let clues = Clues {
            year: Some(2015),
            may_be_films: true,
            ..episodes("Night Shift", 50, &[(1, 2)])
        };
        assert_eq!(found(told_by_last(last), &clues).await, right, "{last} min");
    }
}

#[tokio::test]
async fn an_id_that_contradicts_everything_else_is_passed_over() {
    let entries = || {
        [
            film("Some Cartoon", 1990, 90),
            film("Night Shift", 2010, 45).seasons(&[(1, 10)]),
        ]
    };
    for kind in [Kind::Unsure, Kind::Film] {
        let clues = Clues {
            kind,
            ids: ExternalId::in_name("Night Shift {tmdb-1}"),
            ..dated("Night Shift", 2010, 45)
        };
        let right = (kind == Kind::Unsure)
            .then(|| is("Night Shift", 2010))
            .flatten();
        assert_eq!(found(entries(), &clues).await, right, "{kind:?}");
    }
}

/// A name ending in a number: `Babylon 5` in its first season, or `Babylon` in its fifth.
fn babylon() -> Clues {
    Clues {
        other: Some(OtherReading {
            titles: vec!["Babylon".to_owned()],
            year: None,
            episodes: vec![(5, 1), (5, 2)],
        }),
        ..episodes("Babylon 5", 44, &[(1, 1), (1, 2)])
    }
}

#[tokio::test]
async fn a_number_at_the_end_is_part_of_the_title_or_the_season_whichever_leads_to_an_entry() {
    let with_number = || film("Babylon 5", 1994, 44).seasons(&[(1, 22), (2, 22)]);
    let short = || film("Babylon", 2014, 45).seasons(&[(1, 6)]);
    let long = || film("Babylon", 2001, 44).seasons(&[(1, 10), (2, 10), (3, 10), (4, 10), (5, 10)]);
    for (entries, right) in [
        (vec![with_number()], is("Babylon 5", 1994)),
        (vec![with_number(), short()], is("Babylon 5", 1994)),
        (vec![short(), long()], is("Babylon", 2001)),
        (vec![short()], None),
        (vec![with_number(), long()], None),
    ] {
        let titles: Vec<_> = entries
            .iter()
            .map(|entry| (entry.t.clone(), entry.y))
            .collect();
        assert_eq!(found(entries, &babylon()).await, right, "among {titles:?}");
    }
    // The caller learns which of the two it is, and with that the season.
    for (entry, is_other) in [(with_number(), false), (long(), true)] {
        let found = find(&World::new([entry]), &babylon()).await.unwrap();
        assert_eq!(found.unwrap().score.is_other_reading, is_other);
    }
}

#[tokio::test]
async fn a_year_at_the_end_is_part_of_the_title_or_the_year_whichever_leads_to_an_entry() {
    let clues = Clues {
        other: Some(OtherReading {
            titles: vec!["Space".to_owned()],
            year: Some(1999),
            episodes: vec![(1, 3)],
        }),
        ..episodes("Space 1999", 50, &[(1, 3)])
    };
    let with_number = || film("Space: 1999", 1975, 50).seasons(&[(1, 24), (2, 24)]);
    let without = || film("Space", 1999, 50).seasons(&[(1, 6)]);
    for (entries, right) in [
        (vec![with_number()], is("Space: 1999", 1975)),
        (vec![without()], is("Space", 1999)),
        (vec![with_number(), without()], None),
    ] {
        assert_eq!(found(entries, &clues).await, right);
    }
}

#[tokio::test]
async fn a_year_one_off_leads_on_to_the_film_whose_length_fits() {
    // The name has the year of the festival; that year another film of the name came out.
    let entries = || {
        [
            film("The Long Road", 2016, 126),
            film("The Long Road", 2017, 117),
        ]
    };
    let clues = dated("The Long Road", 2016, 117);
    assert_eq!(found(entries(), &clues).await, is("The Long Road", 2017));
    // Alone, the year speaks for it.
    let [of_the_year, _] = entries();
    let found = found([of_the_year], &clues).await;
    assert_eq!(found, is("The Long Road", 2016));
}

/// Without a year, at so many frames a second.
fn at_rate(title: &str, length: u64, rate: Option<f32>) -> Clues {
    Clues {
        frame_rate: rate,
        ..timed(title, length)
    }
}

#[tokio::test]
async fn at_25_frames_a_second_a_film_may_be_4_percent_shorter() {
    let entry = || [film("The Long Road", 1974, 125)];
    for (length, rate, right) in [
        (120, Some(25.0), is("The Long Road", 1974)),
        (125, Some(25.0), is("The Long Road", 1974)),
        (120, None, None),
        (120, Some(23.976), None),
        (120, Some(24.0), None),
        (120, Some(29.97), None),
        // Neither its length nor that.
        (112, Some(25.0), None),
        (131, Some(25.0), None),
    ] {
        let found = found(entry(), &at_rate("The Long Road", length, rate)).await;
        assert_eq!(found, right, "{length} min at {rate:?}");
    }
}

#[tokio::test]
async fn of_two_films_that_fit_at_either_speed_neither_is_taken() {
    let entries = || {
        [
            film("The Long Road", 1974, 120),
            film("The Long Road", 1988, 125),
        ]
    };
    let fast = at_rate("The Long Road", 120, Some(25.0));
    assert_eq!(found(entries(), &fast).await, None);
    // The year tells them apart.
    for year in [1974, 1988] {
        let clues = Clues {
            year: Some(year),
            ..fast.clone()
        };
        assert_eq!(found(entries(), &clues).await, is("The Long Road", year));
    }
}

#[tokio::test]
async fn a_small_word_makes_another_title_unless_it_is_an_article() {
    let far = dated("Fear", 2013, 97);
    assert_eq!(found([film("In Fear", 2013, 85)], &far).await, None);
    let found = found([film("The Fear", 2013, 85)], &far).await;
    assert_eq!(found, is("The Fear", 2013));
}

#[tokio::test]
async fn the_number_of_a_sequel_does_not_make_up_for_the_length_of_another_film() {
    let remake = || [film("Night Shift II", 2009, 105)];
    assert_eq!(found(remake(), &timed("Night Shift 2", 92)).await, None);
    // Only faster.
    let found = found(remake(), &timed("Night Shift 2", 101)).await;
    assert_eq!(found, is("Night Shift II", 2009));
}

#[tokio::test]
async fn of_two_ways_to_read_a_name_the_one_whose_episodes_do_not_exist_is_out() {
    let clues = Clues {
        other: Some(OtherReading {
            titles: vec!["Space".to_owned()],
            year: Some(1999),
            episodes: vec![(1, 1), (1, 20)],
        }),
        ..episodes("Space 1999", 50, &[(1, 1), (1, 20)])
    };
    let short = || film("Space", 1999, 50).seasons(&[(1, 6)]);
    let long = film("Space: 1999", 1975, 50).seasons(&[(1, 24), (2, 24)]);
    assert_eq!(found([short()], &clues).await, None);
    let found = found([short(), long], &clues).await;
    assert_eq!(found, is("Space: 1999", 1975));
}
