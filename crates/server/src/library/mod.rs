//! The films, series and folders in the roots. Known files are there as soon as the server starts; scans find what
//! changed since, and ffprobe reads the new ones one after the other.

mod catalogue;
mod identity;
mod ignored;
mod known;
pub(crate) mod probe;
pub(crate) mod reading;
mod replaced;
mod scan;
mod scans;
mod store;
mod tables;
mod walk;
mod watch;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::Metadata;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::available_parallelism;
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{broadcast, watch as latest};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;

pub(crate) use self::catalogue::bare;
pub use self::catalogue::{Folder, Found, Item, Season, Series, SeriesId, Subfolder, Version};
pub use self::known::{Known, KnownFilm, KnownSeries};
pub use self::probe::{Hdr, Light, Technical, Track};

use self::catalogue::{Catalogue, RootState, from_nanos};
use self::identity::{Finished, Gone, Record, Sight};
use self::ignored::Rules;
use self::scan::Scanner;
pub(crate) use self::scan::version;
use self::scans::Scans;
use self::store::links::{self, RootRow, VideoRow};
use self::store::readings::{self, Reading, Readings};
use crate::disk::Disk;
use crate::link::MediaId;
use crate::settings::{Root, Settings};
use crate::store::Writer;
use crate::stream::{MediaFile, MediaFiles};

/// How long the store may take to write what is left when the server stops.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);

/// How long a request for a video that isn't where it was waits for a look at the disks.
const LOOK_LIMIT: Duration = Duration::from_secs(5);

/// How many threads requests and ffprobe's checks may take of each root, where each waits for the disk.
const REQUESTS_AT_ONCE: usize = 8;

/// Something in the library changed: ask it again. A receiver that fell behind missed nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibraryChanged;

/// What a scan that somebody asked for found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Looked {
    /// How many videos there are that weren't, and how many aren't any more. One that moved is neither.
    pub came: usize,
    pub went: usize,
    /// The names of the roots whose disk didn't answer or is gone.
    pub silent: Vec<String>,
}

type NodeOf = Box<dyn Fn(&Metadata) -> Option<(u64, u64)> + Send + Sync>;
type OnDisk = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

/// What only tests change.
pub struct Options {
    /// How long a new or changed file has to stay the same before it counts as complete.
    pub settle: Duration,
    /// Changes in a watched folder are gathered for this long before a scan.
    pub gather: Duration,
    /// A name is looked for on PATH.
    pub ffprobe: PathBuf,
    /// A minute of the schedule by which files are tried again that can't be read.
    pub minute: Duration,
    /// How long ffprobe may take for a file at its first try, so that files on which it hangs hold up others shortly.
    pub first_probe_limit: Duration,
    /// The same later.
    pub probe_limit: Duration,
    /// The least time between two scans because somebody opens the library.
    pub between_visits: Duration,
    /// How often a root's `.mediaignore` is looked at.
    pub between_rules: Duration,
    /// A disk that doesn't answer for this long counts as gone.
    pub stall: Duration,
    /// How long a video that is gone keeps its link, in case it turns up again.
    pub remember: Duration,
    /// The device and inode of a file. A test pretends a disk without lasting inodes, or with another device number.
    pub node: NodeOf,
    /// Whether listings tell files from folders. A test pretends a disk that gives names only.
    pub typed: bool,
    /// Asked before every listing of a folder and every look at a file, on the scan's thread: a test can hold up a disk
    /// here, or let it fail.
    pub on_disk: OnDisk,
    /// Called before a request or a check for ffprobe reads a file, on its thread.
    pub on_request: Arc<dyn Fn(&Path) + Send + Sync>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            settle: Duration::from_secs(10),
            gather: Duration::from_secs(1),
            ffprobe: "ffprobe".into(),
            minute: Duration::from_secs(60),
            first_probe_limit: Duration::from_secs(10),
            probe_limit: Duration::from_secs(60),
            between_visits: Duration::from_secs(60),
            between_rules: Duration::from_secs(10),
            stall: Duration::from_secs(60),
            remember: Duration::from_secs(30 * 24 * 60 * 60),
            node: Box::new(|metadata| Some(scan::node(metadata))),
            typed: true,
            on_disk: Box::new(|_| Ok(())),
            on_request: Arc::new(|_| {}),
        }
    }
}

