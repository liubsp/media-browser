//! Lookups and pictures as jobs that are never given up.

use std::collections::HashMap;
use std::fmt::Display;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tokio::task::{Id as TaskId, JoinError, JoinSet};
use tracing::{debug, error, info, warn};

use crate::find::{fetch_episodes, find};
use crate::polite::Polite;
use crate::{Clues, ErrorKind, Match, PictureId, PictureUse, Provider, ProviderError, Series};

/// The most requests under way. A job makes its requests one after the other.
const AT_ONCE: usize = 4;
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Without anything due, the jobs are looked through this often all the same.
const LOOK_AGAIN: Duration = HOUR;

/// After a failure: from a minute up to six hours.
const FAILED: Delays = Delays {
    first: MINUTE,
    longest: Duration::from_secs(6 * 60 * 60),
};
/// Without a match: from a day up to a month.
const NO_MATCH: Delays = Delays {
    first: DAY,
    longest: Duration::from_secs(30 * 24 * 60 * 60),
};
/// No job is put off for longer.
const LONGEST_DELAY: Duration = NO_MATCH.longest;
const KEY_REFUSED: Duration = Duration::from_secs(6 * 60 * 60);
/// The longest pause a provider can ask for; a faulty header must not end the lookups.
const LONGEST_PAUSE: Duration = DAY;

/// Never given to a second job.
pub type JobId = u64;

/// What a job is to fetch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Work {
    /// The entry of a film or series.
    Find(Clues),
    /// A series already found, of which files of these episodes exist that the kept data doesn't know.
    Refresh {
        series: u64,
        episodes: Vec<(u16, u16)>,
    },
    Picture {
        id: PictureId,
        used_as: PictureUse,
    },
}

/// Pictures come from another server than everything else, so one may fail while the other works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Source {
    Entries,
    Pictures,
}

impl Work {
    pub fn source(&self) -> Source {
        match self {
            Self::Find(_) | Self::Refresh { .. } => Source::Entries,
            Self::Picture { .. } => Source::Pictures,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: JobId,
    pub work: Work,
    /// Not to be run before.
    pub due: SystemTime,
    /// Failures in a row.
    pub failures: u32,
    /// Answers in a row that held nothing.
    pub misses: u32,
}

impl Job {
    /// A job to run at once.
    pub fn new(id: JobId, work: Work, now: SystemTime) -> Self {
        Self {
            id,
            work,
            due: now,
            failures: 0,
            misses: 0,
        }
    }
}

/// What came of a run of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Found(Box<Match>),
    Refreshed(Box<Series>),
    /// The bytes of a picture.
    Picture(Vec<u8>),
    /// The provider has no such entry or picture, or none that convinces.
    NotFound,
    Failed(ProviderError),
}

/// An outcome, and how the job goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub outcome: Outcome,
    /// `None` ends the job.
    pub next: Option<NextTry>,
}

/// The new values of a job's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextTry {
    pub due: SystemTime,
    pub failures: u32,
    pub misses: u32,
}

/// Where the caller keeps the jobs, so that they outlive the program.
///
/// A deleted file's job is removed, also while it runs. A renamed file gets a new job in place of its old one. After
/// adding jobs, call [`Lookups::wake`].
///
/// A job that can't be read must not make `due` fail: leave it out, or all the others wait for it.
pub trait JobStore: Send + Sync + 'static {
    type Error: Display + Send;

    /// Up to `limit` jobs of `source` that are due at `now` and not among `except`: those never tried first, the latest
    /// added of them before the others, then the ones due the longest. A job due after `beyond` is due as well: no job is
    /// put off that far, so the clock was ahead when it was noted.
    fn due(
        &self,
        source: Source,
        now: SystemTime,
        beyond: SystemTime,
        except: &[JobId],
        limit: usize,
    ) -> impl Future<Output = Result<Vec<Job>, Self::Error>> + Send;

    /// When the next job of `source` that isn't among `except` is due, be it in the past.
    fn next_due(
        &self,
        source: Source,
        except: &[JobId],
    ) -> impl Future<Output = Result<Option<SystemTime>, Self::Error>> + Send;

    /// Keeps an outcome, and with it, in one transaction, either ends the job or notes its next try. Does nothing if
    /// the job no longer exists.
    fn settle(
        &self,
        id: JobId,
        settled: Settled,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Time and chance.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> SystemTime;

    fn sleep_until(&self, time: SystemTime) -> impl Future<Output = ()> + Send;

    /// From 0 to below 1. It spreads retries, so that many servers don't ask at the same moment.
    fn random(&self) -> f64;
}

