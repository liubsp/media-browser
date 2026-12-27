//! What was found, what is still to be fetched, and what follows from both when the library changes. All of it is in
//! memory; every change is noted for the file.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use media_browser_metadata::{
    Clues, Entry, EntryId, Episode, Film, Job, JobId, NextTry, Outcome, PictureId, PictureUse,
    Series, Settled, Source, Work,
};
use serde::{Deserialize, Serialize};

use super::clues::have_same_names;
use super::kept::{Change, Key, read};
use super::seen::{Seen, Subject};
use crate::artwork;
use crate::library::{Known, KnownFilm, KnownSeries, SeriesId, bare};
use crate::link::MediaId;

/// An episode missing from an entry that was fetched just now isn't there a moment later either.
pub const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// How long what is known of a series that goes on may be old.
const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// What a job is for. There is never more than one for the same.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Purpose {
    Find(Subject),
    Refresh(u64),
    Picture(PictureId, PictureUse),
}

/// The lookup of a film or series.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Find {
    /// Those of the last lookup, or of the one to come.
    pub clues: Clues,
    pub answer: Option<Answer>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    entry: EntryId,
    is_other_reading: bool,
}

/// What the pages show of the entries.
#[derive(Default)]
pub struct Shown {
    films: HashMap<MediaId, Arc<Entry>>,
    series: HashMap<SeriesId, Arc<Entry>>,
}

impl Shown {
    pub fn film(&self, id: &MediaId) -> Option<&Film> {
        match &**self.films.get(id)? {
            Entry::Film(film) => Some(film),
            Entry::Series(_) => None,
        }
    }

    pub fn series(&self, id: &SeriesId) -> Option<&Series> {
        match &**self.series.get(id)? {
            Entry::Series(series) => Some(series),
            Entry::Film(_) => None,
        }
    }

    pub fn episode(&self, id: &SeriesId, season: u16, number: u16) -> Option<&Episode> {
        episode(self.series(id)?, season, number)
    }
}

fn episode(series: &Series, season: u16, number: u16) -> Option<&Episode> {
    let season = series.seasons.iter().find(|known| known.number == season)?;
    season.episodes.iter().find(|known| known.number == number)
}

#[derive(Default)]
pub struct Plan {
    finds: HashMap<Subject, Find>,
    entries: HashMap<EntryId, Arc<Entry>>,
    jobs: HashMap<Purpose, Job>,
    last_job: JobId,
    /// What may run: the jobs of videos that are left out wait.
    awake: HashSet<Purpose>,
    /// Series found since the last look at the library.
    fresh: HashSet<u64>,
    /// Whether something was found since then, for which there may be no jobs yet.
    is_behind: bool,
    change: Change,
}

/// Who needs an entry.
#[derive(Default)]
struct Use {
    episodes: HashSet<(u16, u16)>,
    /// Whether any of them is shown.
    is_awake: bool,
    /// Whether what is missing is to be fetched, now or later.
    has_jobs: bool,
}

impl Plan {
    /// With what is kept from the last run, unless that was in another language.
    pub fn new(rows: Vec<(Key, String)>, language: &str) -> Self {
        let mut plan = Self::default();
        let is_same = rows.iter().any(|(key, content)| {
            *key == Key::Language && read::<String>(content).as_deref() == Some(language)
        });
        if !is_same {
            for (key, _) in &rows {
                plan.change.remove(key);
            }
            plan.change.put(&Key::Language, &language);
            return plan;
        }
        for (key, content) in rows {
            let is_read = match key.clone() {
                Key::Language => true,
                Key::Find(subject) => insert(&mut plan.finds, subject, read(&content)),
                Key::Entry(id) => insert(&mut plan.entries, id, read(&content).map(Arc::new)),
                Key::Job(purpose) => insert(&mut plan.jobs, purpose, read(&content)),
            };
            if !is_read {
                plan.change.remove(&key);
            }
        }
        plan.last_job = plan.jobs.values().map(|job| job.id).max().unwrap_or(0);
        plan
    }

    /// What was changed since the last call.
    pub fn take_change(&mut self) -> Change {
        std::mem::take(&mut self.change)
    }

    fn add_job(&mut self, purpose: Purpose, work: Work, due: SystemTime) {
        self.last_job += 1;
        let job = Job::new(self.last_job, work, due);
        self.change.put(&Key::Job(purpose.clone()), &job);
        self.jobs.insert(purpose, job);
    }