/// Cheap to clone; all clones are one library.
#[derive(Clone)]
pub struct Library(Arc<Inner>);

struct Inner {
    catalogue: RwLock<Catalogue>,
    /// Whatever is given out is placed by this.
    known: RwLock<Arc<Known>>,
    links: Writer<links::Change>,
    readings: Writer<readings::Change>,
    events: broadcast::Sender<LibraryChanged>,
    /// What ffprobe is to read.
    queue: reading::Queue,
    /// Tells the reading that there may be work.
    work: latest::Sender<()>,
    /// Of each root.
    scans: Vec<Scans>,
    disks: Vec<Disk>,
    between_visits: Duration,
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
                    "public_url was {before} and is now {public_url}: every video's link changes with it, so players \
                     lose the places where videos stopped"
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

        let options = Arc::new(options);
        let disk = |_| Disk::new(REQUESTS_AT_ONCE, Arc::clone(&options.on_request));
        let inner = Arc::new(Inner {
            catalogue: RwLock::new(catalogue),
            known: RwLock::default(),
            links,
            readings,
            events: broadcast::channel(16).0,
            queue: reading::Queue::new(&options.ffprobe),
            work: latest::channel(()).0,
            scans: settings.roots.iter().map(|_| Scans::default()).collect(),
            disks: settings.roots.iter().map(disk).collect(),
            between_visits: options.between_visits,
            tasks: Mutex::default(),
        });
        inner.settle(inner.write(), touched);
        let interval = Duration::from_secs(60 * u64::from(settings.scan_interval_minutes));
        let mut tasks = JoinSet::new();
        for (index, root) in settings.roots.iter().enumerate() {
            let (inner, options) = (Arc::clone(&inner), Arc::clone(&options));
            let scanner = Scanner::new(inner, options, index, root.clone());
            tasks.spawn(scans::keep_scanning(scanner, interval));
        }
        for _ in 0..reading::AT_ONCE {
            let work = inner.work.subscribe();
            tasks.spawn(reading::keep_reading(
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

    /// Scans every root now and returns when all are done and none has to be looked at again to tell where videos went.
    /// A hanging disk can put that off for good.
    pub async fn rescan(&self) {
        for scans in &self.0.scans {
            scans.ask();
        }
        self.answers().await;
    }

    /// Asks for a scan because somebody opens the library. It returns at once, and does nothing for a root that is
    /// being scanned or was less than a minute ago.
    pub fn look_soon(&self) {
        for scans in &self.0.scans {
            scans.ask_if_rested(self.0.between_visits);
        }
    }

    /// Asks for a scan because somebody wants it now. It is asked for even if nobody awaits what is returned, which
    /// tells when it is done: new files were then seen unchanged for long enough, except those that still grow. All who
    /// ask before the scan begins share it.
    pub fn look_now(&self) -> impl Future<Output = Looked> + Send + 'static {
        let library = self.clone();
        let before = library.present();
        let scans = library.0.scans.iter();
        let asked: Vec<u64> = scans.map(Scans::ask).collect();
        library.0.queue.wish();
        library.0.work.send_replace(());
        async move {
            let mut answers = JoinSet::new();
            for (root, number) in asked.into_iter().enumerate() {
                let inner = Arc::clone(&library.0);
                answers.spawn(async move { (root, inner.scans[root].settles(number).await) });
            }
            let mut silent = HashSet::new();
            while let Some(answer) = answers.join_next().await {
                silent.extend(
                    answer
                        .ok()
                        .filter(|(_, is_done)| !is_done)
                        .map(|(root, _)| root),
                );
            }
            // What was found may have raised a question about another root.
            for (root, scans) in library.0.scans.iter().enumerate() {
                if !silent.contains(&root) && !scans.answers(scans.asked()).await {
                    silent.insert(root);
                }
            }
            let names = {
                let catalogue = library.0.read();
                let roots = catalogue.roots.iter().enumerate();
                silent.extend(
                    roots
                        .clone()
                        .filter(|(_, r)| !r.available)
                        .map(|(root, _)| root),
                );
                let named = roots.filter(|(root, _)| silent.contains(root));
                named.map(|(_, root)| root.name.clone()).collect()
            };
            let now = library.present();
            let only_in = |one: &HashMap<MediaId, usize>, other: &HashMap<MediaId, usize>| {
                let one = one.iter().filter(|(_, root)| !silent.contains(*root));
                one.filter(|(id, _)| !other.contains_key(*id)).count()
            };
            Looked {
                came: only_in(&now, &before),
                went: only_in(&before, &now),
                silent: names,
            }
        }
    }

    /// The videos that are there or on a disk that is away, and their roots.
    fn present(&self) -> HashMap<MediaId, usize> {
        let catalogue = self.0.read();
        let items = catalogue.items.values();
        items.map(|item| (item.id, item.root_index)).collect()
    }

    /// Films and videos of unknown kind, by title.
    pub fn films(&self) -> Vec<Arc<Item>> {
        catalogue::films(&self.items())
    }

    pub fn series(&self) -> Vec<Series> {
        catalogue::series(&self.items(), None)
    }

    /// Also by the id it had before it turned out to be the same as another.
    pub fn series_by_id(&self, id: &SeriesId) -> Option<Series> {
        let id = self.known().series_id(*id);
        catalogue::series(&self.items(), Some(id)).pop()
    }

    /// Any video, extras and those that can't be read yet included. An episode comes with its series' name and id, its season and its numbers. This is
    /// one look into a table, so asking for many ids one by one is fine.
    pub fn item(&self, id: &MediaId) -> Option<Arc<Item>> {
        let item = {
            let catalogue = self.0.read();
            Arc::clone(catalogue.items.get(&catalogue.video(id)?)?)
        };
        Some(self.known().place(&item))
    }

    /// The films and episodes seen last, the newest first; of each series only its newest episode.
    pub fn recently_added(&self, limit: usize) -> Vec<Arc<Item>> {
        catalogue::recently_added(&self.items(), limit)
    }

    /// `path` begins with a root's name; an empty one gives the list of roots. `None` if no video lies there. Files that
    /// can't be read yet are here alone.
    pub fn folder(&self, path: &str) -> Option<Folder> {
        let mut folder = self.0.read().folder(path)?;
        let known = self.known();
        for file in &mut folder.files {
            *file = known.place(file);
        }
        Some(folder)
    }

    /// What holds every word of `text`, ignoring case and accents.
    pub fn search(&self, text: &str) -> Found {
        catalogue::search(&self.items(), text)
    }

    pub fn events(&self) -> broadcast::Receiver<LibraryChanged> {
        self.0.events.subscribe()
    }

    /// All that can be read, or could once. Taken out first, so that sorting holds up nobody.
    pub fn items(&self) -> Vec<Arc<Item>> {
        let known = self.known();
        let items = self.by_name();
        let shown = items.iter().filter(|item| self.can_play(item));
        shown.map(|item| known.place(item)).collect()
    }

    /// Whether it can be read, or could once. Without ffprobe nobody knows, and every video counts.
    pub fn can_play(&self, item: &Item) -> bool {
        item.was_readable() || self.0.queue.is_without_ffprobe()
    }

    /// Whether ffprobe hasn't tried this version of it yet, and will soon.
    pub fn is_to_be_read(&self, item: &Item) -> bool {
        let is_new = !item.probed && item.failing.is_none();
        is_new && item.available && !self.0.queue.is_without_ffprobe()
    }

    /// Every video that isn't left out, as its name alone tells it.
    pub fn by_name(&self) -> Vec<Arc<Item>> {
        self.0.read().items.values().cloned().collect()
    }

    /// The videos that the roots' rules leave out, as their names tell them.
    pub fn left_out(&self) -> Vec<Arc<Item>> {
        self.0.read().ignored.values().cloned().collect()
    }

    /// Whether a video is there, left out, or gone so lately that it may turn up again.
    pub fn remembers(&self, id: &MediaId) -> bool {
        self.0.read().video(id).is_some()
    }

    fn known(&self) -> Arc<Known> {
        let known = self.0.known.read();
        Arc::clone(&known.unwrap_or_else(PoisonError::into_inner))
    }

    /// From now on videos are shown by what the lookup found.
    pub fn set_known(&self, known: Known) {
        if *self.known() == known {
            return;
        }
        let place = self.0.known.write();
        *place.unwrap_or_else(PoisonError::into_inner) = Arc::new(known);
        self.0.announce();
    }
}

impl MediaFiles for Library {
    fn file(&self, id: &MediaId) -> Option<MediaFile> {
        let catalogue = self.0.read();
        let video = catalogue.video(id)?;
        let item = catalogue.items.get(&video);
        let item = item.or_else(|| catalogue.ignored.get(&video));
        let item = item.or_else(|| catalogue.copy_of(video))?;
        let is_listed = catalogue.items.contains_key(&item.id);
        // Its own names, also where a copy answers for it.
        let (first, others) = match catalogue.gone.get(&video) {
            Some(Gone { record, .. }) => (&record.link_name, &record.other_links),
            None => (&item.link_name, &item.other_links),
        };
        let other = others.iter().find(|(other, _)| other == id);
        Some(MediaFile {
            path: item.path.clone(),
            link_name: other.map_or(first, |(_, name)| name).clone(),
            version: item.version,
            // Of one that is left out nobody notes whether it is there.
            is_available: if is_listed {
                item.available
            } else {
                catalogue.roots[item.root_index].available
            },
            is_listed,
            disk: self.0.disks[item.root_index].clone(),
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
    /// First where the video was, then in the other roots.
    async fn look(&self, id: &MediaId) {
        let place = || self.item(id).map(|item| (item.path.clone(), item.version));
        let before = place();
        let roots: (Vec<usize>, Vec<usize>) = {
            let catalogue = self.0.read();
            let Some(video) = catalogue.video(id) else {
                return;
            };
            let root = catalogue.items.get(&video).map(|item| item.root_index);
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

    /// Files that are no known video.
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

    /// What ffprobe read of a file, and since when that fails or lacks something.
    fn read_by_ffprobe(
        &self,
        read: &Item,
        technical: Option<Technical>,
        failing: Option<SystemTime>,
    ) {
        let mut catalogue = self.write();
        let item = catalogue.items.get_mut(&read.id);
        // Another version of the file is read again.
        let Some(item) = item.filter(|item| item.version == read.version) else {
            return;
        };
        let is_known = item.failing == failing
            && technical
                .as_ref()
                .is_none_or(|new| item.technical.as_deref() == Some(new));
        if is_known && (item.probed || technical.is_none()) {
            return;
        }
        let item = Arc::make_mut(item);
        // One that couldn't be read is new from now on.
        let is_first = technical.is_some() && !item.was_readable() && item.failing.is_some();
        if is_first {
            item.added = SystemTime::now();
            self.links.write(links::Change {
                put: vec![VideoRow::new(&item.record(), None)],
                ..links::Change::default()
            });
        }
        item.failing = failing;
        if let Some(technical) = technical {
            item.technical = Some(Arc::new(technical));
            item.probed = true;
        }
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
        let is_first = catalogue.roots[root].looked.is_none();
        let (folder, videos) = (sight.folder, sight.files.len());
        let done = catalogue.finish_scan(root, sight, remember);
        let state = &mut catalogue.roots[root];
        if state.available {
            // An empty root may be a disk that isn't mounted yet: its first videos are still to come.
            let is_disk = !state.paths.is_empty() || !state.rules.text.is_empty();
            if state.folder.is_none() && (is_disk || is_first && videos == 0) {
                tracing::info!("the root {:?} was scanned: {videos} videos", state.name);
            }
            if (state.folder != Some(folder) || !state.is_stored) && is_disk {
                state.folder = Some(folder);
                state.is_stored = true;
                self.links.write(links::Change {
                    root: Some(RootRow {
                        name: state.name.clone(),
                        path: state.path.clone(),
                        device: folder.0 as i64,
                        inode: folder.1 as i64,
                        rules: state.rules.text.clone(),
                    }),
                    ..links::Change::default()
                });
            }
            if !was_available {
                tracing::info!("the root {:?} is back", state.name);
            }
        } else if was_available {
            tracing::warn!(
                "the root {:?} is not the folder it was and holds none of its videos, as if its disk weren't mounted: \
                 its entries stay",
                state.name
            );
        }
        self.settle(catalogue, done);
        self.queue.scanned(root);
        self.work.send_replace(());
    }

    fn set_rules(&self, root: usize, rules: Rules) {
        let mut catalogue = self.write();
        let mut done = Finished::default();
        catalogue.set_rules(root, rules, &mut done);
        let count = catalogue.ignored.values();
        let count = count.filter(|item| item.root_index == root).count();
        let name = &catalogue.roots[root].name;
        tracing::info!(
            "the root {name:?} has other rules in its .mediaignore: {count} known videos are left out"
        );
        self.settle(catalogue, done);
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
        for (root, inside) in &done.blamed {
            let path = Path::new(&catalogue.roots[*root].path).join(inside);
            tracing::warn!(
                "a video was replaced, and the new one got a link of its own, since the old one may lie in {}, which can't \
                 be read. So it goes with every video that is replaced, until the server has the right to read that, or \
                 a line in the `.mediaignore` of the root {:?} leaves it out",
                path.display(),
                catalogue.roots[*root].name
            );
        }
        let has_new = !done.touched.is_empty();
        if has_new {
            let mut links = links::Change::default();
            let mut readings = readings::Change::default();
            for id in done.touched {
                let item = catalogue.items.get(&id);
                let item = item.or_else(|| catalogue.ignored.get(&id));
                let (record, gone) = if let Some(item) = item {
                    (&item.record(), None)
                } else if let Some(gone) = catalogue.gone.get(&id) {
                    (&gone.record, Some(gone.since))
                } else {
                    links.remove.push(id);
                    readings.remove.push(id);
                    continue;
                };
                links.put.push(VideoRow::new(record, gone));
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

/// The catalogue as the store knew it, and what isn't stored that way. The videos of a root that isn't in the settings
/// any more count as gone from now on, so that they are recognised under another root's name.
fn restore(
    roots: &[Root],
    stored: &links::Stored,
    read: &Readings,
) -> anyhow::Result<(Catalogue, Finished)> {
    let now = SystemTime::now();
    let state = |root: &Root| {
        let path: PathBuf = root.path.components().collect();
        let path = path.to_string_lossy().into_owned();
        let row = stored.roots.iter().find(|row| row.name == root.name);
        let rules = row.map(|row| row.rules.clone()).unwrap_or_default();
        let row = row.filter(|row| row.path == path);
        RootState {
            name: root.name.clone(),
            path,
            rules: Arc::new(Rules::new(&root.path, rules)),
            is_stored: true,
            available: true,
            folder: row.map(|row| (row.device as u64, row.inode as u64)),
            device: row.map(|row| row.device as u64),
            paths: HashMap::new(),
            looked: None,
            unread: BTreeMap::new(),
            loose: Vec::new(),
            doubtful: HashSet::new(),
            off_since: None,
            missed: None,
            waits: false,
        }
    };
    let mut catalogue = Catalogue {
        is_new: stored.videos.is_empty(),
        roots: roots.iter().map(state).collect(),
        items: HashMap::new(),
        gone: HashMap::new(),
        ignored: HashMap::new(),
        others: HashMap::new(),
        by_size: HashMap::new(),
    };
    let mut touched = Finished::default();

    let mut videos = Vec::new();
    for row in &stored.videos {
        let mut record = row.record()?;
        read.complete(&mut record);
        videos.push((record, row.gone.map(from_nanos)));
    }
    // Two videos can't lie at one place: only the one that came last can be there.
    videos.sort_by_key(|(video, _)| (std::cmp::Reverse(video.appeared), video.id));
    let mut places = HashSet::new();
    let mut present = Vec::new();
    for (record, gone) in videos {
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
    for root in 0..roots.len() {
        catalogue.hide(root, &mut unchanged);
    }
    Ok((catalogue, touched))
}