/// The machine's own.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    async fn sleep_until(&self, time: SystemTime) {
        tokio::time::sleep(time.duration_since(SystemTime::now()).unwrap_or_default()).await;
    }

    fn random(&self) -> f64 {
        fastrand::f64()
    }
}

/// Growing delays.
struct Delays {
    first: Duration,
    longest: Duration,
}

impl Delays {
    /// The delay after `count` tries in a row, doubled each time and up to a quarter longer by chance.
    fn after(&self, count: u32, random: f64) -> Duration {
        let doubled = self
            .first
            .saturating_mul(2_u32.saturating_pow(count.saturating_sub(1)));
        doubled
            .min(self.longest.mul_f64(0.8))
            .mul_f64(1.0 + random / 4.0)
    }
}

/// Works off the jobs of a store.
pub struct Lookups<S, P, C>(Arc<Shared<S, P, C>>);

struct Shared<S, P, C> {
    store: S,
    provider: Option<Polite<P, C>>,
    clock: C,
    wake: Notify,
}

impl<S, P, C> Clone for Lookups<S, P, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<S: JobStore, P: Provider + 'static, C: Clock + Clone> Lookups<S, P, C> {
    /// Without a provider, because it needs a key and none is set, the jobs wait.
    pub fn new(store: S, provider: Option<P>, clock: C) -> Self {
        Self(Arc::new(Shared {
            store,
            provider: provider.map(|provider| Polite::new(provider, clock.clone())),
            clock,
            wake: Notify::new(),
        }))
    }

    /// Makes [`run`](Self::run) look for new jobs.
    pub fn wake(&self) {
        self.0.wake.notify_one();
    }

    /// Runs the jobs as they become due. It never ends; dropping it stops the running jobs, which stay in the store.
    /// Call it once.
    pub async fn run(&self) {
        let shared = &self.0;
        if shared.provider.is_none() {
            info!("no key for a metadata provider is set: films and series keep their own names");
            return std::future::pending().await;
        }
        let mut run = Run {
            shared,
            tasks: JoinSet::new(),
            running: HashMap::new(),
            unkept: HashMap::new(),
            unkept_in_a_row: 0,
            entries: Gate::default(),
            pictures: Gate::default(),
        };
        loop {
            if let Err(error) = run.step().await {
                error!("the lookups wait, because their jobs can't be read or kept: {error}");
                shared.clock.sleep_until(shared.clock.now() + MINUTE).await;
            }
        }
    }
}

/// What a job brought, before it is known how the job goes on.
type Answer = Result<Outcome, ProviderError>;

struct Running {
    job: Job,
    /// The gate's state when the job began.
    round: u32,
}

/// A job whose outcome the store couldn't keep.
struct Unkept {
    times: u32,
    /// Not to be run before.
    until: SystemTime,
}

struct Run<'a, S, P, C> {
    shared: &'a Arc<Shared<S, P, C>>,
    tasks: JoinSet<Answer>,
    running: HashMap<TaskId, Running>,
    unkept: HashMap<JobId, Unkept>,
    /// How many jobs lost their outcome since one was kept.
    unkept_in_a_row: u32,
    entries: Gate,
    pictures: Gate,
}

impl<S: JobStore, P: Provider + 'static, C: Clock + Clone> Run<'_, S, P, C> {
    /// Starts what is due, then waits for whatever comes first: a job's end, a new job, or the next one due.
    async fn step(&mut self) -> Result<(), S::Error> {
        // One picture at least comes in between, or the first thousand films would be shown without any for long.
        for (source, most) in [
            (Source::Pictures, 1),
            (Source::Entries, AT_ONCE),
            (Source::Pictures, AT_ONCE),
        ] {
            self.start(source, most).await?;
        }
        if self.tasks.is_empty() {
            let until = self.next_due().await?;
            tokio::select! {
                () = self.shared.clock.sleep_until(until) => {}
                () = self.shared.wake.notified() => {}
            }
            return Ok(());
        }
        tokio::select! {
            Some(ended) = self.tasks.join_next_with_id() => self.settle(ended).await,
            () = self.shared.wake.notified() => Ok(()),
        }
    }

