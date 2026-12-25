//! The films, series and folders in the roots. Known files are there as soon as the server starts; scans find what
//! changed since, and ffprobe reads the new ones one after the other.

mod catalogue;
mod identity;
mod probe;
mod scan;
mod scans;
mod store;
mod walk;
mod watch;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::available_parallelism;
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{broadcast, watch as latest};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;

pub use self::catalogue::{Folder, Found, Item, Season, Series, SeriesId, Subfolder, Version};
pub use self::probe::{Hdr, Technical, Track};

use self::catalogue::{Catalogue, RootState, from_nanos};
use self::identity::{Finished, Gone, Record, Sight};
use self::scan::Scanner;
pub(crate) use self::scan::version;
use self::scans::Scans;
use self::store::Writer;
use self::store::links::{self, FilmRow, RootRow};
use self::store::readings::{self, Reading, Readings};
use crate::link::MediaId;
use crate::settings::{Root, Settings};
use crate::stream::{MediaFile, MediaFiles};

/// How long the store may take to write what is left when the server stops.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);

/// How long a request for a film that isn't where it was waits for a look at the disks.
const LOOK_LIMIT: Duration = Duration::from_secs(5);

/// Something in the library changed: ask it again. A receiver that fell behind missed nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibraryChanged;

type OnDisk = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// What only tests change.
pub struct Options {
    /// How long a new or changed file has to stay the same before it counts as complete.
    pub settle: Duration,
    /// Changes in a watched folder are gathered for this long before a scan.
    pub gather: Duration,
    /// A name is looked for on PATH.
    pub ffprobe: PathBuf,
    /// How long ffprobe may take for one file.
    pub probe_limit: Duration,
    /// A disk that doesn't answer for this long counts as gone.
    pub stall: Duration,
    /// How long a film that is gone keeps its link, in case it turns up again.
    pub remember: Duration,
    /// Whether to go by inodes. A test pretends a disk without lasting ones.
    pub inodes: bool,
    /// Whether listings tell files from folders. A test pretends a disk that gives names only.
    pub typed: bool,
    /// Asked before every listing of a folder and every look at a file, on the scan's thread: a test can hold up a disk
    /// here, or let it fail.
    pub on_disk: OnDisk,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            settle: Duration::from_secs(30),
            gather: Duration::from_secs(1),
            ffprobe: "ffprobe".into(),
            probe_limit: Duration::from_secs(60),
            stall: Duration::from_secs(60),
            remember: Duration::from_secs(30 * 24 * 60 * 60),
            inodes: true,
            typed: true,
            on_disk: Box::new(|_| Ok(())),
        }
    }
}

/// Cheap to clone; all clones are one library.
#[derive(Clone)]
pub struct Library(Arc<Inner>);

struct Inner {
    catalogue: RwLock<Catalogue>,
    links: Writer<links::Change>,
    readings: Writer<readings::Change>,
    events: broadcast::Sender<LibraryChanged>,
    probes: probe::Queue,
    /// Tells the probing that there may be work.
    work: latest::Sender<()>,
    /// Of each root.
    scans: Vec<Scans>,
    tasks: Mutex<JoinSet<()>>,
}

