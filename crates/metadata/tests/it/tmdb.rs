//! The TMDB client: what it asks, how it reads the answers, and what it makes of failures.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use media_browser_metadata::*;
use serde_json::{Value, json};

use crate::stub::{Reply, Stub};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJub2JvZHkifQ.c2lnbmF0dXJlLW9mLW5vYm9keQ";

fn tmdb(stub: &Stub) -> Tmdb {
    Tmdb::new(KEY, "en", &format!("{}/3", stub.address)).unwrap()
}

const JPEG: &[u8] = b"\xff\xd8\xff a picture";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n another";

fn configuration(address: &str) -> Value {
    json!({ "images": {
        "base_url": "http://unused.invalid/", "secure_base_url": format!("{address}/t/p/"),
        "poster_sizes": ["w92", "w154", "w185", "w342", "w500", "w780", "original"],
        "backdrop_sizes": ["w300", "w780", "w1280", "original"],
        "still_sizes": ["w92", "w185", "w300", "original"],
    } })
}

fn answer(body: Value) -> impl Fn(&str) -> Option<Reply> + Send + Sync + 'static {
    move |_| Some(Reply::json(&body))
}

fn query(title: &str, year: Option<u16>, kind: EntryKind) -> Query {
    Query {
        title: title.to_owned(),
        year,
        kind,
    }
}

#[tokio::test]
async fn a_search_asks_for_title_year_and_language() {
    let stub = Stub::new(answer(json!({
        "page": 1, "total_pages": 1, "total_results": 2,
        "results": [
            { "id": 11, "title": "The Silent Harbour", "original_title": "Тихая гавань", "release_date": "1988-05-01",
              "vote_count": 321, "popularity": 4.5, "poster_path": null, "adult": false },
            { "id": 12, "title": "Harbour", "original_title": "Harbour", "release_date": "", "vote_count": 0 },
        ],
    })))
    .await;
    let found = tmdb(&stub)
        .search(&query("Тихая & гавань?", Some(1988), EntryKind::Film))
        .await
        .unwrap();

    assert_eq!(found.len(), 2);
    assert_eq!(found[0].id, EntryId::Film(11));
    assert_eq!(
        (found[0].title.as_str(), found[0].original_title.as_str()),
        ("The Silent Harbour", "Тихая гавань")
    );
    assert_eq!(found[0].year, Some(1988));
    assert_eq!(found[1].year, None);

    let asked = &stub.take_asked()[0].path;
    assert!(asked.starts_with("/3/search/movie?"), "{asked}");
    assert!(
        asked.contains("language=en") && asked.contains("year=1988"),
        "{asked}"
    );
    assert!(
        asked.contains("query=%D0%A2%D0%B8%D1%85%D0%B0%D1%8F+%26+") && asked.contains("%3F"),
        "{asked}"
    );
}

#[tokio::test]
async fn a_series_is_found_by_its_own_fields() {
    let stub = Stub::new(answer(json!({ "results": [
        { "id": 7, "name": "Night Shift", "original_name": "Nachtdienst", "first_air_date": "2015-09-01",
          "origin_country": ["DE"], "vote_count": 50 },
    ] })))
    .await;
    let found = tmdb(&stub)
        .search(&query("Night Shift", None, EntryKind::Series))
        .await
        .unwrap();
    assert_eq!(found[0].id, EntryId::Series(7));
    assert_eq!(
        (found[0].original_title.as_str(), found[0].year),
        ("Nachtdienst", Some(2015))
    );
    assert_eq!(found[0].countries, ["DE"]);
    assert!(stub.take_asked()[0].path.starts_with("/3/search/tv?"));
}