    /// Starts jobs of `source` until `most` of them run.
    async fn start(&mut self, source: Source, most: usize) -> Result<(), S::Error> {
        let now = self.shared.clock.now();
        let of_source = self
            .running
            .values()
            .filter(|running| running.job.work.source() == source)
            .count();
        let allowed = self
            .gate(source)
            .allows(now)
            .min(most)
            .saturating_sub(of_source);
        let free = allowed.min(AT_ONCE.saturating_sub(self.running.len()));
        if free == 0 {
            return Ok(());
        }
        let except = self.except(now);
        let beyond = now + LONGEST_DELAY + MINUTE;
        let due = self.shared.store.due(source, now, beyond, &except, free);
        for job in due.await? {
            let shared = self.shared.clone();
            let work = job.work.clone();
            let task = self.tasks.spawn(async move {
                let provider = shared
                    .provider
                    .as_ref()
                    .expect("checked before the first job");
                carry_out(provider, &work).await
            });
            let round = self.gate(source).round;
            self.running.insert(task.id(), Running { job, round });
        }
        Ok(())
    }

    /// The jobs not to be started: those running, and those put off here because the store couldn't.
    fn except(&self, now: SystemTime) -> Vec<JobId> {
        let running = self.running.values().map(|running| running.job.id);
        let unkept = self
            .unkept
            .iter()
            .filter(|(_, unkept)| is_ahead(unkept.until, now, FAILED.longest));
        running.chain(unkept.map(|(id, _)| *id)).collect()
    }

    async fn next_due(&self) -> Result<SystemTime, S::Error> {
        let now = self.shared.clock.now();
        let except = self.except(now);
        let mut next = now + LOOK_AGAIN;
        for unkept in self.unkept.values().filter(|unkept| unkept.until > now) {
            next = next.min(unkept.until);
        }
        for (source, gate) in [
            (Source::Entries, &self.entries),
            (Source::Pictures, &self.pictures),
        ] {
            if let Some(due) = self.shared.store.next_due(source, &except).await? {
                next = next.min(gate.closed_at(now).map_or(due, |until| until.max(due)));
            }
        }
        // Never at once, or a store that names a job here but not as due would keep the machine busy.
        Ok(next.max(now + Duration::from_millis(100)))
    }

    async fn settle(&mut self, ended: Result<(TaskId, Answer), JoinError>) -> Result<(), S::Error> {
        let (task, answer) = match ended {
            Ok(ended) => ended,
            Err(error) => {
                let reason = format!("a fault in the lookup itself: {error}");
                error!("{reason}");
                (
                    error.id(),
                    Err(ProviderError::new(ErrorKind::Rejected, reason)),
                )
            }
        };
        let Some(Running { job, round }) = self.running.remove(&task) else {
            return Ok(());
        };
        let (now, random) = (self.shared.clock.now(), self.shared.clock.random());
        let source = job.work.source();
        match &answer {
            Err(error) if error.kind != ErrorKind::Rejected => {
                self.gate(source).close(round, error, now, random);
            }
            _ => self.gate(source).open(round),
        }
        let settled = match answer {
            // The job has no part in it and stays as it is.
            Err(error) if error.kind == ErrorKind::KeyRefused => return Ok(()),
            Err(error) => {
                debug!(
                    "job {} failed {} times: {error}",
                    job.id,
                    job.failures.saturating_add(1)
                );
                let failures = job.failures.saturating_add(1);
                Settled {
                    outcome: Outcome::Failed(error),
                    next: Some(NextTry {
                        due: now + FAILED.after(failures, random),
                        failures,
                        misses: job.misses,
                    }),
                }
            }
            Ok(outcome) => {
                let misses = job.misses.saturating_add(1);
                Settled {
                    next: is_unfinished(&job.work, &outcome).then(|| NextTry {
                        due: now + NO_MATCH.after(misses, random),
                        failures: 0,
                        misses,
                    }),
                    outcome,
                }
            }
        };
        self.keep(job.id, settled, now, random).await
    }

