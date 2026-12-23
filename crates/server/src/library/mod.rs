//! The films, series and folders in the roots. Known files are there as soon as the server starts; scans find what
//! changed since, and ffprobe reads the new ones one after the other.

mod catalogue;
mod identity;
mod probe;
mod scan;
mod store;
mod watch;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::thread::available_parallelism;
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::{broadcast, mpsc, oneshot, watch as latest};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::{sleep_until, timeout};

pub use self::catalogue::{Folder, Found, Item, Season, Series, SeriesId, Subfolder, Version};
pub use self::probe::{Hdr, Technical, Track};

use self::catalogue::{Catalogue, RootState, from_nanos};
use self::identity::{Finished, Gone, Record, Sight};
use self::scan::{FolderId, Scanner};
use self::store::{FileRow, RootRow, Stored, Write};
use crate::link::MediaId;
use crate::settings::{Root, Settings};
use crate::stream::{MediaFile, MediaFiles};

/// A root that is gone is looked for this often, if the regular scans are rarer.
const LOOK_FOR_GONE: Duration = Duration::from_secs(60);

/// How long the store may take to write what is left when the server stops.
const CLOSE_LIMIT: Duration = Duration::from_secs(2);

/// Something in the library changed: ask it again. A receiver that fell behind missed nothing else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LibraryChanged;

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
    /// Called for every folder a scan meets, on the scan's thread: a test can hold up a disk here.
    pub on_folder: Box<dyn Fn(&Path) + Send + Sync>,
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
            on_folder: Box::new(|_| {}),
        }
    }
}

/// Cheap to clone; all clones are one library.
#[derive(Clone)]
pub struct Library(Arc<Inner>);

struct Inner {
    catalogue: RwLock<Catalogue>,
    writes: mpsc::UnboundedSender<Write>,
    events: broadcast::Sender<LibraryChanged>,
    probes: probe::Queue,
    /// Tells the probing that there may be work.
    work: latest::Sender<()>,
    /// Asks each root for a scan now.
    requests: Vec<mpsc::UnboundedSender<oneshot::Sender<()>>>,
    tasks: Mutex<JoinSet<()>>,
}