#[tokio::test]
async fn a_film_comes_with_all_that_is_told_of_it_in_one_request() {
    let stub = Stub::new(answer(json!({
        "id": 11, "imdb_id": "tt0099999", "title": "The Silent Harbour", "original_title": "Тихая гавань",
        "release_date": "1988-05-01", "runtime": 104, "overview": "", "vote_count": 321,
        "vote_average": 7.849,
        "credits": {
            "cast": [
                { "name": "Second", "order": 1 }, { "name": "First", "order": 0 }, { "name": "Third", "order": 2 },
                { "name": "Fourth", "order": 3 }, { "name": "Fifth", "order": 4 },
            ],
            "crew": [
                { "name": "Writer", "job": "Screenplay" }, { "name": "One", "job": "Director" },
                { "name": "Other", "job": "Director" }, { "name": "Second", "job": "Second Unit Director" },
            ],
        },
        "videos": { "results": [
            { "site": "Vimeo", "type": "Trailer", "key": "1", "iso_639_1": "en", "official": true },
            { "site": "YouTube", "type": "Teaser", "key": "teaser", "iso_639_1": "en", "official": true },
            { "site": "YouTube", "type": "Trailer", "key": "a&b", "iso_639_1": "en", "official": true },
            { "site": "YouTube", "type": "Trailer", "key": "ru", "iso_639_1": "ru", "official": true },
            { "site": "YouTube", "type": "Trailer", "key": "fan", "iso_639_1": "en", "official": false },
            { "site": "YouTube", "type": "Trailer", "key": "own-En_1", "iso_639_1": "en", "official": true },
        ] },
        "genres": [{ "id": 18, "name": "Drama" }], "origin_country": ["RU"],
        "poster_path": "/poster.jpg", "backdrop_path": null,
        "alternative_titles": { "titles": [{ "iso_3166_1": "RU", "title": "Tikhaya gavan", "type": "romanization" }] },
        "translations": { "translations": [
            { "iso_3166_1": "DE", "iso_639_1": "de", "data": { "title": "Der stille Hafen", "overview": "Ein Hafen." } },
            { "iso_3166_1": "US", "iso_639_1": "en", "data": { "title": "", "overview": "A harbour." } },
        ] },
    })))
    .await;
    let film = tmdb(&stub).film(11).await.unwrap().unwrap();
    assert_eq!(film.imdb_id.as_deref(), Some("tt0099999"));
    assert_eq!(film.other_titles, ["Tikhaya gavan", "Der stille Hafen"]);
    assert_eq!(film.running_time, Some(Duration::from_secs(104 * 60)));
    assert_eq!(
        (film.genres, film.countries),
        (vec!["Drama".to_owned()], vec!["RU".to_owned()])
    );
    assert_eq!(
        (film.poster, film.wide),
        (Some(PictureId("/poster.jpg".to_owned())), None)
    );
    assert_eq!(
        film.overview.as_deref(),
        Some("A harbour."),
        "a missing text is taken from the English one"
    );
    assert_eq!((film.rating, film.votes), (Some(78), 321));
    assert_eq!(film.directors, ["One", "Other"]);
    assert_eq!(film.actors, ["First", "Second", "Third", "Fourth"]);
    assert_eq!(film.trailer.as_deref(), Some("own-En_1"));
    assert_eq!(stub.take_asked().len(), 1);
}

#[tokio::test]
async fn an_entry_without_a_length_has_none() {
    let stub = Stub::new(answer(
        json!({ "id": 11, "title": "T", "original_title": "T", "runtime": 0 }),
    ))
    .await;
    assert_eq!(
        tmdb(&stub).film(11).await.unwrap().unwrap().running_time,
        None
    );
}