    /// Fails only if no outcome can be kept, as on a full disk. A single one that can't is no reason to stop.
    async fn keep(
        &mut self,
        id: JobId,
        settled: Settled,
        now: SystemTime,
        random: f64,
    ) -> Result<(), S::Error> {
        let Err(error) = self.shared.store.settle(id, settled).await else {
            self.unkept.remove(&id);
            self.unkept_in_a_row = 0;
            return Ok(());
        };
        let times = self.unkept.get(&id).map_or(0, |unkept| unkept.times) + 1;
        let until = now + FAILED.after(times, random);
        self.unkept.insert(id, Unkept { times, until });
        if times == 1 {
            self.unkept_in_a_row += 1;
            if self.unkept_in_a_row > 1 {
                return Err(error);
            }
        }
        warn!("what job {id} brought can't be kept, it is run again later: {error}");
        Ok(())
    }

    fn gate(&mut self, source: Source) -> &mut Gate {
        match source {
            Source::Entries => &mut self.entries,
            Source::Pictures => &mut self.pictures,
        }
    }
}

async fn carry_out<P: Provider, C: Clock>(provider: &Polite<P, C>, work: &Work) -> Answer {
    let outcome = match work {
        Work::Find(clues) => find(provider, clues)
            .await?
            .map(|found| Outcome::Found(Box::new(found))),
        Work::Refresh { series, .. } => match provider.latest_series(*series).await? {
            Some(mut series) => {
                fetch_episodes(provider, &mut series).await?;
                Some(Outcome::Refreshed(Box::new(series)))
            }
            None => None,
        },
        Work::Picture { id, used_as } => {
            provider.picture(id, *used_as).await?.map(Outcome::Picture)
        }
    };
    Ok(outcome.unwrap_or(Outcome::NotFound))
}

/// Whether a later answer may hold more.
fn is_unfinished(work: &Work, outcome: &Outcome) -> bool {
    match (work, outcome) {
        (Work::Refresh { episodes, .. }, Outcome::Refreshed(series)) => {
            !episodes.iter().all(|(season, episode)| {
                series.seasons.iter().any(|known| {
                    known.number == *season
                        && known.episodes.iter().any(|known| known.number == *episode)
                })
            })
        }
        (_, outcome) => *outcome == Outcome::NotFound,
    }
}

/// Whether `time` is still to come. If it is further away than the `longest` anything is put off, the clock was ahead when
/// it was noted and has been set back since, so it doesn't count.
fn is_ahead(time: SystemTime, now: SystemTime, longest: Duration) -> bool {
    time.duration_since(now)
        .is_ok_and(|wait| !wait.is_zero() && wait <= longest)
}

/// Holds back the jobs of one source while it is in trouble, so that a single one finds out when it is over.
#[derive(Default)]
struct Gate {
    /// Failures in a row.
    failures: u32,
    /// While set, no job runs before, and only one at a time after.
    closed_until: Option<SystemTime>,
    /// Counts how often the gate closed, to tell jobs begun before from the one that tries it out.
    round: u32,
}

impl Gate {
    /// How many jobs may run at `now`.
    fn allows(&self, now: SystemTime) -> usize {
        match (self.closed_until, self.closed_at(now)) {
            (None, _) => AT_ONCE,
            (_, Some(_)) => 0,
            _ => 1,
        }
    }

    /// Until when it is closed, if it is.
    fn closed_at(&self, now: SystemTime) -> Option<SystemTime> {
        self.closed_until
            .filter(|until| is_ahead(*until, now, LONGEST_PAUSE))
    }

    fn open(&mut self, round: u32) {
        if round == self.round && self.closed_until.take().is_some() {
            self.failures = 0;
            info!("the metadata provider answers again");
        }
    }

    fn close(&mut self, round: u32, error: &ProviderError, now: SystemTime, random: f64) {
        let pause = error.retry_after.unwrap_or_default().min(LONGEST_PAUSE);
        if round != self.round {
            // Others have found out before.
            self.closed_until = self.closed_at(now).max(Some(now + pause));
            return;
        }
        self.round = self.round.wrapping_add(1);
        let delay = if error.kind == ErrorKind::KeyRefused {
            error!(
                "{error}. Films and series keep their own names until the key in the settings is replaced"
            );
            KEY_REFUSED
        } else {
            self.failures = self.failures.saturating_add(1);
            if self.failures == 1 {
                warn!("the metadata provider is in trouble, lookups wait: {error}");
            }
            FAILED.after(self.failures, random)
        };
        let delay = delay.max(pause);
        debug!("the next try is in {} min: {error}", delay.as_secs() / 60);
        self.closed_until = Some(now + delay);
    }
}
