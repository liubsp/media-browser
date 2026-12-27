//! Descriptions and pictures from TMDB. It looks up what is in the library, keeps what it finds in the data folder, and
//! tells the library and the pages. Without a key nothing is asked and everything else works.

mod clues;
mod kept;
mod plan;
mod seen;

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use media_browser_metadata::{
    Episode, Job, JobId, JobStore, Lookups, NextTry, Outcome, PictureId, PictureUse, Settled,
    Source, SystemClock, TMDB_API, Tmdb,
};
use media_browser_names::Recognised;
use tokio::sync::Notify;
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{sleep, timeout};

pub use self::plan::{DAY, Shown, day};
use self::plan::{Plan, Purpose, picture_key};
use self::seen::{Seen, Subject};
use crate::artwork::{self, Artwork, Chosen, KeepError, Key};
use crate::library::{Item, Library, Series};
use crate::settings::Settings;
use crate::store::Writer;

/// Changes of the library come in crowds.
const GATHER: Duration = Duration::from_millis(200);

/// A picture that is broken may be replaced some day.
const BROKEN: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the last changes may take to be written at the end.
const CLOSE_LIMIT: Duration = Duration::from_secs(5);

/// What only tests change.
#[derive(Clone, Debug)]
pub struct Options {
    /// Where TMDB is.
    pub tmdb: String,
    /// How long a video waits for a picture from TMDB before a frame is taken from it.
    pub patience: Duration,
    pub artwork: artwork::Options,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tmdb: TMDB_API.to_owned(),
            patience: Duration::from_secs(120),
            artwork: artwork::Options::default(),
        }
    }
}

/// The pictures to be taken out of a video.
pub struct WantedPictures {
    /// In this order; the next one only if the one before can't be had.
    pub keys: Vec<Key>,
    /// Whether to look again soon, because a better picture may arrive.
    pub is_waiting: bool,
}

/// Cheap to clone; all clones are one.
#[derive(Clone)]
pub struct Metadata(Arc<Inner>);

struct Inner {
    library: Library,
    plan: Mutex<Plan>,
    shown: RwLock<Arc<Shown>>,
    writer: Writer<kept::Change>,
    artwork: Arc<Artwork>,
    /// A lookup brought something.
    found: Notify,
    has_provider: bool,
    patience: Duration,
    tasks: Mutex<JoinSet<()>>,
}

impl Metadata {
    /// Returns with what is known from the last run, and goes on until it is closed or the runtime ends.
    pub async fn open(
        settings: &Settings,
        library: Library,
        options: Options,
    ) -> anyhow::Result<Self> {
        let (rows, writer) = kept::open(&settings.data_dir).await?;
        let data_dir: PathBuf = settings.data_dir.clone();
        let artwork = spawn_blocking(move || Artwork::open(&data_dir)).await?;
        let artwork = artwork.context("cannot open the folder of the artwork")?;
        let provider = settings.tmdb_key.as_ref().and_then(|key| {
            let provider = Tmdb::new(&key.0, &settings.language, &options.tmdb);
            let failed = |error| tracing::error!("nothing can be looked up at TMDB: {error}");
            provider.map_err(failed).ok()
        });
        let metadata = Self(Arc::new(Inner {
            library,
            plan: Mutex::new(Plan::new(rows, &settings.language)),
            shown: RwLock::default(),
            writer,
            artwork: Arc::new(artwork),
            found: Notify::new(),
            has_provider: provider.is_some(),
            patience: options.patience,
            tasks: Mutex::default(),
        }));
        metadata.fit().await;

        let lookups = Lookups::new(Store(metadata.clone()), provider, SystemClock);
        let mut tasks = JoinSet::new();
        tasks.spawn(metadata.clone().keep_fitting(lookups.clone()));
        tasks.spawn(async move { lookups.run().await });
        tasks.spawn(artwork::keep_making(
            metadata.0.library.clone(),
            metadata.clone(),
            options.artwork,
        ));
        *metadata
            .0
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = tasks;
        Ok(metadata)
    }