    fn put_find(&mut self, subject: Subject, find: Find) {
        self.change.put(&Key::Find(subject), &find);
        self.finds.insert(subject, find);
    }

    fn put_entry(&mut self, entry: Entry) {
        self.change.put(&Key::Entry(entry.id()), &entry);
        self.entries.insert(entry.id(), Arc::new(entry));
    }

    /// The entry of a subject, unless it is of the other kind: a video that seems to belong to a series is no film.
    fn entry(&self, subject: Subject) -> Option<(Answer, &Arc<Entry>)> {
        let answer = self.finds.get(&subject)?.answer?;
        let fits = matches!(
            (subject, answer.entry),
            (Subject::Video(_), EntryId::Film(_)) | (Subject::Series(_), EntryId::Series(_))
        );
        let entry = self.entries.get(&answer.entry).filter(|_| fits)?;
        Some((answer, entry))
    }

    /// Fits everything to the library as it is now. `remembers` tells whether a video that is gone may come back, and
    /// `has` whether a picture is there.
    pub fn fit(
        &mut self,
        mut seen: Seen,
        now: SystemTime,
        remembers: impl Fn(&MediaId) -> bool,
        has: impl Fn(&artwork::Key) -> bool,
    ) {
        self.is_behind = false;
        self.choose_counted(&mut seen);
        let wanted = &seen.wanted;
        let removed: Vec<Subject> = self
            .finds
            .keys()
            .filter(|subject| {
                let is_away = match subject {
                    Subject::Video(id) => !seen.present.contains(id) && remembers(id),
                    Subject::Series(_) => false,
                };
                !(wanted.contains_key(subject) || seen.hidden.contains(subject) || is_away)
            })
            .copied()
            .collect();
        for subject in removed {
            self.finds.remove(&subject);
            self.change.remove(&Key::Find(subject));
        }

        // The last job added is the first to run, so the newest video comes last.
        let mut newest_last: Vec<_> = wanted
            .iter()
            .filter(|(_, wanted)| wanted.is_ready)
            .collect();
        newest_last.sort_by_key(|(subject, wanted)| (wanted.added, purpose_order(subject)));
        for (subject, wanted) in newest_last {
            self.look_up(*subject, &wanted.clues, now);
        }

        let used: HashSet<EntryId> = self
            .finds
            .values()
            .filter_map(|find| Some(find.answer?.entry))
            .collect();
        for id in self.entries.extract_if(|id, _| !used.contains(id)) {
            self.change.remove(&Key::Entry(id.0));
        }
        self.plan_jobs(&seen, now, has);
    }

    /// A counted episode is looked up as a film once its series was looked for in vain.
    fn choose_counted(&self, seen: &mut Seen) {
        for (id, series, wanted) in std::mem::take(&mut seen.counted) {
            let (video, series) = (Subject::Video(id), Subject::Series(series));
            let Some(find) = self.finds.get(&series) else {
                continue;
            };
            let job = self.jobs.get(&Purpose::Find(series));
            let was_looked_for = job.is_none_or(|job| job.misses > 0);
            if find.answer.is_none() && (was_looked_for || self.finds.contains_key(&video)) {
                seen.wanted.insert(video, wanted);
            }
        }
    }

    fn look_up(&mut self, subject: Subject, clues: &Clues, now: SystemTime) {
        let purpose = Purpose::Find(subject);
        let before = self.finds.get(&subject);
        let answer = before.and_then(|find| find.answer);
        let answer = answer.filter(|answer| self.entries.contains_key(&answer.entry));
        // A file that now has another title was taken for a film it isn't. Any other change may lead to the same entry,
        // which stays until that is known. A series is always the same, however its files spell it.
        let named = |clues: &Clues| (clues.titles.first().map(|title| bare(title)), clues.year);
        let is_named_alike = before.is_some_and(|b| named(&b.clues) == named(clues));
        let is_series = matches!(subject, Subject::Series(_));
        let answer = answer.filter(|_| is_series || is_named_alike);
        let is_same = before.is_some_and(|find| find.clues == *clues);
        let has_job = self.jobs.contains_key(&purpose);
        if is_same && (answer.is_some() || has_job) {
            return;
        }
        // Another episode, or a better copy, makes it no other film or series.
        let stays = answer.is_some()
            && !has_job
            && before.is_some_and(|find| have_same_names(&find.clues, clues));
        let clues = clues.clone();
        self.put_find(
            subject,
            Find {
                clues: clues.clone(),
                answer,
            },
        );
        if !stays {
            self.add_job(purpose, Work::Find(clues), now);
        }
    }