#[tokio::test]
async fn a_series_comes_with_its_seasons_and_their_episodes() {
    let stub = Stub::new(|path| {
        Some(Reply::json(&if path.contains("season%2F1") || path.contains("season/1") {
            json!({
                "id": 7,
                "season/1": { "season_number": 1, "name": "Season 1", "overview": "", "poster_path": "/s1.jpg", "episodes": [
                    { "episode_number": 1, "name": "Pilot", "overview": "It begins.", "runtime": 46,
                      "air_date": "2015-09-01", "still_path": "/e1.jpg", "crew": [], "guest_stars": [] },
                    { "episode_number": 2, "name": "Second", "overview": "", "runtime": null, "air_date": null, "still_path": null },
                ] },
            })
        } else {
            json!({
                "id": 7, "name": "Night Shift", "original_name": "Nachtdienst", "first_air_date": "2015-09-01",
                "last_air_date": "2017-01-02", "episode_run_time": [], "last_episode_to_air": { "runtime": 45 },
                "status": "Returning Series", "next_episode_to_air": { "air_date": "2017-01-09" },
                "created_by": [{ "name": "Maker" }], "credits": { "cast": [{ "name": "Player", "order": 0 }], "crew": [] },
                "alternative_titles": { "results": [{ "iso_3166_1": "FR", "title": "Garde de nuit", "type": "" }] },
                "seasons": [
                    { "season_number": 0, "episode_count": 2, "name": "Specials" },
                    { "season_number": 1, "episode_count": 2, "name": "Season 1" },
                ],
            })
        }))
    })
    .await;
    let tmdb = tmdb(&stub);
    let series = tmdb.series(7).await.unwrap().unwrap();
    assert_eq!((series.year, series.last_year), (Some(2015), Some(2017)));
    // The latest episode's length isn't that of all.
    let last = Some(Duration::from_secs(45 * 60));
    assert_eq!(
        (series.running_time, series.last_episode_time),
        (None, last)
    );
    assert_eq!(series.other_titles, ["Garde de nuit"]);
    assert_eq!(series.next_aired.as_deref(), Some("2017-01-09"));
    assert!(!series.has_ended);
    assert_eq!(
        (series.creators, series.actors),
        (vec!["Maker".to_owned()], vec!["Player".to_owned()])
    );
    let counts: Vec<_> = series
        .seasons
        .iter()
        .map(|season| (season.number, season.episode_count))
        .collect();
    assert_eq!(counts, [(0, 2), (1, 2)]);

    // Season 9 isn't there, and the answer says nothing about it.
    let seasons = tmdb.seasons(7, &[1, 9]).await.unwrap();
    assert_eq!(seasons.len(), 1);
    assert_eq!(seasons[0].poster, Some(PictureId("/s1.jpg".to_owned())));
    let first = &seasons[0].episodes[0];
    assert_eq!((first.number, first.title.as_deref()), (1, Some("Pilot")));
    assert_eq!(first.still, Some(PictureId("/e1.jpg".to_owned())));
    assert_eq!(seasons[0].episodes[1].overview, None);
    assert_eq!(stub.take_asked().len(), 2);
}

#[tokio::test]
async fn an_imdb_id_leads_to_a_film_a_series_or_the_series_of_an_episode() {
    let empty = || json!({ "movie_results": [], "tv_results": [], "tv_episode_results": [], "person_results": [] });
    for (list, item, entry) in [
        (
            "movie_results",
            json!({ "id": 11 }),
            Some(EntryId::Film(11)),
        ),
        ("tv_results", json!({ "id": 7 }), Some(EntryId::Series(7))),
        (
            "tv_episode_results",
            json!({ "id": 99, "show_id": 7 }),
            Some(EntryId::Series(7)),
        ),
        ("person_results", json!({ "id": 5 }), None),
    ] {
        let mut body = empty();
        body[list] = json!([item]);
        let stub = Stub::new(answer(body)).await;
        assert_eq!(
            tmdb(&stub).by_imdb("tt0099999").await.unwrap(),
            entry,
            "{list}"
        );
        let asked = &stub.take_asked()[0].path;
        assert!(
            asked.starts_with("/3/find/tt0099999?") && asked.contains("external_source=imdb_id"),
            "{asked}"
        );
    }
}