    /// Ends lookups and running ffmpegs, and writes what is left.
    pub async fn close(&self) {
        let mut tasks = {
            let mut tasks = self.0.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *tasks)
        };
        tasks.shutdown().await;
        if timeout(CLOSE_LIMIT, self.0.writer.close()).await.is_err() {
            tracing::warn!("the last descriptions couldn't be written in time");
        }
    }

    /// Whether pages may show what came from TMDB.
    pub fn has_provider(&self) -> bool {
        self.0.has_provider
    }

    async fn keep_fitting(self, lookups: Lookups<Store, Tmdb, SystemClock>) {
        let mut events = self.0.library.events();
        loop {
            self.fit().await;
            lookups.wake();
            self.0.artwork.wake();
            tokio::select! {
                _ = events.recv() => {}
                () = self.0.found.notified() => {}
            }
            sleep(GATHER).await;
            events = events.resubscribe();
        }
    }

    /// Fits lookups and what is shown to the library as it is now.
    async fn fit(&self) {
        let metadata = self.clone();
        let fitted = spawn_blocking(move || {
            let inner = &*metadata.0;
            let seen = Seen::new(&inner.library);
            let mut plan = inner.plan();
            let remembers = |id: &_| inner.library.remembers(id);
            let has = |key: &Key| inner.artwork.get(key).is_some();
            plan.fit(seen, SystemTime::now(), remembers, has);
            let (known, shown) = plan.shown();
            let pictures = plan.pictures();
            inner.write(&mut plan);
            *inner.shown.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(shown);
            inner.library.set_known(known);
            drop(plan);
            inner.artwork.retain(|key| match key {
                Key::Cover(id) | Key::Frame(id) => remembers(id),
                Key::Fetched(_) => pictures.contains(key),
            });
        });
        if let Err(error) = fitted.await {
            tracing::error!("what TMDB tells can't be fitted to the library: {error}");
        }
    }

    pub(crate) fn artwork(&self) -> &Arc<Artwork> {
        &self.0.artwork
    }

    /// What the pages show of the entries found.
    pub fn shown(&self) -> Arc<Shown> {
        Arc::clone(&self.0.shown.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The best pictures of a video, for its page or tile.
    pub fn art_of(&self, item: &Item) -> Chosen {
        let keys = self.keys_of(&self.shown(), item).into_iter();
        let has_frames = item.technical.as_ref().is_some_and(|t| t.has_frames());
        self.choose(keys.chain(has_frames.then_some(Key::Frame(item.id))))
    }

    /// The best pictures of a series, else those of its first episode that has any.
    pub fn art_of_series(&self, series: &Series) -> Chosen {
        let shown = self.shown();
        let entry = shown.series(&series.id);
        let poster = entry.and_then(|entry| entry.poster.as_ref());
        let wide = entry.and_then(|entry| entry.wide.as_ref());
        let own = [
            poster.map(|id| picture_key(id, PictureUse::Poster)),
            wide.map(|id| picture_key(id, PictureUse::Wide)),
        ];
        let own = self.choose(own.into_iter().flatten());
        if own.poster.is_some() && own.wide.is_some() {
            return own;
        }
        // The specials come last.
        let seasons = series.seasons.iter();
        let (specials, seasons): (Vec<_>, Vec<_>) = seasons.partition(|season| season.number == 0);
        let episodes = seasons
            .into_iter()
            .chain(specials)
            .flat_map(|s| &s.episodes);
        let mut arts = episodes.map(|episode| self.art_of(episode));
        let first = arts.find(|art| !art.is_empty()).unwrap_or_default();
        Chosen {
            poster: own.poster.or(first.poster),
            wide: own.wide.or(first.wide),
        }
    }

    fn choose(&self, keys: impl Iterator<Item = Key>) -> Chosen {
        Chosen::of(keys.filter_map(|key| self.0.artwork.find(key)))
    }

    /// Its cover and what TMDB has, the best first.
    fn keys_of(&self, shown: &Shown, item: &Item) -> Vec<Key> {
        let has_cover = item.technical.as_ref().is_some_and(|t| t.cover.is_some());
        let mut keys: Vec<Key> = has_cover
            .then_some(Key::Cover(item.id))
            .into_iter()
            .collect();
        if let Some(film) = shown.film(&item.id) {
            let poster = film.poster.as_ref();
            keys.extend(poster.map(|id| picture_key(id, PictureUse::Poster)));
            let wide = film.wide.as_ref();
            keys.extend(wide.map(|id| picture_key(id, PictureUse::Wide)));
        }
        keys.extend(still(shown, item).map(|id| picture_key(id, PictureUse::Still)));
        keys
    }

    /// The pictures still to be taken out of a video: its cover, and a frame where no other wide picture is or is on its
    /// way.
    pub(crate) fn wanted(&self, item: &Item) -> WantedPictures {
        let artwork = &self.0.artwork;
        let is_there = |key: &Key| {
            let stored = artwork.get(key);
            stored.is_some_and(|stored| stored.is_of(key, &item.version))
        };
        let technical = item.technical.as_ref();
        let has_cover = technical.is_some_and(|t| t.cover.is_some());
        let shown = self.shown();
        let mut wanted = WantedPictures {
            keys: Vec::new(),
            is_waiting: false,
        };
        let cover = Key::Cover(item.id);
        if has_cover && !is_there(&cover) {
            wanted.keys.push(cover);
        }
        let frame = Key::Frame(item.id);
        let has_frames = technical.is_some_and(|t| t.has_frames());
        let better = self.choose(self.keys_of(&shown, item).into_iter());
        if better.wide.is_some() || !has_frames || is_there(&frame) {
            return wanted;
        }
        wanted.is_waiting = self.is_wide_on_its_way(item);
        if !wanted.is_waiting {
            wanted.keys.push(frame);
        }
        wanted
    }

    fn is_wide_on_its_way(&self, item: &Item) -> bool {
        if !self.0.has_provider {
            return false;
        }
        // What is shown fits the plan only while nobody else has it.
        let plan = self.0.plan();
        let shown = &self.shown();
        let picture = match shown.film(&item.id) {
            Some(film) => film.wide.as_ref().map(|id| (id, PictureUse::Wide)),
            None => still(shown, item).map(|id| (id, PictureUse::Still)),
        };
        let patience = self.0.patience;
        let is_on_its_way = |purpose| plan.is_on_its_way(&purpose, SystemTime::now(), patience);
        if let Some((id, used_as)) = picture {
            return is_on_its_way(Purpose::Picture(id.clone(), used_as));
        }
        if let Some(series) = item.series.and_then(|id| shown.series(&id)) {
            // One that came after its series was found is told of once the series is fetched again.
            let is_new = number(item).is_some_and(|number| !plan.has_episode(series.id, number));
            return episode(shown, item).is_none()
                && (is_new || is_on_its_way(Purpose::Refresh(series.id)));
        }
        let is_known = shown.film(&item.id).is_some();
        let subject = item.series.map_or(Subject::Video(item.id), Subject::Series);
        !is_known && (!plan.was_seen(subject) || is_on_its_way(Purpose::Find(subject)))
    }
}

/// Of the first of its episodes.
fn still<'a>(shown: &'a Shown, item: &Item) -> Option<&'a PictureId> {
    episode(shown, item)?.still.as_ref()
}

