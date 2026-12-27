//! Lookups as jobs: nothing is given up, and a provider in trouble is left alone.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use media_browser_metadata::*;
use serde_json::json;
use tokio::task::JoinHandle;

use crate::sim::{Jobs, SimClock};
use crate::stub::{Reply, Stub};

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Holds the films `Harbour 2`, `Harbour 3` and so on, under these numbers.
fn harbours(path: &str) -> Option<Reply> {
    let film = |id: &str| json!({ "id": id.parse::<u64>().unwrap(), "title": format!("Harbour {id}"), "original_title": format!("Harbour {id}") });
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    if path == "/search/movie" {
        let id = query
            .strip_prefix("query=Harbour+")
            .and_then(|rest| rest.split('&').next());
        let id = id.filter(|id| id.bytes().all(|b| b.is_ascii_digit()));
        let results: Vec<_> = id.map(film).into_iter().collect();
        return Some(Reply::json(&json!({ "results": results })));
    }
    path.strip_prefix("/movie/")
        .map(|id| Reply::json(&film(id)))
}

fn find_film(title: &str) -> Work {
    Work::Find(Clues {
        titles: vec![title.to_owned()],
        year: None,
        kind: Kind::Film,
        running_time: None,
        episodes: Vec::new(),
        may_be_films: false,
        country: None,
        ids: Vec::new(),
        other: None,
        frame_rate: None,
    })
}

/// The lookups at work against a stub server, in simulated time.
struct Library {
    stub: Stub,
    clock: SimClock,
    jobs: Jobs,
    lookups: Lookups<Jobs, Tmdb, SimClock>,
    running: JoinHandle<()>,
}

impl Library {
    async fn new(answers: impl Fn(&str) -> Option<Reply> + Send + Sync + 'static) -> Self {
        let stub = Stub::new(answers).await;
        let (clock, jobs) = (SimClock::new(), Jobs::default());
        let (lookups, running) = start(&stub, &clock, &jobs);
        Self {
            stub,
            clock,
            jobs,
            lookups,
            running,
        }
    }

    fn restart(&mut self) {
        self.running.abort();
        (self.lookups, self.running) = start(&self.stub, &self.clock, &self.jobs);
    }

    fn add(&self, work: Work) -> JobId {
        let id = self.jobs.add(work, self.clock.now());
        self.lookups.wake();
        id
    }

    /// Runs for the given time and tells when each request came, since the start of it.
    async fn requests_within(&self, time: Duration) -> Vec<Duration> {
        let start = self.clock.now();
        let mut requests = Vec::new();
        let step = MINUTE;
        while self.clock.now() < start + time {
            self.clock.advance(step).await;
            let at = self.clock.now().duration_since(start).unwrap();
            requests.extend(self.stub.take_asked().iter().map(|_| at));
        }
        requests
    }
}

fn start(
    stub: &Stub,
    clock: &SimClock,
    jobs: &Jobs,
) -> (Lookups<Jobs, Tmdb, SimClock>, JoinHandle<()>) {
    let tmdb = Tmdb::new("0123456789abcdef0123456789abcdef", "en", &stub.address).unwrap();
    let lookups = Lookups::new(jobs.clone(), Some(tmdb), clock.clone());
    let running = tokio::spawn({
        let lookups = lookups.clone();
        async move { lookups.run().await }
    });
    (lookups, running)
}

fn gaps(times: &[Duration]) -> Vec<Duration> {
    times.windows(2).map(|pair| pair[1] - pair[0]).collect()
}