impl Library {
    /// Returns with the files known from the last run, and goes on scanning until it is closed or the runtime ends.
    pub async fn open(settings: &Settings, options: Options) -> anyhow::Result<Self> {
        let started = Instant::now();
        let (stored, links) = links::open_links(&settings.data_dir).await?;
        let (read, readings) = readings::open_readings(&settings.data_dir).await?;
        let public_url = settings.public_url.to_string();
        if stored.public_url.as_ref() != Some(&public_url) {
            if let Some(before) = &stored.public_url {
                tracing::warn!(
                    "public_url was {before} and is now {public_url}: every film's link changes with it, so players \
                     lose the places where films stopped"
                );
            }
            links.write(links::Change {
                public_url: Some(public_url),
                ..links::Change::default()
            });
        }
        let roots = settings.roots.clone();
        let restored = spawn_blocking(move || restore(&roots, &stored, &read));
        let (catalogue, touched) = restored.await??;
        tracing::info!(
            "{} videos known from before, ready in {:?}",
            catalogue.items.len(),
            started.elapsed()
        );

        let inner = Arc::new(Inner {
            catalogue: RwLock::new(catalogue),
            links,
            readings,
            events: broadcast::channel(16).0,
            probes: probe::Queue::default(),
            work: latest::channel(()).0,
            scans: settings.roots.iter().map(|_| Scans::default()).collect(),
            tasks: Mutex::default(),
        });
        inner.settle(inner.write(), touched);
        let options = Arc::new(options);
        let interval = Duration::from_secs(60 * u64::from(settings.scan_interval_minutes));
        let mut tasks = JoinSet::new();
        for (index, root) in settings.roots.iter().enumerate() {
            let (inner, options) = (Arc::clone(&inner), Arc::clone(&options));
            let scanner = Scanner::new(inner, options, index, root.clone());
            tasks.spawn(scans::keep_scanning(scanner, interval));
        }
        for _ in 0..probe::AT_ONCE {
            let work = inner.work.subscribe();
            tasks.spawn(probe::keep_probing(
                Arc::clone(&inner),
                Arc::clone(&options),
                work,
            ));
        }
        *inner.tasks.lock().unwrap_or_else(PoisonError::into_inner) = tasks;
        Ok(Self(inner))
    }

    /// Stops scanning, ends running ffprobes and writes what is left. The library still answers afterwards.
    pub async fn close(&self) {
        let mut tasks = {
            let mut tasks = self.0.tasks.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *tasks)
        };
        tasks.shutdown().await;
        let written = async { tokio::join!(self.0.links.close(), self.0.readings.close()) };
        if timeout(CLOSE_LIMIT, written).await.is_err() {
            tracing::warn!("the library's last changes couldn't be written in time");
        }
    }

    /// Scans every root now and returns when all are done and none has to be looked at again to tell where films went. A
    /// hanging disk can put that off for good.
    pub async fn rescan(&self) {
        for scans in &self.0.scans {
            scans.ask();
        }
        self.answers().await;
    }

    /// Films and videos of unknown kind, by title.
    pub fn films(&self) -> Vec<Arc<Item>> {
        catalogue::films(&self.items())
    }

    pub fn series(&self) -> Vec<Series> {
        catalogue::series(&self.items(), None)
    }

    pub fn series_by_id(&self, id: &SeriesId) -> Option<Series> {
        catalogue::series(&self.items(), Some(*id)).pop()
    }

    /// Any video, extras included. An episode comes with its series' name and id, its season and its numbers. This is
    /// one look into a table, so asking for many ids one by one is fine.
    pub fn item(&self, id: &MediaId) -> Option<Arc<Item>> {
        let catalogue = self.0.read();
        catalogue.items.get(&catalogue.film(id)?).cloned()
    }

    /// The films and episodes seen last, the newest first; of each series only its newest episode.
    pub fn recently_added(&self, limit: usize) -> Vec<Arc<Item>> {
        catalogue::recently_added(&self.items(), limit)
    }

    /// `path` begins with a root's name; an empty one gives the list of roots. `None` if no video lies there.
    pub fn folder(&self, path: &str) -> Option<Folder> {
        self.0.read().folder(path)
    }

    /// What holds every word of `text`, ignoring case and accents.
    pub fn search(&self, text: &str) -> Found {
        catalogue::search(&self.items(), text)
    }

    pub fn events(&self) -> broadcast::Receiver<LibraryChanged> {
        self.0.events.subscribe()
    }

    /// Taken out first, so that sorting holds up nobody.
    fn items(&self) -> Vec<Arc<Item>> {
        self.0.read().items.values().cloned().collect()
    }
}

impl MediaFiles for Library {
    fn file(&self, id: &MediaId) -> Option<MediaFile> {
        let item = self.item(id)?;
        let mut others = item.other_links.iter();
        let other = others.find(|(other, _)| other == id);
        Some(MediaFile {
            path: item.path.clone(),
            link_name: other.map_or(&item.link_name, |(_, name)| name).clone(),
            version: item.version,
            is_available: item.available,
        })
    }

