//! Simulated time and a store of jobs in memory, for tests in which weeks pass.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use media_browser_metadata::*;
use tokio::sync::watch;

struct Now {
    time: SystemTime,
    /// How far time may run.
    until: SystemTime,
    /// Whether the lookups wait for something after `until`.
    is_idle: bool,
    /// By how much the clock was set back so far.
    set_back: Duration,
}

/// Time that jumps to whatever is waited for, up to where the test lets it.
#[derive(Clone)]
pub struct SimClock(Arc<watch::Sender<Now>>);

impl SimClock {
    pub fn new() -> Self {
        let time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        Self(Arc::new(watch::Sender::new(Now {
            time,
            until: time,
            is_idle: false,
            set_back: Duration::ZERO,
        })))
    }

    /// Corrects a clock that is ahead. Who sleeps goes on for as long as before.
    pub fn set_back(&self, by: Duration) {
        self.0.send_modify(|now| {
            now.time -= by;
            now.until = now.time;
            now.set_back += by;
            now.is_idle = false;
        });
    }

    /// Lets time run, until everything that falls within it is done.
    pub async fn advance(&self, time: Duration) {
        self.0.send_modify(|now| {
            now.until = now.until.max(now.time) + time;
            now.is_idle = false;
        });
        let idle = async {
            self.0
                .subscribe()
                .wait_for(|now| now.is_idle)
                .await
                .map(|_| ())
        };
        // Only for a fault that would keep the test waiting for ever.
        tokio::time::timeout(Duration::from_secs(300), idle)
            .await
            .expect("the lookups come to rest")
            .unwrap();
    }
}

struct Waiting<'a>(&'a SimClock);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.0.send_modify(|now| now.is_idle = false);
    }
}

impl Clock for SimClock {
    fn now(&self) -> SystemTime {
        self.0.borrow().time
    }

    async fn sleep_until(&self, time: SystemTime) {
        let mut changes = self.0.subscribe();
        let _waiting = Waiting(self);
        let set_back = self.0.borrow().set_back;
        loop {
            let time = time - (self.0.borrow().set_back - set_back);
            let is_over = {
                let now = self.0.borrow();
                // The short pauses between requests are no reason to stop in the middle of a job.
                time <= now.until.max(now.time + Duration::from_secs(1))
            };
            if is_over {
                self.0.send_modify(|now| now.time = now.time.max(time));
                tokio::task::yield_now().await;
                return;
            }
            let until = self.0.borrow().until;
            self.0.send_modify(|now| {
                now.time = now.time.max(now.until);
                now.is_idle = true;
            });
            changes.wait_for(|now| now.until != until).await.unwrap();
        }
    }

    fn random(&self) -> f64 {
        0.5
    }
}

#[derive(Default)]
struct Kept {
    jobs: BTreeMap<JobId, Job>,
    last: JobId,
    outcomes: Vec<(JobId, Outcome)>,
    /// How many outcomes can't be kept from now on.
    refusals: usize,
    /// The job whose outcome can never be kept.
    unkept: Option<JobId>,
}

/// Keeps the jobs, each written and read back as a database would, and what became of them.
#[derive(Clone, Default)]
pub struct Jobs(Arc<Mutex<Kept>>);

impl Jobs {
    pub fn add(&self, work: Work, now: SystemTime) -> JobId {
        let mut kept = self.0.lock().unwrap();
        kept.last += 1;
        let job = Job::new(kept.last, work, now);
        kept.jobs.insert(job.id, written(&job));
        job.id
    }

    pub fn remove(&self, id: JobId) {
        self.0.lock().unwrap().jobs.remove(&id);
    }

    pub fn waiting(&self) -> Vec<Job> {
        self.0.lock().unwrap().jobs.values().cloned().collect()
    }

    /// Lets the next outcomes get lost, as on a full disk.
    pub fn refuse(&self, outcomes: usize) {
        self.0.lock().unwrap().refusals = outcomes;
    }

    /// Never keeps an outcome of this job.
    pub fn refuse_always(&self, id: JobId) {
        self.0.lock().unwrap().unkept = Some(id);
    }

    /// What was found so far, by job.
    pub fn found(&self) -> Vec<(JobId, String)> {
        let kept = self.0.lock().unwrap();
        let found = kept
            .outcomes
            .iter()
            .filter_map(|(id, outcome)| match outcome {
                Outcome::Found(found) => Some((*id, found.entry.title().to_owned())),
                _ => None,
            });
        found.collect()
    }

    pub fn take_outcomes(&self) -> Vec<(JobId, Outcome)> {
        std::mem::take(&mut self.0.lock().unwrap().outcomes)
    }
}

impl JobStore for Jobs {
    type Error = String;

    async fn due(
        &self,
        source: Source,
        now: SystemTime,
        beyond: SystemTime,
        except: &[JobId],
        limit: usize,
    ) -> Result<Vec<Job>, String> {
        let kept = self.0.lock().unwrap();
        let mut due: Vec<&Job> = kept.jobs.values().collect();
        due.retain(|job| {
            job.work.source() == source
                && (job.due <= now || job.due > beyond)
                && !except.contains(&job.id)
        });
        due.sort_by_key(|job| {
            let is_retry = job.failures + job.misses > 0;
            (
                is_retry,
                if is_retry {
                    job.id
                } else {
                    JobId::MAX - job.id
                },
            )
        });
        Ok(due.into_iter().take(limit).cloned().collect())
    }

    async fn next_due(
        &self,
        source: Source,
        except: &[JobId],
    ) -> Result<Option<SystemTime>, String> {
        let kept = self.0.lock().unwrap();
        let of_source = kept
            .jobs
            .values()
            .filter(|job| job.work.source() == source && !except.contains(&job.id));
        Ok(of_source.map(|job| job.due).min())
    }

    async fn settle(&self, id: JobId, settled: Settled) -> Result<(), String> {
        let mut kept = self.0.lock().unwrap();
        if kept.unkept == Some(id) {
            return Err("a constraint failed".to_owned());
        }
        if kept.refusals > 0 {
            kept.refusals -= 1;
            return Err("the disk is full".to_owned());
        }
        let Some(mut job) = kept.jobs.get(&id).cloned() else {
            return Ok(());
        };
        if let Some(next) = settled.next {
            job.due = next.due;
            job.failures = next.failures;
            job.misses = next.misses;
            kept.jobs.insert(id, written(&job));
        } else {
            kept.jobs.remove(&id);
        }
        kept.outcomes.push((id, settled.outcome));
        Ok(())
    }
}

fn written(job: &Job) -> Job {
    serde_json::from_str(&serde_json::to_string(job).unwrap()).unwrap()
}