#[tokio::test]
async fn a_week_without_network_ends_in_success() {
    let library = Library::new(|_| None).await;
    let id = library.add(find_film("Harbour 7"));
    let requests = library.requests_within(7 * DAY).await;
    let gaps = gaps(&requests);
    assert!(
        gaps[0] <= 2 * MINUTE,
        "the first try comes soon: {:?}",
        gaps[0]
    );
    assert!(gaps.iter().all(|gap| *gap <= 6 * HOUR + MINUTE), "{gaps:?}");
    assert!(gaps.last().unwrap() > &(4 * HOUR), "{gaps:?}");
    assert!(requests.len() < 60, "{} requests in a week", requests.len());

    library.stub.now(harbours);
    library.clock.advance(6 * HOUR + MINUTE).await;
    assert_eq!(library.jobs.found(), [(id, "Harbour 7".to_owned())]);
    assert!(library.jobs.waiting().is_empty());
}

#[tokio::test]
async fn a_provider_that_asks_for_a_pause_gets_it() {
    let library = Library::new(|_| Some(Reply::failure(429).with("retry-after", "7200"))).await;
    library.add(find_film("Harbour 2"));
    library.add(find_film("Harbour 3"));
    library.clock.advance(MINUTE).await;
    assert!(!library.stub.take_asked().is_empty());
    library.stub.now(harbours);
    library.clock.advance(2 * HOUR - 2 * MINUTE).await;
    assert_eq!(library.stub.take_asked().len(), 0, "asked during the pause");
    library.clock.advance(3 * MINUTE).await;
    assert_eq!(library.jobs.found().len(), 2);
}

#[tokio::test]
async fn a_refused_key_is_tried_every_six_hours_and_at_the_next_start() {
    let mut library = Library::new(|_| Some(Reply::failure(401))).await;
    for n in 2..50 {
        library
            .jobs
            .add(find_film(&format!("Harbour {n}")), library.clock.now());
    }
    library.lookups.wake();
    let requests = library.requests_within(DAY).await;
    let later = requests.iter().filter(|at| **at > MINUTE).count();
    assert!((3..=4).contains(&later), "{requests:?}");
    assert!(
        library.jobs.waiting().iter().all(|job| job.failures == 0),
        "the jobs aren't at fault"
    );

    library.stub.now(harbours);
    library.restart();
    library.clock.advance(Duration::ZERO).await;
    assert_eq!(library.jobs.found().len(), 48);
}