    fn look_for<'a>(&'a self, id: &'a MediaId) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {
            // A disk that hangs may never answer.
            let _ = timeout(LOOK_LIMIT, self.look(id)).await;
        })
    }
}

impl Library {
    /// First where the film was, then in the other roots.
    async fn look(&self, id: &MediaId) {
        let place = || self.item(id).map(|item| (item.path.clone(), item.version));
        let before = place();
        let roots: (Vec<usize>, Vec<usize>) = {
            let catalogue = self.0.read();
            let Some(film) = catalogue.film(id) else {
                return;
            };
            let root = catalogue.items.get(&film).map(|item| item.root_index);
            let roots = 0..catalogue.roots.len();
            roots
                .filter(|index| catalogue.roots[*index].available)
                .partition(|index| Some(*index) == root)
        };
        for roots in [roots.0, roots.1] {
            // Side by side, so that none waits for another that hangs.
            let mut looks = JoinSet::new();
            for root in roots {
                let inner = Arc::clone(&self.0);
                looks.spawn(async move { inner.scans[root].look().await });
            }
            while looks.join_next().await.is_some() {
                let now = place();
                if now.is_some() && now != before {
                    return;
                }
            }
        }
        // What was found may have raised a question about another root.
        self.answers().await;
    }

    /// Waits until every scan that anyone asked for is done, and those that they asked for.
    async fn answers(&self) {
        for scans in self.0.scans.iter().cycle() {
            scans.wait_for(scans.asked()).await;
            if self
                .0
                .scans
                .iter()
                .all(|scans| scans.is_done(scans.asked()))
            {
                return;
            }
        }
    }
}