    /// Adds the jobs that are missing and ends those nobody needs.
    fn plan_jobs(&mut self, seen: &Seen, now: SystemTime, has: impl Fn(&artwork::Key) -> bool) {
        let mut needed: HashSet<Purpose> = HashSet::new();
        self.awake.clear();
        let mut uses: HashMap<EntryId, Use> = HashMap::new();
        for (subject, find) in &self.finds {
            let is_awake = seen.wanted.contains_key(subject);
            let has_jobs = is_awake || seen.hidden.contains(subject);
            if has_jobs {
                needed.insert(Purpose::Find(*subject));
            }
            if is_awake {
                self.awake.insert(Purpose::Find(*subject));
            }
            if let Some((answer, _)) = self.entry(*subject) {
                let entry = uses.entry(answer.entry).or_default();
                entry.is_awake |= is_awake;
                entry.has_jobs |= has_jobs;
                entry.episodes.extend(episodes(&find.clues, answer));
            }
        }

        let fresh = std::mem::take(&mut self.fresh);
        let mut added = Vec::new();
        for (id, used) in uses.into_iter().filter(|(_, used)| used.has_jobs) {
            let entry = Arc::clone(&self.entries[&id]);
            let pictures = pictures(&entry, &used.episodes).into_iter();
            let mut purposes: Vec<Purpose> = pictures
                .filter(|(id, used_as)| !has(&picture_key(id, *used_as)))
                .map(|(id, used_as)| Purpose::Picture(id, used_as))
                .collect();
            for purpose in &purposes {
                if let Purpose::Picture(id, used_as) = purpose
                    && !self.jobs.contains_key(purpose)
                {
                    let (id, used_as) = (id.clone(), *used_as);
                    added.push((purpose.clone(), Work::Picture { id, used_as }, now));
                }
            }
            if let Entry::Series(series) = &*entry {
                let missing = used.episodes.iter().copied();
                let mut missing: Vec<_> = missing
                    .filter(|(season, number)| episode(series, *season, *number).is_none())
                    .collect();
                missing.sort_unstable();
                if !missing.is_empty() {
                    let purpose = Purpose::Refresh(series.id);
                    let is_asked_for = |job: &Job| match &job.work {
                        Work::Refresh { episodes, .. } => {
                            missing.iter().all(|episode| episodes.contains(episode))
                        }
                        _ => false,
                    };
                    if !self.jobs.get(&purpose).is_some_and(is_asked_for) {
                        let due = if fresh.contains(&series.id) {
                            now + DAY
                        } else {
                            now
                        };
                        let work = Work::Refresh {
                            series: series.id,
                            episodes: missing,
                        };
                        added.push((purpose.clone(), work, due));
                    }
                    purposes.push(purpose);
                } else if !series.has_ended {
                    let purpose = Purpose::Refresh(series.id);
                    if !self.jobs.contains_key(&purpose) {
                        let work = Work::Refresh {
                            series: series.id,
                            episodes: Vec::new(),
                        };
                        added.push((purpose.clone(), work, renewal(series, now)));
                    }
                    purposes.push(purpose);
                }
            }
            if used.is_awake {
                self.awake.extend(purposes.iter().cloned());
            }
            needed.extend(purposes);
        }
        for (purpose, _) in self.jobs.extract_if(|purpose, _| !needed.contains(purpose)) {
            self.change.remove(&Key::Job(purpose));
        }
        for (purpose, work, due) in added {
            self.add_job(purpose, work, due);
        }
    }

    /// The pictures anything found has a use for, also of videos that are away or left out.
    pub fn pictures(&self) -> HashSet<artwork::Key> {
        let mut keys = HashSet::new();
        for (subject, find) in &self.finds {
            if let Some((answer, entry)) = self.entry(*subject) {
                let pictures = pictures(entry, &episodes(&find.clues, answer).collect());
                keys.extend(
                    pictures
                        .iter()
                        .map(|(id, used_as)| picture_key(id, *used_as)),
                );
            }
        }
        keys
    }