#[tokio::test]
async fn a_restart_in_the_middle_loses_nothing_and_repeats_nothing_finished() {
    let mut library = Library::new(harbours).await;
    for n in 2..102 {
        library
            .jobs
            .add(find_film(&format!("Harbour {n}")), library.clock.now());
    }
    library.lookups.wake();
    let some_are_done = async {
        while library.jobs.found().len() < 30 {
            tokio::task::yield_now().await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(20), some_are_done).await;
    waited.expect("the jobs run");
    library.restart();
    let before = library.jobs.found().len();
    assert!(before < 100, "the restart came too late");
    library.clock.advance(MINUTE).await;
    let mut found: Vec<_> = library.jobs.found().into_iter().map(|(id, _)| id).collect();
    found.sort_unstable();
    assert_eq!(found, (1..=100).collect::<Vec<_>>());
}

#[tokio::test]
async fn a_deleted_file_ends_its_job() {
    let library = Library::new(|_| None).await;
    let id = library.add(find_film("Harbour 7"));
    library.clock.advance(HOUR).await;
    library.jobs.remove(id);
    library.stub.now(harbours);
    library.stub.take_asked();
    library.clock.advance(7 * DAY).await;
    assert_eq!(library.stub.take_asked().len(), 0);
    assert!(library.jobs.found().is_empty());
}

#[tokio::test]
async fn an_outcome_that_cannot_be_kept_is_found_again() {
    let library = Library::new(harbours).await;
    library.jobs.refuse(5);
    library.add(find_film("Harbour 7"));
    library.clock.advance(HOUR).await;
    assert_eq!(library.jobs.found().len(), 1);
}

#[tokio::test]
async fn no_match_is_tried_again_ever_more_rarely_and_at_once_under_a_new_name() {
    let library = Library::new(harbours).await;
    let id = library.add(find_film("Hrbr 7"));
    library.clock.advance(Duration::ZERO).await;
    assert_eq!(library.jobs.take_outcomes(), [(id, Outcome::NotFound)]);

    let mut tries = Vec::new();
    for day in 1..=200 {
        library.clock.advance(DAY).await;
        tries.extend(library.jobs.take_outcomes().iter().map(|_| day));
    }
    assert!(tries[0] <= 2, "{tries:?}");
    let gaps: Vec<i32> = tries.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert!(gaps.is_sorted_by(|one, next| *one <= next + 1), "{gaps:?}");
    assert!(
        gaps.iter().all(|gap| *gap <= 31) && *gaps.last().unwrap() >= 20,
        "{gaps:?}"
    );

    library.jobs.remove(id);
    let renamed = library.add(find_film("Harbour 7"));
    library.clock.advance(Duration::ZERO).await;
    assert_eq!(library.jobs.found(), [(renamed, "Harbour 7".to_owned())]);
}

#[tokio::test]
async fn one_request_that_always_fails_does_not_hold_up_the_others() {
    let library = Library::new(|path| {
        if path.contains("Harbour+13") {
            Some(Reply::failure(500))
        } else {
            harbours(path)
        }
    })
    .await;
    for n in 2..42 {
        library
            .jobs
            .add(find_film(&format!("Harbour {n}")), library.clock.now());
    }
    library.lookups.wake();
    library.clock.advance(10 * MINUTE).await;
    assert_eq!(library.jobs.found().len(), 39);
    assert_eq!(library.jobs.waiting().len(), 1);
}

#[tokio::test]
async fn trouble_with_pictures_does_not_hold_up_titles() {
    let library = Library::new(|path| {
        if path.starts_with("/configuration") {
            Some(Reply::failure(503))
        } else {
            harbours(path)
        }
    })
    .await;
    let picture = |n: u32| Work::Picture {
        id: PictureId(format!("/{n}.jpg")),
        used_as: PictureUse::Poster,
    };
    for n in 2..22 {
        library
            .jobs
            .add(find_film(&format!("Harbour {n}")), library.clock.now());
        library.jobs.add(picture(n), library.clock.now());
    }
    library.lookups.wake();
    library.clock.advance(Duration::ZERO).await;
    assert_eq!(library.jobs.found().len(), 20);
    assert_eq!(library.jobs.waiting().len(), 20, "the pictures still wait");
}

#[tokio::test]
async fn a_picture_is_fetched_once_and_a_missing_one_tried_again_later() {
    let library = Library::new(|_| None).await;
    let address = library.stub.address.clone();
    library.stub.now(move |path| match path {
        "/pictures/w780/there.jpg" => Some(Reply::picture(b"\xff\xd8\xff a picture")),
        path if path.starts_with("/configuration") => Some(Reply::json(&json!({ "images": {
            "secure_base_url": format!("{address}/pictures/"),
            "poster_sizes": ["w500", "w780"], "backdrop_sizes": [], "still_sizes": [],
        } }))),
        _ => Some(Reply::failure(404)),
    });
    let picture = |id: &str| Work::Picture {
        id: PictureId(id.to_owned()),
        used_as: PictureUse::Poster,
    };
    let there = library.add(picture("/there.jpg"));
    let gone = library.add(picture("/gone.jpg"));
    library.clock.advance(HOUR).await;
    let mut outcomes = library.jobs.take_outcomes();
    outcomes.sort_by_key(|(id, _)| *id);
    let expected = [
        (there, Outcome::Picture(b"\xff\xd8\xff a picture".to_vec())),
        (gone, Outcome::NotFound),
    ];
    assert_eq!(outcomes, expected);
    assert_eq!(library.jobs.waiting().len(), 1);
}

#[tokio::test]
async fn a_series_is_fetched_anew_until_its_new_episode_is_known() {
    let series = |episodes: u16| {
        move |path: &str| {
            let list: Vec<_> = (1..=episodes)
                .map(|n| json!({ "episode_number": n }))
                .collect();
            Some(Reply::json(&if path.contains("season") {
                json!({ "id": 7, "season/1": { "season_number": 1, "episodes": list } })
            } else {
                json!({ "id": 7, "name": "Night Shift", "original_name": "Night Shift",
                    "seasons": [{ "season_number": 1, "episode_count": episodes }] })
            }))
        }
    };
    let library = Library::new(series(4)).await;
    library.add(Work::Refresh {
        series: 7,
        episodes: vec![(1, 5)],
    });
    let fetched = || -> Vec<usize> {
        let outcomes = library.jobs.take_outcomes().into_iter();
        let fetched = outcomes.map(|(_, outcome)| match outcome {
            Outcome::Refreshed(series) => series.seasons[0].episodes.len(),
            other => panic!("{other:?}"),
        });
        fetched.collect()
    };
    library.clock.advance(HOUR).await;
    assert_eq!(fetched(), [4]);
    library.stub.now(series(5));
    library.clock.advance(2 * DAY).await;
    assert_eq!(fetched(), [5]);
    assert!(library.jobs.waiting().is_empty());
}

#[tokio::test]
async fn files_of_the_same_name_share_one_search() {
    let library = Library::new(harbours).await;
    library.add(find_film("Harbour 7"));
    library.clock.advance(HOUR).await;
    library.stub.take_asked();
    library.add(find_film("Harbour 7"));
    library.clock.advance(HOUR).await;
    assert_eq!(library.jobs.found().len(), 2);
    assert_eq!(library.stub.take_asked().len(), 0);
}

#[tokio::test]
async fn without_a_key_nothing_is_asked_and_with_one_all_waiting_jobs_run() {
    let stub = Stub::new(harbours).await;
    let (clock, jobs) = (SimClock::new(), Jobs::default());
    for n in 2..12 {
        jobs.add(find_film(&format!("Harbour {n}")), clock.now());
    }
    let lookups = Lookups::new(jobs.clone(), None::<Tmdb>, clock.clone());
    lookups.wake();
    let ended = tokio::time::timeout(Duration::from_millis(50), lookups.run()).await;
    assert!(
        ended.is_err(),
        "without a key the lookups rest, they don't end"
    );
    assert_eq!(stub.take_asked().len(), 0);
    assert_eq!(jobs.waiting().len(), 10);

    let (_lookups, _running) = start(&stub, &clock, &jobs);
    clock.advance(MINUTE).await;
    assert_eq!(jobs.found().len(), 10);
}

/// Holds the films `Harbour 2`, `Harbour 3` and so on in memory, so that time can be paused. It takes a moment for each
/// answer and breaks on the film `Broken`.
#[derive(Clone)]
struct Memory {
    clock: SimClock,
    /// Every request is answered with it.
    failure: Arc<Mutex<Option<ProviderError>>>,
    /// When it was asked.
    asked: Arc<Mutex<Vec<SystemTime>>>,
    now: Arc<AtomicUsize>,
    most: Arc<AtomicUsize>,
}

impl Memory {
    fn new(clock: &SimClock, failure: Option<ProviderError>) -> Self {
        Self {
            clock: clock.clone(),
            failure: Arc::new(Mutex::new(failure)),
            asked: Arc::default(),
            now: Arc::default(),
            most: Arc::default(),
        }
    }

    async fn answer<T>(&self, answer: T) -> Result<T, ProviderError> {
        self.asked.lock().unwrap().push(self.clock.now());
        let running = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(running, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(2)).await;
        self.now.fetch_sub(1, Ordering::SeqCst);
        match self.failure.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(answer),
        }
    }

    fn works_again(&self) {
        *self.failure.lock().unwrap() = None;
    }

    fn take_asked(&self) -> Vec<SystemTime> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }
}