impl Library {
    /// Returns with the files known from the last run, and goes on scanning until it is closed or the runtime ends.
    pub async fn open(settings: &Settings, options: Options) -> anyhow::Result<Self> {
        let started = Instant::now();
        let (stored, writes) = store::open(&settings.data_dir).await?;
        let public_url = settings.public_url.to_string();
        if stored.public_url.as_ref() != Some(&public_url) {
            if let Some(before) = &stored.public_url {
                tracing::warn!(
                    "public_url was {before} and is now {public_url}: every film's link changes with it, so players \
                     lose the places where films stopped"
                );
            }
            let _ = writes.send(Write::PublicUrl(public_url));
        }
        let roots = settings.roots.clone();
        let restored = spawn_blocking(move || {
            let Stored {
                files,
                roots: scanned,
                ..
            } = stored;
            let catalogue = restore(&roots, &files, &scanned);
            // Films of a root that left the settings are gone since now.
            let present = files.iter().filter(|file| file.gone.is_none());
            let left = present.filter_map(|file| catalogue.gone.get(&file.id.parse().ok()?));
            let left = left.map(|gone| FileRow::new(&gone.record, Some(gone.since)));
            (left.collect::<Vec<_>>(), catalogue)
        });
        let (left, catalogue) = restored.await?;
        let _ = writes.send(Write::Put(left));
        tracing::info!(
            "{} videos known from before, ready in {:?}",
            catalogue.items.len(),
            started.elapsed()
        );

        let (requests, asked): (Vec<_>, Vec<_>) = settings
            .roots
            .iter()
            .map(|_| mpsc::unbounded_channel())
            .unzip();
        let inner = Arc::new(Inner {
            catalogue: RwLock::new(catalogue),
            writes,
            events: broadcast::channel(16).0,
            probes: probe::Queue::default(),
            work: latest::channel(()).0,
            requests,
            tasks: Mutex::default(),
        });
        let options = Arc::new(options);
        let interval = Duration::from_secs(60 * u64::from(settings.scan_interval_minutes));
        let mut tasks = JoinSet::new();
        for (index, (root, asked)) in settings.roots.iter().zip(asked).enumerate() {
            let (inner, options) = (Arc::clone(&inner), Arc::clone(&options));
            let scanner = Scanner::new(inner, options, index, root.clone());
            tasks.spawn(keep_scanning(scanner, interval, asked));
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
        let (closed, done) = oneshot::channel();
        self.0.write_later(Write::Close(closed));
        if timeout(CLOSE_LIMIT, done).await.is_err() {
            tracing::warn!("the library's last changes couldn't be written in time");
        }
    }

    /// Scans every root now and returns when all are done, which a hanging disk can put off for good.
    pub async fn rescan(&self) {
        let ask = |requests: &mpsc::UnboundedSender<_>| {
            let (done, wait) = oneshot::channel();
            let _ = requests.send(done);
            wait
        };
        let waits: Vec<_> = self.0.requests.iter().map(ask).collect();
        for wait in waits {
            let _ = wait.await;
        }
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
        self.0.read().items.get(id).cloned()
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
        self.item(id).map(|item| MediaFile {
            path: item.path.clone(),
            link_name: item.link_name.clone(),
        })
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

    /// Called while the catalogue is locked, so that changes are stored in the order they were made. After a close
    /// nothing is stored any more.
    fn write_later(&self, write: Write) {
        let _ = self.writes.send(write);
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
        self.write_later(Write::Put(vec![FileRow::new(&item.record(), None)]));
        drop(catalogue);
        self.announce();
    }

    /// Whether a root without any film was really emptied. A disk that isn't mounted leaves an empty folder too, but
    /// another one. Some disks get another number at every start, and then the films stay listed as unavailable.
    fn may_be_emptied(&self, root: usize, folder: FolderId) -> bool {
        let catalogue = self.read();
        catalogue.roots[root].folder == Some(folder) || catalogue.in_root(root).next().is_none()
    }

    /// The end of a whole scan of a root.
    fn scanned(&self, root: usize, folder: FolderId, sight: Sight, remember: Duration) {
        let mut catalogue = self.write();
        let was_available = catalogue.roots[root].available;
        let videos = sight.seen.len();
        let done = catalogue.finish_scan(root, sight, remember);
        let state = &mut catalogue.roots[root];
        // An empty root may be a disk that isn't mounted yet: its first films are still to come.
        if state.folder != Some(folder) && videos > 0 {
            if state.folder.is_none() {
                tracing::info!("the root {:?} was scanned: {videos} videos", state.name);
            }
            state.folder = Some(folder);
            self.write_later(Write::Scanned(RootRow {
                name: state.name.clone(),
                device: folder.0 as i64,
                inode: folder.1 as i64,
            }));
        }
        if !was_available {
            tracing::info!("the root {:?} is back", state.name);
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

    /// Stores what was done and tells everyone.
    fn settle(&self, catalogue: RwLockWriteGuard<'_, Catalogue>, done: Finished) {
        let has_new = !done.rows.is_empty();
        if has_new {
            self.write_later(Write::Put(done.rows));
        }
        if !done.forgotten.is_empty() {
            self.write_later(Write::Remove(done.forgotten));
        }
        drop(catalogue);
        for root in done.ask {
            // Nobody waits for this scan.
            let _ = self.requests[root].send(oneshot::channel().0);
        }
        if done.changed {
            self.announce();
        }
        if has_new {
            self.work.send_replace(());
        }
    }
}

async fn keep_scanning(
    mut scanner: Scanner,
    interval: Duration,
    mut asked: mpsc::UnboundedReceiver<oneshot::Sender<()>>,
) {
    let mut waiting = Vec::new();
    loop {
        // A scan answers whoever asked before it began.
        while let Ok(done) = asked.try_recv() {
            waiting.push(done);
        }
        let started = Instant::now();
        let Some(back) = on_disk(scanner, Scanner::scan).await else {
            return;
        };
        scanner = back;
        let took = started.elapsed();
        for done in waiting.drain(..) {
            let _ = done.send(());
        }

        let is_available = scanner.inner.read().roots[scanner.index].available;
        let pause = if is_available {
            interval
        } else {
            interval.min(LOOK_FOR_GONE)
        };
        let mut next_scan = Instant::now() + pause;
        // A slow disk that changes all the time isn't scanned all the time.
        let gather = scanner.options.gather.max(4 * took);
        while Instant::now() < next_scan {
            let next_look = scanner.next_look().unwrap_or(next_scan);
            tokio::select! {
                () = sleep_until(next_scan.into()) => {}
                () = sleep_until(next_look.into()), if next_look < next_scan => {
                    let Some(back) = on_disk(scanner, Scanner::look_again).await else {
                        return;
                    };
                    scanner = back;
                    if !scanner.inner.read().roots[scanner.index].available {
                        // The disk hung, and answers again.
                        break;
                    }
                }
                () = scanner.changed.notified() => {
                    next_scan = next_scan.min(Instant::now() + gather);
                }
                request = asked.recv() => {
                    let Some(done) = request else { return };
                    waiting.push(done);
                    break;
                }
            }
        }
    }
}

/// Does what waits for the disk on a thread where it holds up nobody. If the disk stops answering, the root counts as
/// gone until it goes on.
async fn on_disk(mut scanner: Scanner, work: fn(&mut Scanner)) -> Option<Scanner> {
    let (inner, index) = (Arc::clone(&scanner.inner), scanner.index);
    let (stall, progress) = (scanner.options.stall, Arc::clone(&scanner.progress));
    let mut last = progress.load(Ordering::Relaxed);
    let mut running = spawn_blocking(move || {
        work(&mut scanner);
        scanner
    });
    loop {
        match timeout(stall, &mut running).await {
            Ok(Ok(scanner)) => return Some(scanner),
            Ok(Err(died)) => {
                tracing::error!("a root isn't scanned any more until the next start: {died}");
                return None;
            }
            Err(_) => {
                let now = progress.load(Ordering::Relaxed);
                if now == last {
                    inner.root_gone(index, "it doesn't answer");
                }
                last = now;
            }
        }
    }
}

/// The catalogue as the store knew it. The films of a root that isn't in the settings any more count as gone from now on,
/// so that they are recognised under another root's name.
fn restore(roots: &[Root], files: &[FileRow], scanned: &[RootRow]) -> Catalogue {
    let now = SystemTime::now();
    let mut catalogue = Catalogue {
        roots: roots
            .iter()
            .map(|root| RootState {
                name: root.name.clone(),
                available: true,
                folder: scanned
                    .iter()
                    .find(|row| row.name == root.name)
                    .map(|row| (row.device as u64, row.inode as u64)),
                paths: HashMap::new(),
            })
            .collect(),
        items: HashMap::new(),
        gone: HashMap::new(),
        arrivals: Vec::new(),
    };

    let mut present = Vec::new();
    for file in files {
        let Some(record) = file.record() else {
            continue;
        };
        let root = roots.iter().position(|root| root.name == *record.root);
        match (root, file.gone) {
            (Some(index), None) => present.push((index, record)),
            (_, gone) => {
                let since = gone.map_or(now, from_nanos);
                catalogue.gone.insert(record.id, Gone { record, since });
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
    for item in items {
        let paths = &mut catalogue.roots[item.root_index].paths;
        paths.insert(item.inside.clone(), item.id);
        catalogue.items.insert(item.id, Arc::new(item));
    }
    catalogue
}