    /// What of it the library and the pages show.
    pub fn shown(&self) -> (Known, Shown) {
        let (mut known, mut shown) = (Known::default(), Shown::default());
        let mut same: HashMap<EntryId, Vec<(SeriesId, bool)>> = HashMap::new();
        for subject in self.finds.keys() {
            // What is only remembered is in no list, and comes back with what was found.
            let Some((answer, entry)) = self.entry(*subject) else {
                continue;
            };
            match (subject, &**entry) {
                (Subject::Video(id), Entry::Film(film)) => {
                    shown.films.insert(*id, Arc::clone(entry));
                    let film = KnownFilm {
                        title: film.title.clone(),
                        year: film.year,
                        names: names(&film.title, &film.original_title, &film.other_titles),
                        people: [&film.directors[..], &film.actors].concat(),
                    };
                    known.films.insert(*id, film);
                }
                (Subject::Series(id), _) => {
                    let member = (*id, answer.is_other_reading);
                    same.entry(answer.entry).or_default().push(member);
                }
                _ => {}
            }
        }
        for (entry, members) in same {
            let entry = &self.entries[&entry];
            let (Entry::Series(series), Some(id)) = (&**entry, members.iter().map(|m| m.0).min())
            else {
                continue;
            };
            shown.series.insert(id, Arc::clone(entry));
            let titles: HashMap<_, _> = series
                .seasons
                .iter()
                .flat_map(|season| {
                    season
                        .episodes
                        .iter()
                        .map(|episode| (season.number, episode))
                })
                .filter_map(|(season, e)| Some(((season, e.number), e.title.clone()?)))
                .collect();
            let people = [&series.creators[..], &series.actors].concat();
            for (member, is_other_reading) in members {
                let series = KnownSeries {
                    id,
                    title: series.title.clone(),
                    year: series.year,
                    names: names(&series.title, &series.original_title, &series.other_titles),
                    people: people.clone(),
                    is_other_reading,
                    titles: titles.clone(),
                };
                known.series.insert(member, Arc::new(series));
            }
        }
        (known, shown)
    }

    /// Whether an answer is on its way: the job is due, was never tried, and isn't waiting for longer than `patience`.
    /// What was found just now may lead to it as well.
    pub fn is_on_its_way(&self, purpose: &Purpose, now: SystemTime, patience: Duration) -> bool {
        if self.is_behind {
            return true;
        }
        let job = self.jobs.get(purpose);
        let job = job.filter(|_| self.awake.contains(purpose));
        job.is_some_and(|job| is_untried(job) && job.due <= now && now < job.due + patience)
    }

    /// Whether the plan holds an episode of a series that was found.
    pub fn has_episode(&self, series: u64, number: (u16, u16)) -> bool {
        self.finds.values().any(|find| {
            let answer = find.answer;
            let answer = answer.filter(|answer| answer.entry == EntryId::Series(series));
            answer.is_some_and(|answer| episodes(&find.clues, answer).any(|e| e == number))
        })
    }

    pub fn was_seen(&self, subject: Subject) -> bool {
        self.finds.contains_key(&subject)
    }

    /// The jobs of `source` that may run, except some.
    fn jobs(&self, source: Source, except: &[JobId]) -> impl Iterator<Item = &Job> {
        let awake = self
            .awake
            .iter()
            .filter_map(|purpose| self.jobs.get(purpose));
        awake.filter(move |job| job.work.source() == source && !except.contains(&job.id))
    }

    pub fn due(
        &self,
        source: Source,
        now: SystemTime,
        beyond: SystemTime,
        except: &[JobId],
        limit: usize,
    ) -> Vec<Job> {
        let jobs = self.jobs(source, except);
        let mut due: Vec<&Job> = jobs
            .filter(|job| job.due <= now || job.due > beyond)
            .collect();
        due.sort_by_key(|job| match is_untried(job) {
            true => (0, None, std::cmp::Reverse(job.id)),
            false => (1, Some(job.due), std::cmp::Reverse(0)),
        });
        due.into_iter().take(limit).cloned().collect()
    }

    pub fn next_due(&self, source: Source, except: &[JobId]) -> Option<SystemTime> {
        self.jobs(source, except).map(|job| job.due).min()
    }

    pub fn job(&self, id: JobId) -> Option<(&Purpose, &Job)> {
        self.jobs.iter().find(|(_, job)| job.id == id)
    }