fn harbour(id: u64) -> Film {
    let page = json!({
        "id": id, "imdb_id": null, "title": format!("Harbour {id}"), "original_title": format!("Harbour {id}"),
        "other_titles": [], "year": null, "running_time": null, "overview": null, "genres": [], "countries": [],
        "poster": null, "wide": null, "rating": null, "votes": 0, "directors": [], "actors": [], "trailer": null,
    });
    serde_json::from_value(page).unwrap()
}

impl Provider for Memory {
    async fn search(&self, query: &Query) -> Result<Vec<Candidate>, ProviderError> {
        let id = query.title.strip_prefix("Harbour ");
        let film = id.and_then(|id| id.parse().ok()).map(harbour);
        let found = film.map(|film| Candidate {
            id: EntryId::Film(film.id),
            title: film.title,
            original_title: film.original_title,
            other_titles: Vec::new(),
            year: None,
            last_year: None,
            running_time: None,
            last_episode_time: None,
            seasons: None,
            countries: Vec::new(),
        });
        let found = self.answer(found.into_iter().collect()).await?;
        assert!(query.title != "Broken", "a fault in the program");
        Ok(found)
    }

    async fn by_imdb(&self, _: &str) -> Result<Option<EntryId>, ProviderError> {
        self.answer(None).await
    }