impl Inner {
    fn read(&self) -> RwLockReadGuard<'_, Catalogue> {
        self.catalogue
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Catalogue> {
        self.catalogue
            .write()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn announce(&self) {
        let _ = self.events.send(LibraryChanged);
    }

    /// Files that are no known film.
    fn add(&self, items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        let mut catalogue = self.write();
        let mut done = Finished::default();
        for item in items {
            catalogue.add(item, &mut done);
        }
        self.settle(catalogue, done);
    }

    /// What ffprobe read of a file, or `None` where it couldn't.
    fn probed(&self, probed: &Item, technical: Option<Technical>) {
        let mut catalogue = self.write();
        let item = catalogue.items.get_mut(&probed.id);
        // Another version of the file is read again.
        let Some(item) = item.filter(|item| item.version == probed.version) else {
            return;
        };
        let item = Arc::make_mut(item);
        item.technical = technical.map(Arc::new);
        item.probed = true;
        self.readings.write(readings::Change {
            put: Reading::new(&item.record()).into_iter().collect(),
            ..readings::Change::default()
        });
        drop(catalogue);
        self.announce();
    }

    /// The end of a whole scan of a root.
    fn scanned(&self, root: usize, sight: Sight, remember: Duration) {
        let mut catalogue = self.write();
        let was_available = catalogue.roots[root].available;
        let (folder, videos) = (sight.folder, sight.files.len());
        let done = catalogue.finish_scan(root, sight, remember);
        let state = &mut catalogue.roots[root];
        if state.available {
            // An empty root may be a disk that isn't mounted yet: its first films are still to come.
            if state.folder != Some(folder) && videos > 0 {
                if state.folder.is_none() {
                    tracing::info!("the root {:?} was scanned: {videos} videos", state.name);
                }
                state.folder = Some(folder);
                self.links.write(links::Change {
                    root: Some(RootRow {
                        name: state.name.clone(),
                        device: folder.0 as i64,
                        inode: folder.1 as i64,
                    }),
                    ..links::Change::default()
                });
            }
            if !was_available {
                tracing::info!("the root {:?} is back", state.name);
            }
        } else if was_available {
            tracing::warn!(
                "the root {:?} is not the folder it was and holds none of its films, as if its disk weren't mounted: \
                 its entries stay",
                state.name
            );
        }
        self.settle(catalogue, done);
        self.probes.scanned(root);
        self.work.send_replace(());
    }

    /// Its entries stay, marked unavailable.
    fn root_gone(&self, root: usize, reason: &str) {
        let mut catalogue = self.write();
        let was_available = catalogue.roots[root].available;
        let done = catalogue.root_gone(root);
        if was_available {
            let name = &catalogue.roots[root].name;
            tracing::warn!("the root {name:?} is not available, its entries stay: {reason}");
        }
        self.settle(catalogue, done);
    }

    /// Stores what was done and tells everyone. The catalogue is still locked while it is stored, so that changes are
    /// written in the order they were made.
    fn settle(&self, catalogue: RwLockWriteGuard<'_, Catalogue>, done: Finished) {
        let has_new = !done.touched.is_empty();
        if has_new {
            let mut links = links::Change::default();
            let mut readings = readings::Change::default();
            for id in done.touched {
                let (record, gone) = if let Some(item) = catalogue.items.get(&id) {
                    (&item.record(), None)
                } else if let Some(gone) = catalogue.gone.get(&id) {
                    (&gone.record, Some(gone.since))
                } else {
                    links.remove.push(id);
                    readings.remove.push(id);
                    continue;
                };
                links.put.push(FilmRow::new(record, gone));
                readings.put.extend(Reading::new(record));
            }
            self.links.write(links);
            self.readings.write(readings);
        }
        drop(catalogue);
        for root in done.ask {
            self.scans[root].ask();
        }
        if done.changed {
            self.announce();
        }
        if has_new {
            self.work.send_replace(());
        }
    }
}

/// The catalogue as the store knew it, and what isn't stored that way. The films of a root that isn't in the settings any
/// more count as gone from now on, so that they are recognised under another root's name.
fn restore(
    roots: &[Root],
    stored: &links::Stored,
    read: &Readings,
) -> anyhow::Result<(Catalogue, Finished)> {
    let now = SystemTime::now();
    let state = |root: &Root| {
        let row = stored.roots.iter().find(|row| row.name == root.name);
        RootState {
            name: root.name.clone(),
            available: true,
            folder: row.map(|row| (row.device as u64, row.inode as u64)),
            paths: HashMap::new(),
            looked: None,
            off_since: None,
            waits: false,
        }
    };
    let mut catalogue = Catalogue {
        is_new: stored.films.is_empty(),
        roots: roots.iter().map(state).collect(),
        items: HashMap::new(),
        gone: HashMap::new(),
        others: HashMap::new(),
        by_size: HashMap::new(),
    };
    let mut touched = Finished::default();

    let mut films = Vec::new();
    for row in &stored.films {
        let mut record = row.record()?;
        read.complete(&mut record);
        films.push((record, row.gone.map(from_nanos)));
    }
    // Two films can't lie at one place: only the one that came last can be there.
    films.sort_by_key(|(film, _)| (std::cmp::Reverse(film.appeared), film.id));
    let mut places = HashSet::new();
    let mut present = Vec::new();
    for (record, gone) in films {
        let root = roots.iter().position(|root| root.name == *record.root);
        match (root, gone) {
            (Some(index), None) if places.insert((index, record.inside.clone())) => {
                present.push((index, record));
            }
            (_, gone) => {
                if gone.is_none() {
                    touched.touched.insert(record.id);
                }
                catalogue.index(&record);
                let gone = Gone {
                    since: gone.unwrap_or(now),
                    seen: None,
                    record,
                };
                catalogue.gone.insert(gone.record.id, gone);
            }
        }
    }
    // Names are read again at every start, so that a better recogniser takes effect. It is the slow part.
    let threads = available_parallelism().map_or(1, usize::from);
    let share = present.len().div_ceil(threads).max(1);
    let restore =
        |(index, record): &(usize, Record)| Item::new((*index, &roots[*index]), record.clone());
    let items: Vec<Item> = std::thread::scope(|scope| {
        let parts: Vec<_> = present
            .chunks(share)
            .map(|part| scope.spawn(move || part.iter().map(restore).collect::<Vec<_>>()))
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap_or_default())
            .collect()
    });
    let mut unchanged = Finished::default();
    for item in items {
        catalogue.insert(item, &mut unchanged);
    }
    Ok((catalogue, touched))
}