    /// Keeps what came of a job. A job that is no longer there was for something that is gone or has another name.
    pub fn settle(&mut self, id: JobId, settled: Settled) {
        let Some((purpose, _)) = self.job(id) else {
            return;
        };
        let purpose = purpose.clone();
        match (&purpose, settled.outcome) {
            (Purpose::Find(subject), Outcome::Found(found)) => {
                let answer = Answer {
                    entry: found.entry.id(),
                    is_other_reading: found.score.is_other_reading,
                };
                if let EntryId::Series(id) = answer.entry {
                    self.fresh.insert(id);
                }
                self.put_entry(found.entry);
                self.answer(*subject, Some(answer));
            }
            (Purpose::Find(subject), Outcome::NotFound) => self.answer(*subject, None),
            (Purpose::Refresh(_), Outcome::Refreshed(series)) => {
                self.is_behind = true;
                self.put_entry(Entry::Series(*series));
            }
            _ => {}
        }
        self.go_on(&purpose, settled.next);
    }

    fn answer(&mut self, subject: Subject, answer: Option<Answer>) {
        self.is_behind = true;
        if let Some(find) = self.finds.get(&subject).cloned() {
            self.put_find(subject, Find { answer, ..find });
        }
    }

    fn go_on(&mut self, purpose: &Purpose, next: Option<NextTry>) {
        match (next, self.jobs.get_mut(purpose)) {
            (Some(next), Some(job)) => {
                (job.due, job.failures, job.misses) = (next.due, next.failures, next.misses);
                self.change.put(&Key::Job(purpose.clone()), job);
            }
            _ => {
                self.jobs.remove(purpose);
                self.change.remove(&Key::Job(purpose.clone()));
            }
        }
    }
}

fn insert<K: std::hash::Hash + Eq, V>(all: &mut HashMap<K, V>, key: K, value: Option<V>) -> bool {
    let is_read = value.is_some();
    all.extend(value.map(|value| (key, value)));
    is_read
}

/// When to ask for a series again that goes on: the day after its next episode, when the one after that may be known.
fn renewal(series: &Series, now: SystemTime) -> SystemTime {
    let next = series.next_aired.as_deref().and_then(day);
    let after = next.map_or(now + WEEK, |next| next + 2 * DAY);
    after.clamp(now + DAY, now + WEEK)
}

/// The beginning of a `YYYY-MM-DD` in Greenwich.
pub fn day(date: &str) -> Option<SystemTime> {
    let date = time::Date::parse(date, &time::format_description::well_known::Iso8601::DATE);
    Some(date.ok()?.midnight().assume_utc().into())
}

fn is_untried(job: &Job) -> bool {
    job.failures == 0 && job.misses == 0
}

/// Any fixed order, so that jobs of files added in one go run alike every time.
fn purpose_order(subject: &Subject) -> String {
    format!("{subject:?}")
}

/// The season and number of each episode there is, in the reading that led to the entry.
fn episodes(clues: &Clues, answer: Answer) -> impl Iterator<Item = (u16, u16)> {
    let episodes = match &clues.other {
        Some(other) if answer.is_other_reading => &other.episodes,
        _ => &clues.episodes,
    };
    episodes.iter().copied()
}

/// All pictures of an entry that are shown, with stills of the episodes there are.
fn pictures(entry: &Entry, episodes: &HashSet<(u16, u16)>) -> Vec<(PictureId, PictureUse)> {
    let (poster, wide) = match entry {
        Entry::Film(film) => (&film.poster, &film.wide),
        Entry::Series(series) => (&series.poster, &series.wide),
    };
    let mut pictures = Vec::new();
    // The last job added is the first to run.
    if let Entry::Series(series) = entry {
        let stills = episodes.iter().filter_map(|(season, number)| {
            let still = episode(series, *season, *number)?.still.clone()?;
            Some((still, PictureUse::Still))
        });
        pictures.extend(stills);
    }
    pictures.extend(wide.clone().map(|id| (id, PictureUse::Wide)));
    pictures.extend(poster.clone().map(|id| (id, PictureUse::Poster)));
    pictures
}

/// Under which a fetched picture is kept.
pub fn picture_key(id: &PictureId, used_as: PictureUse) -> artwork::Key {
    let hash = blake3::hash(format!("{used_as:?} {}", id.0).as_bytes());
    artwork::Key::Fetched(hash.to_hex()[..32].to_owned())
}

/// Every name once.
fn names(title: &str, original: &str, others: &[String]) -> Vec<String> {
    let mut names = vec![title.to_owned()];
    for name in others.iter().map(String::as_str).chain([original]) {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}