    async fn film(&self, id: u64) -> Result<Option<Film>, ProviderError> {
        self.answer(Some(harbour(id))).await
    }

    async fn series(&self, _: u64) -> Result<Option<Series>, ProviderError> {
        self.answer(None).await
    }

    async fn seasons(&self, _: u64, _: &[u16]) -> Result<Vec<Season>, ProviderError> {
        self.answer(Vec::new()).await
    }

    async fn picture(
        &self,
        _: &PictureId,
        _: PictureUse,
    ) -> Result<Option<Vec<u8>>, ProviderError> {
        self.answer(None).await
    }
}

fn failure(retry_after: Option<Duration>) -> Option<ProviderError> {
    Some(ProviderError {
        kind: ErrorKind::Unavailable,
        reason: "the network is down".to_owned(),
        retry_after,
    })
}

/// Lookups of the films `Harbour 2` to `Harbour` with this number.
fn run_in_memory(provider: &Memory, last: u32) -> (Lookups<Jobs, Memory, SimClock>, Jobs) {
    let jobs = Jobs::default();
    for n in 2..=last {
        jobs.add(find_film(&format!("Harbour {n}")), provider.clock.now());
    }
    let lookups = Lookups::new(jobs.clone(), Some(provider.clone()), provider.clock.clone());
    tokio::spawn({
        let lookups = lookups.clone();
        async move { lookups.run().await }
    });
    (lookups, jobs)
}

#[tokio::test(start_paused = true)]
async fn an_outage_costs_one_request_per_delay_however_many_jobs_wait() {
    let clock = SimClock::new();
    let provider = Memory::new(&clock, failure(None));
    let (_lookups, jobs) = run_in_memory(&provider, 1001);
    let start = clock.now();
    clock.advance(DAY).await;
    // Those already under way when the outage shows, then single ones at growing distances.
    let asked = provider.take_asked();
    let asked = asked.iter().map(|at| at.duration_since(start).unwrap());
    let (first, later): (Vec<_>, Vec<_>) = asked.partition(|at| *at < MINUTE);
    assert!(first.len() <= 4, "{first:?}");
    assert!(later.len() <= 14, "{later:?}");
    assert!(
        gaps(&later)
            .windows(2)
            .all(|gaps| gaps[1] + MINUTE >= gaps[0]),
        "{later:?}"
    );
    assert_eq!(jobs.waiting().len(), 1000);

    provider.works_again();
    clock.advance(7 * HOUR).await;
    assert_eq!(jobs.found().len(), 1000);
    assert!(jobs.waiting().is_empty());
}