#[tokio::test]
async fn a_picture_comes_from_the_configured_address_in_a_fitting_size_and_without_the_key() {
    let pictures = Stub::new(|path| match path {
        "/t/p/w780/poster.jpg" => Some(Reply::picture(JPEG)),
        "/t/p/original/still.jpg" => Some(Reply::picture(PNG)),
        "/t/p/w1280/locked.jpg" => Some(Reply::failure(403)),
        _ => Some(Reply::failure(404)),
    })
    .await;
    let api = Stub::new(answer(configuration(&pictures.address))).await;
    let tmdb = tmdb(&api);
    let picture = |id: &str, used_as| {
        let id = PictureId(id.to_owned());
        let tmdb = &tmdb;
        async move { tmdb.picture(&id, used_as).await.unwrap() }
    };
    let locked = PictureId("/locked.jpg".to_owned());
    let error = tmdb.picture(&locked, PictureUse::Wide).await.unwrap_err();
    assert_eq!(
        error.kind,
        ErrorKind::Rejected,
        "a picture says nothing about the key"
    );
    assert_eq!(
        picture("/poster.jpg", PictureUse::Poster).await.as_deref(),
        Some(JPEG)
    );
    assert_eq!(
        picture("/still.jpg", PictureUse::Still).await.as_deref(),
        Some(PNG)
    );
    assert_eq!(picture("/gone.jpg", PictureUse::Wide).await, None);
    assert_eq!(
        api.take_asked().len(),
        1,
        "the addresses are asked for once"
    );
    for asked in pictures.take_asked() {
        assert!(!format!("{asked:?}").contains(KEY), "{asked:?}");
    }
}

#[tokio::test]
async fn failures_tell_whether_and_when_to_ask_again() {
    use ErrorKind::*;
    let date = "Wed, 21 Oct 2026 07:28:00 GMT";
    let later = "Wed, 21 Oct 2026 07:30:00 GMT";
    let html = Reply {
        status: 200,
        headers: vec![("content-type", "text/html".to_owned())],
        body: b"<html>Please sign in to this network</html>".to_vec(),
        tells_length: true,
    };
    let cases = [
        (None, Unavailable, None),
        (Some(Reply::failure(500)), Unavailable, None),
        (Some(Reply::failure(502)), Unavailable, None),
        (
            Some(Reply::failure(503).with("retry-after", "90")),
            Unavailable,
            Some(90),
        ),
        (Some(Reply::failure(429)), Unavailable, None),
        (
            Some(Reply::failure(429).with("retry-after", "7")),
            Unavailable,
            Some(7),
        ),
        (
            Some(
                Reply::failure(429)
                    .with("date", date)
                    .with("retry-after", later),
            ),
            Unavailable,
            Some(120),
        ),
        (
            Some(Reply::failure(302).with("location", "http://unused.invalid/")),
            Unavailable,
            None,
        ),
        (Some(html), Unavailable, None),
        (Some(Reply::failure(401)), KeyRefused, None),
        (Some(Reply::failure(403)), KeyRefused, None),
        // The search itself is always there, so something else answers in its place.
        (Some(Reply::failure(404)), Unavailable, None),
        (Some(Reply::failure(400)), Rejected, None),
        (Some(Reply::failure(422)), Rejected, None),
    ];
    for (reply, kind, wait) in cases {
        let what = format!("{reply:?}");
        let stub = Stub::new(move |_| reply.clone()).await;
        let error = tmdb(&stub)
            .search(&query("Any", None, EntryKind::Film))
            .await
            .expect_err(&what);
        assert_eq!(
            (error.kind, error.retry_after),
            (kind, wait.map(Duration::from_secs)),
            "{what}"
        );
    }
}

#[tokio::test]
async fn an_entry_that_is_gone_is_no_failure() {
    let stub = Stub::new(|_| Some(Reply::failure(404))).await;
    let tmdb = tmdb(&stub);
    assert_eq!(tmdb.film(1).await, Ok(None));
    assert_eq!(tmdb.series(1).await, Ok(None));
    assert_eq!(tmdb.by_imdb("tt0000001").await, Ok(None));
}