fn episode<'a>(shown: &'a Shown, item: &Item) -> Option<&'a Episode> {
    let (season, number) = number(item)?;
    shown.episode(&item.series?, season, number)
}

/// Its season, and the first of its episodes.
fn number(item: &Item) -> Option<(u16, u16)> {
    match &item.recognised {
        Recognised::Episode {
            season, episodes, ..
        } => Some((*season, *episodes.first()?)),
        _ => None,
    }
}

impl Inner {
    fn plan(&self) -> MutexGuard<'_, Plan> {
        self.plan.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, plan: &mut Plan) {
        let change = plan.take_change();
        if !change.is_empty() {
            self.writer.write(change);
        }
    }
}

/// Gives the lookup its jobs.
struct Store(Metadata);

impl JobStore for Store {
    type Error = io::Error;

    async fn due(
        &self,
        source: Source,
        now: SystemTime,
        beyond: SystemTime,
        except: &[JobId],
        limit: usize,
    ) -> io::Result<Vec<Job>> {
        Ok(self.0.0.plan().due(source, now, beyond, except, limit))
    }

    async fn next_due(&self, source: Source, except: &[JobId]) -> io::Result<Option<SystemTime>> {
        Ok(self.0.0.plan().next_due(source, except))
    }

    async fn settle(&self, id: JobId, mut settled: Settled) -> io::Result<()> {
        let inner = &self.0.0;
        if let Outcome::Picture(bytes) = &mut settled.outcome {
            let (key, misses) = match inner.plan().job(id) {
                Some((Purpose::Picture(id, used_as), job)) => {
                    (picture_key(id, *used_as), job.misses)
                }
                _ => return Ok(()),
            };
            let (artwork, bytes) = (Arc::clone(&inner.artwork), std::mem::take(bytes));
            let kept = spawn_blocking(move || artwork.keep(&key, None, &bytes));
            match kept.await.map_err(io::Error::other)? {
                Ok(()) => {}
                Err(KeepError::Disk(error)) => return Err(error),
                Err(KeepError::Broken(error)) => {
                    tracing::warn!("a picture from TMDB is broken: {error}");
                    settled.next = Some(NextTry {
                        due: SystemTime::now() + BROKEN,
                        failures: 0,
                        misses: misses.saturating_add(1),
                    });
                }
            }
        }
        let is_picture = matches!(settled.outcome, Outcome::Picture(_));
        let mut plan = inner.plan();
        plan.settle(id, settled);
        inner.write(&mut plan);
        drop(plan);
        if !is_picture {
            inner.found.notify_one();
        }
        inner.artwork.wake();
        Ok(())
    }
}