#[tokio::test(start_paused = true)]
async fn at_most_four_requests_run_at_once_and_a_fault_in_one_job_spares_the_others() {
    let clock = SimClock::new();
    let provider = Memory::new(&clock, None);
    let (lookups, jobs) = run_in_memory(&provider, 40);
    let broken = jobs.add(find_film("Broken"), clock.now());
    lookups.wake();
    clock.advance(Duration::from_secs(30)).await;
    assert_eq!(provider.most.load(Ordering::SeqCst), 4);
    assert_eq!(jobs.found().len(), 39);
    let waiting: Vec<_> = jobs.waiting().iter().map(|job| job.id).collect();
    assert_eq!(waiting, [broken], "the broken one is tried again");
}

#[tokio::test(start_paused = true)]
async fn requests_keep_the_distance_the_provider_asks_for() {
    let clock = SimClock::new();
    let provider = Memory::new(&clock, None);
    let (_lookups, jobs) = run_in_memory(&provider, 40);
    clock.advance(MINUTE).await;
    assert_eq!(jobs.found().len(), 39);
    let asked = provider.take_asked();
    let second = |at: &SystemTime| at.duration_since(asked[0]).unwrap().as_secs();
    let busiest = asked.chunk_by(|one, next| second(one) == second(next));
    let busiest = busiest.map(<[_]>::len).max().unwrap();
    assert!(busiest < 40, "{busiest} requests in one second");
}

#[tokio::test(start_paused = true)]
async fn a_pause_of_a_year_is_cut_to_a_day() {
    let clock = SimClock::new();
    let provider = Memory::new(&clock, failure(Some(365 * DAY)));
    let (_lookups, jobs) = run_in_memory(&provider, 3);
    clock.advance(MINUTE).await;
    provider.works_again();
    provider.take_asked();
    clock.advance(23 * HOUR).await;
    assert_eq!(provider.take_asked(), [], "a day is granted");
    clock.advance(2 * HOUR).await;
    assert_eq!(jobs.found().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_clock_set_back_does_not_stop_the_lookups() {
    let years = 5 * 365 * DAY;
    let clock = SimClock::new();
    let provider = Memory::new(&clock, failure(None));
    // Tried and failing while the clock was years ahead, as with a wrong date no secure connection works.
    let (lookups, jobs) = run_in_memory(&provider, 5);
    clock.advance(2 * DAY).await;
    provider.works_again();
    clock.set_back(years);
    clock.advance(2 * HOUR).await;
    assert_eq!(jobs.found().len(), 4, "tried again soon");

    let new = jobs.add(find_film("Harbour 9"), clock.now());
    lookups.wake();
    clock.advance(MINUTE).await;
    assert_eq!(jobs.found().last(), Some(&(new, "Harbour 9".to_owned())));
}

#[tokio::test(start_paused = true)]
async fn jobs_noted_for_years_ahead_run_after_a_restart() {
    let clock = SimClock::new();
    let jobs = Jobs::default();
    jobs.add(find_film("Harbour 2"), clock.now() + 5 * 365 * DAY);
    let provider = Memory::new(&clock, None);
    let lookups = Lookups::new(jobs.clone(), Some(provider), clock.clone());
    tokio::spawn(async move { lookups.run().await });
    clock.advance(MINUTE).await;
    assert_eq!(jobs.found().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn an_outcome_that_can_never_be_kept_holds_up_no_other() {
    let clock = SimClock::new();
    let provider = Memory::new(&clock, None);
    let (_lookups, jobs) = run_in_memory(&provider, 401);
    jobs.refuse_always(200);
    clock.advance(5 * MINUTE).await;
    assert_eq!(jobs.found().len(), 399);
    provider.take_asked();
    // Its answers are kept for half a day, so only later it costs requests.
    clock.advance(DAY).await;
    provider.take_asked();
    clock.advance(7 * DAY).await;
    let asked = provider.take_asked().len();
    assert!(asked <= 7 * 2 * 2, "asked {asked} times in a week");
}