#[tokio::test]
async fn a_key_goes_with_the_request_and_an_access_token_in_a_header() {
    let stub = Stub::new(answer(json!({ "results": [] }))).await;
    for (key, in_path) in [(KEY, true), (TOKEN, false)] {
        let tmdb = Tmdb::new(key, "en", &stub.address).unwrap();
        tmdb.search(&query("Any", None, EntryKind::Film))
            .await
            .unwrap();
        let asked = stub.take_asked().remove(0);
        assert_eq!(asked.path.contains(key), in_path, "{asked:?}");
        assert_eq!(
            asked.headers.contains(&format!("Bearer {key}")),
            !in_path,
            "{asked:?}"
        );
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn the_key_stays_out_of_logs_and_errors() {
    let log = Log::default();
    let writer = log.clone();
    // For the whole process, as in the server, so that the libraries' own messages are caught as well.
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .init();

    // Its own keys, as other tests run beside this one.
    let key = "fedcba9876543210fedcba9876543210";
    let token = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJzb21lYm9keSJ9.YW5vdGhlci1zaWduYXR1cmU";
    let echo = |path: &str| {
        Some(Reply {
            body: path.as_bytes().to_vec(),
            ..Reply::failure(200)
        })
    };
    let mut told = String::new();
    for secret in [key, token] {
        for answers in [
            Box::new(|_: &str| None) as Box<dyn Fn(&str) -> Option<Reply> + Send + Sync>,
            Box::new(|_: &str| Some(Reply::failure(500))),
            Box::new(|_: &str| Some(Reply::failure(401))),
            Box::new(echo),
        ] {
            let stub = Stub::new(answers).await;
            let tmdb = Tmdb::new(secret, "en", &stub.address).unwrap();
            let error = tmdb.film(1).await.unwrap_err();
            told.push_str(&format!("{tmdb:?} {error} {error:?}\n"));
        }
        let nobody = Tmdb::new(secret, "en", "http://127.0.0.1:1").unwrap();
        told.push_str(&format!("{:?}\n", nobody.film(1).await.unwrap_err()));
        told.push_str(&format!(
            "{:?}\n",
            Tmdb::new(secret, "en", "not an address").map(|_| ())
        ));
    }
    tracing::info!("the log works");
    told.push_str(&String::from_utf8_lossy(&log.0.lock().unwrap()));
    assert!(told.contains("the log works"));
    for secret in [key, token] {
        assert!(
            !told.contains(secret),
            "{}",
            told.lines().find(|line| line.contains(secret)).unwrap()
        );
    }
}

#[tokio::test]
async fn what_an_answer_sets_to_null_is_missing() {
    let page = json!({
        "id": 11, "title": "The Silent Harbour", "original_title": null, "release_date": null, "runtime": null,
        "genres": [{ "id": 18, "name": null }, { "id": 35, "name": "Comedy" }], "origin_country": null,
        "production_countries": null, "vote_count": null, "episode_run_time": null, "seasons": null,
        "vote_average": null, "created_by": null, "status": null, "next_episode_to_air": null,
        "credits": { "cast": null, "crew": [{ "name": null, "job": "Director" }] },
        "videos": { "results": [null, { "site": "YouTube", "type": "Trailer", "key": null }] },
        "alternative_titles": { "titles": [{ "title": null }, { "title": "Harbour" }] },
        "translations": { "translations": [{ "iso_639_1": "de", "data": null }, null] },
    });
    let stub = Stub::new(answer(page)).await;
    let film = tmdb(&stub).film(11).await.unwrap().unwrap();
    assert_eq!(film.title, "The Silent Harbour");
    assert_eq!(
        (film.genres, film.countries),
        (vec!["Comedy".to_owned()], vec![])
    );
    assert_eq!(
        (film.other_titles, film.votes),
        (vec!["Harbour".to_owned()], 0)
    );
    assert_eq!((film.rating, film.trailer), (None, None));
    let series = tmdb(&stub).series(11).await.unwrap().unwrap();
    assert!(series.seasons.is_empty());
    assert_eq!((series.next_aired, series.has_ended), (None, false));

    let nothing = json!({ "id": 11, "alternative_titles": null, "translations": null, "genres": null,
                "credits": null, "videos": null });
    let stub = Stub::new(answer(nothing)).await;
    assert!(tmdb(&stub).film(11).await.unwrap().is_some());
}

#[tokio::test]
async fn one_odd_result_does_not_hide_the_others() {
    let results = json!([
        { "id": 1, "title": "Odd", "vote_count": -1 },
        null,
        { "title": "Without an id" },
        { "id": 2, "title": "Good" },
    ]);
    let stub = Stub::new(answer(json!({ "results": results }))).await;
    let query = query("Any", None, EntryKind::Film);
    let found = tmdb(&stub).search(&query).await.unwrap();
    let titles: Vec<_> = found.iter().map(|found| found.title.as_str()).collect();
    assert_eq!(titles, ["Good"]);
}

#[tokio::test]
async fn a_strange_answer_is_the_fault_of_one_request_and_none_at_all_that_of_the_provider() {
    let query = query("Any", None, EntryKind::Film);
    for body in [
        json!([]),
        json!({ "results": null }),
        json!({ "results": [{ "title": "Without an id" }] }),
        json!({ "status_message": "Fine" }),
    ] {
        let stub = Stub::new(answer(body.clone())).await;
        let error = tmdb(&stub).search(&query).await.expect_err("strange");
        assert_eq!(error.kind, ErrorKind::Rejected, "{body}");
    }
    let stub = Stub::new(|_| {
        Some(Reply {
            body: b"{ \"results\": [".to_vec(),
            ..Reply::json(&json!(null))
        })
    })
    .await;
    let error = tmdb(&stub).search(&query).await.expect_err("cut off");
    assert_eq!(error.kind, ErrorKind::Unavailable);
}

/// What comes of a picture that is answered like this.
async fn picture(reply: Reply) -> Result<Option<Vec<u8>>, ErrorKind> {
    let pictures = Stub::new(move |_| Some(reply.clone())).await;
    let api = Stub::new(answer(configuration(&pictures.address))).await;
    let id = PictureId("/poster.jpg".to_owned());
    let picture = tmdb(&api).picture(&id, PictureUse::Poster).await;
    picture.map_err(|error| error.kind)
}

#[tokio::test]
async fn only_a_picture_is_taken_for_one() {
    for body in [JPEG, PNG, b"RIFF\x20\x00\x00\x00WEBPVP8 "] {
        assert_eq!(picture(Reply::picture(body)).await, Ok(Some(body.to_vec())));
    }
    for body in [
        &b""[..],
        b"<html><script>alert(1)</script>",
        b"RIFF\x20\x00\x00\x00WAVE",
    ] {
        assert_eq!(
            picture(Reply::picture(body)).await,
            Err(ErrorKind::Rejected)
        );
    }
}

#[tokio::test]
async fn a_picture_far_too_large_counts_as_missing() {
    let of = |length: usize| [JPEG, &vec![0; length - JPEG.len()]].concat();
    let fits = picture(Reply::picture(of(10 << 20))).await;
    assert_eq!(fits.unwrap().unwrap().len(), 10 << 20);
    for tells_length in [true, false] {
        let reply = Reply {
            tells_length,
            ..Reply::picture(of((10 << 20) + 1))
        };
        assert_eq!(picture(reply).await, Ok(None));
    }
}

#[tokio::test]
async fn pictures_come_only_from_the_providers_own_server() {
    // None of them exists, should one be asked after all.
    for address in [
        "http://nobody.invalid.tmdb.org",
        "https://image.tmdb.org.invalid",
        "https://nobody.invalid-nottmdb.org",
        "http://192.0.2.1",
        "https://127.0.0.1.invalid",
    ] {
        let api = Stub::new(answer(configuration(address))).await;
        let id = PictureId("/poster.jpg".to_owned());
        let error = tmdb(&api)
            .picture(&id, PictureUse::Poster)
            .await
            .unwrap_err();
        assert!(error.reason.contains("address"), "{address}: {error}");
    }
}
