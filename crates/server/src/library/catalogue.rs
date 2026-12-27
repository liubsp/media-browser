//! What the library holds, in memory: every video with its technical data, and the films, series, folders and search
//! hits made of them.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use media_browser_names::{Recognised, other_reading, recognise};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use url::Url;

use super::identity::{Gone, Record};
use super::ignored::Rules;
use super::probe::Technical;
use super::replaced::Loose;
use crate::link::{InvalidMediaId, MediaId, media_url};
use crate::settings::Root;
use crate::stream::stem;

/// Tells whether a file changed. The time is in nanoseconds since 1970.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub size: u64,
    pub modified: i64,
}

/// How far apart the times of two copies of a file may be: some disks keep only every other second.
const COARSEST: u64 = 2_000_000_000;

/// Disks and programs that cut off more than the last three digits of a time leave whole milliseconds.
const MILLISECOND: i64 = 1_000_000;

impl Version {
    /// Whether they may be of one file, on disks that keep times differently.
    pub(super) fn is_like(&self, other: &Self) -> bool {
        let apart = self.modified.abs_diff(other.modified);
        let is_cut = |time: i64| time % MILLISECOND == 0;
        let may_be_cut =
            apart < 1000 || apart <= COARSEST && (is_cut(self.modified) || is_cut(other.modified));
        self.size == other.size && may_be_cut
    }
}

/// The device and inode of a file, which it keeps under every name on its disk. Not every kind of disk has them for
/// good, so by themselves they show nothing.
pub(super) type Node = (u64, u64);

/// In place of the device's number in the node of a file that lies on the same disk as its root's folder.
pub(super) const ROOTS_OWN: u64 = 0;

/// The same of a folder. A mount point has others with its disk than without.
pub(super) type FolderId = Node;

/// One video file.
#[derive(Clone, Debug)]
pub struct Item {
    /// The id in the link it is shown with. It keeps that wherever the file is moved.
    pub id: MediaId,
    /// The name of its root.
    pub root: Arc<str>,
    /// Its path inside the root.
    pub inside: PathBuf,
    /// Its path on the disk.
    pub path: PathBuf,
    /// Its present name, for everything that is shown.
    pub file_name: String,
    /// The name it was first listed under, which its link keeps.
    pub link_name: String,
    /// Other links that lead to it, by id and name.
    pub(super) other_links: Vec<(MediaId, String)>,
    /// The film, or the episode with its series' name, season and numbers.
    pub recognised: Recognised,
    /// What its name says if it is read in the other of two ways.
    pub other: Option<Recognised>,
    /// The series an episode belongs to.
    pub series: Option<SeriesId>,
    pub version: Version,
    /// When it was first seen.
    pub added: SystemTime,
    /// Of a file that changed, what was read before, until `probed`.
    pub technical: Option<Arc<Technical>>,
    /// Whether ffprobe has read this version of the file.
    pub probed: bool,
    /// Since when this version can't be read, or tells no duration.
    pub failing: Option<SystemTime>,
    /// `false` while its disk is gone.
    pub available: bool,
    pub(super) node: Option<Node>,
    pub(super) listed: SystemTime,
    pub(super) appeared: SystemTime,
    pub(super) stray: Option<u64>,
    pub(super) root_index: usize,
    /// The words it is found by.
    pub(super) search: String,
    /// The words an episode's series is found by.
    pub(super) series_search: Arc<str>,
    /// Those who made the film or the series, or play in it.
    pub(super) people: Arc<str>,
}

impl Item {
    pub(super) fn new((root_index, root): (usize, &Root), record: Record) -> Self {
        let Record {
            id,
            root: root_name,
            inside,
            link_name,
            other_links,
            version,
            node,
            added,
            listed,
            appeared,
            stray,
            technical,
            probed,
            failing,
        } = record;
        let file_name = file_name(&inside);
        // One name the recogniser stumbles over must not take the whole root out of the library.
        let read = catch_unwind(|| {
            let recognised = recognise(&inside);
            let other = other_reading(&inside, &recognised);
            (recognised, other)
        });
        let (recognised, other) = read.unwrap_or_else(|_| {
            let title = stem(&file_name).to_owned();
            (Recognised::Unknown { title }, None)
        });
        let series = match &recognised {
            Recognised::Episode { series, year, .. } => Some(SeriesId::new(series, *year)),
            _ => None,
        };
        let mut item = Self {
            id,
            root: root_name,
            path: root.path.join(&inside),
            inside,
            file_name,
            link_name,
            other_links,
            recognised,
            other,
            series,
            version,
            node,
            added,
            listed,
            appeared,
            stray,
            technical,
            available: true,
            probed,
            failing,
            root_index,
            search: String::new(),
            series_search: "".into(),
            people: "".into(),
        };
        if let Recognised::Episode { series, year, .. } = &item.recognised {
            let year = year.map(|year| year.to_string()).unwrap_or_default();
            item.series_search = fold(&format!("{series} {year}")).into();
            item.search = fold(&format!("{series} {}", item.title()));
        } else {
            item.search = fold(&format!("{} {}", item.title(), item.file_name));
        }
        item
    }

    pub(super) fn record(&self) -> Record {
        Record {
            id: self.id,
            root: Arc::clone(&self.root),
            inside: self.inside.clone(),
            link_name: self.link_name.clone(),
            other_links: self.other_links.clone(),
            version: self.version,
            node: self.node,
            added: self.added,
            listed: self.listed,
            appeared: self.appeared,
            stray: self.stray,
            technical: self.technical.clone(),
            probed: self.probed,
            failing: self.failing,
        }
    }

    /// Takes over what a video keeps wherever it lies. What was read of another version is shown until this one is
    /// read.
    pub(super) fn take_over(&mut self, video: Record) {
        let is_same = video.version == self.version;
        self.probed = video.probed && is_same;
        // Another version is tried by the schedule from its start.
        let now = SystemTime::now();
        self.failing = video.failing.map(|since| if is_same { since } else { now });
        self.id = video.id;
        self.link_name = video.link_name;
        self.other_links = video.other_links;
        self.added = video.added;
        self.listed = video.listed.min(self.listed);
        self.technical = video.technical;
    }

    /// Greater for what came later, and of what came together for the newer file.
    pub fn newness(&self) -> (SystemTime, i64) {
        (self.added, self.version.modified)
    }

    /// Whether ffprobe ever found a video in it. Until then only its folder shows it.
    pub fn was_readable(&self) -> bool {
        self.technical.is_some()
    }

    /// Its permanent link. Every link anyone is given comes from here.
    pub fn url(&self, public_url: &Url) -> String {
        media_url(public_url, &self.id, &self.link_name)
    }

    /// The film's or the episode's own title, else the file's name without its extension.
    pub fn title(&self) -> &str {
        match &self.recognised {
            Recognised::Film { title, .. }
            | Recognised::Unknown { title }
            | Recognised::Episode {
                title: Some(title), ..
            } => title,
            Recognised::Episode { title: None, .. } | Recognised::Extra => stem(&self.file_name),
        }
    }

    pub fn year(&self) -> Option<u16> {
        match self.recognised {
            Recognised::Film { year, .. } | Recognised::Episode { year, .. } => year,
            Recognised::Extra | Recognised::Unknown { .. } => None,
        }
    }

    fn is_film(&self) -> bool {
        matches!(
            self.recognised,
            Recognised::Film { .. } | Recognised::Unknown { .. }
        )
    }

    /// The season and the first episode, zero for anything else.
    fn number(&self) -> (u16, u16) {
        match &self.recognised {
            Recognised::Episode {
                season, episodes, ..
            } => (*season, episodes.first().copied().unwrap_or_default()),
            _ => (0, 0),
        }
    }
}

/// Names a series by its name and year alone, so its id outlives a lost database.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct SeriesId(MediaId);

impl SeriesId {
    /// Spellings that differ only in case, spaces or punctuation are one series. The country is part of the name.
    fn new(name: &str, year: Option<u16>) -> Self {
        let mut key = bare(name);
        if let Some(year) = year {
            key.push_str(&format!("/{year}"));
        }
        // No root has an empty name, so no video has a series' id.
        Self(MediaId::new("", Path::new(&key)))
    }
}

impl fmt::Display for SeriesId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for SeriesId {
    type Err = InvalidMediaId;

    fn from_str(text: &str) -> Result<Self, InvalidMediaId> {
        text.parse().map(Self)
    }
}

#[derive(Clone, Debug)]
pub struct Series {
    pub id: SeriesId,
    pub name: String,
    pub year: Option<u16>,
    /// In the order of their numbers; season 0 holds the specials.
    pub seasons: Vec<Season>,
    /// Whether any of its episodes is.
    pub available: bool,
}

impl Series {
    /// Its newest episode's.
    pub fn newness(&self) -> Option<(SystemTime, i64)> {
        let episodes = self.seasons.iter().flat_map(|season| &season.episodes);
        episodes.map(|episode| episode.newness()).max()
    }
}

#[derive(Clone, Debug)]
pub struct Season {
    pub number: u16,
    /// In order. A file with several episodes is one entry; several files of one episode are several.
    pub episodes: Vec<Arc<Item>>,
}

/// A folder as it lies on the disk, with every video in it.
#[derive(Clone, Debug)]
pub struct Folder {
    /// Begins with the root's name; empty for the list of roots.
    pub path: String,
    pub name: String,
    pub available: bool,
    pub folders: Vec<Subfolder>,
    pub files: Vec<Arc<Item>>,
}

/// A folder that holds videos, itself or further down, or a root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subfolder {
    pub path: String,
    pub name: String,
    pub available: bool,
    /// How many folders and videos opening it shows.
    pub entries: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    pub films: Vec<Arc<Item>>,
    pub series: Vec<Series>,
    /// Episodes found by their own titles.
    pub episodes: Vec<Arc<Item>>,
}

pub(super) struct Catalogue {
    /// Whether nothing was known at the start.
    pub is_new: bool,
    pub roots: Vec<RootState>,
    pub items: HashMap<MediaId, Arc<Item>>,
    /// Videos that vanished and may turn up again, elsewhere or under another name.
    pub gone: HashMap<MediaId, Gone>,
    /// Videos that their root's rules leave out. Their links go on, whatever becomes of the files: nobody looks there.
    pub ignored: HashMap<MediaId, Arc<Item>>,
    /// The videos, there or gone, that other links lead to.
    pub others: HashMap<MediaId, MediaId>,
    /// The videos, there or gone, by their size.
    pub by_size: HashMap<u64, HashSet<MediaId>>,
    /// Links of videos that were deleted here. They lead nowhere for good, and no other file gets them.
    pub ended: HashSet<MediaId>,
    /// Videos that are being deleted. Until that is done no scan decides about them.
    pub leaving: HashSet<MediaId>,
}

pub(super) struct RootState {
    pub name: String,
    /// Where the settings say it is.
    pub path: String,
    pub available: bool,
    /// What it leaves out.
    pub rules: Arc<Rules>,
    /// Whether the store has these rules.
    pub is_stored: bool,
    /// The folder it was at the last scan of that path that found something, if there ever was one.
    pub folder: Option<FolderId>,
    /// The number its disk had last. Network disks get another one with every mount.
    pub device: Option<u64>,
    /// The items in it, by their paths inside.
    pub paths: HashMap<PathBuf, MediaId>,
    /// When the last whole scan began that found it available.
    pub looked: Option<Instant>,
    /// The folders and files that scan couldn't read, where a video may lie, and whether the log named each as the
    /// reason why a link ended.
    pub unread: BTreeMap<PathBuf, bool>,
    /// The files that scan couldn't explain by a known video.
    pub loose: Vec<Loose>,
    /// The places of new files that can't be the next version of the video that was there.
    pub doubtful: HashSet<PathBuf>,
    /// Since when it isn't available.
    pub off_since: Option<Instant>,
    /// When it was last found not to be available.
    pub missed: Option<Instant>,
    /// Whether a file in it can't be judged before other roots are looked at.
    pub waits: bool,
    /// The folders with videos in which nothing can be deleted: the server may not write there, or a link leads to them.
    pub shut: HashSet<PathBuf>,
    /// Where videos were deleted and when, until a scan that began later is done: others may have seen them still.
    pub cleared: HashMap<PathBuf, Instant>,
}

impl Catalogue {
    /// The video a link leads to, if it is there, was until lately or is left out.
    pub fn video(&self, id: &MediaId) -> Option<MediaId> {
        let id = *self.others.get(id).unwrap_or(id);
        let is_known = self.items.contains_key(&id)
            || self.gone.contains_key(&id)
            || self.ignored.contains_key(&id);
        is_known.then_some(id)
    }

    /// Whether the server may delete a video, as far as the last scan tells.
    pub fn can_delete(&self, item: &Item) -> bool {
        let root = &self.roots[item.root_index];
        let folder = item.inside.parent().unwrap_or(Path::new(""));
        let is_there = root.available && item.available && item.stray.is_none();
        is_there && root.looked.is_some() && !root.shut.contains(folder)
    }

    fn in_root(&self, root: usize) -> impl Iterator<Item = &Arc<Item>> {
        self.items
            .values()
            .filter(move |item| item.root_index == root)
    }

    pub fn folder(&self, path: &str) -> Option<Folder> {
        let (root_name, inside) = path.split_once('/').unwrap_or((path, ""));
        if root_name.is_empty() {
            let entries = |root| {
                let names = self
                    .in_root(root)
                    .filter_map(|item| item.inside.iter().next());
                names.collect::<HashSet<_>>().len()
            };
            let folders = self
                .roots
                .iter()
                .enumerate()
                .map(|(index, root)| Subfolder {
                    path: root.name.clone(),
                    name: root.name.clone(),
                    available: root.available,
                    entries: entries(index),
                });
            return Some(Folder {
                path: String::new(),
                name: String::new(),
                available: true,
                folders: folders.collect(),
                files: Vec::new(),
            });
        }
        let root = self.roots.iter().position(|root| root.name == root_name)?;
        let wanted: Vec<&str> = inside.split('/').filter(|name| !name.is_empty()).collect();

        let mut folders: BTreeMap<String, (bool, HashSet<_>)> = BTreeMap::new();
        let mut files = Vec::new();
        for item in self.in_root(root) {
            let mut names = item.inside.iter().map(|name| name.to_string_lossy());
            if !wanted.iter().all(|w| names.next().is_some_and(|n| n == *w)) {
                continue;
            }
            match (names.next(), names.next()) {
                (Some(folder), Some(entry)) => {
                    let folder = folders.entry(folder.into_owned()).or_default();
                    folder.0 |= item.available;
                    folder.1.insert(entry);
                }
                (Some(_), None) => files.push(Arc::clone(item)),
                (None, _) => {}
            }
        }
        if !wanted.is_empty() && folders.is_empty() && files.is_empty() {
            return None;
        }

        let path = [&[root_name], &wanted[..]].concat().join("/");
        let mut folders: Vec<_> = folders
            .into_iter()
            .map(|(name, (available, entries))| Subfolder {
                path: format!("{path}/{name}"),
                name,
                available,
                entries: entries.len(),
            })
            .collect();
        folders.sort_by(|a, b| natord::compare_ignore_case(&a.name, &b.name));
        files.sort_by(|a, b| natord::compare_ignore_case(&a.file_name, &b.file_name));
        Some(Folder {
            name: wanted.last().unwrap_or(&root_name).to_string(),
            available: if wanted.is_empty() {
                self.roots[root].available
            } else {
                folders.iter().any(|folder| folder.available)
                    || files.iter().any(|file| file.available)
            },
            path,
            folders,
            files,
        })
    }
}

pub(super) fn set_available(item: &mut Arc<Item>, available: bool) -> bool {
    let changes = item.available != available;
    if changes {
        Arc::make_mut(item).available = available;
    }
    changes
}

/// Films and videos of unknown kind, by title.
pub(super) fn films(items: &[Arc<Item>]) -> Vec<Arc<Item>> {
    let mut films: Vec<_> = items.iter().filter(|i| i.is_film()).cloned().collect();
    films.sort_by(|a, b| {
        natord::compare_ignore_case(a.title(), b.title())
            .then_with(|| a.year().cmp(&b.year()))
            .then_with(|| a.inside.cmp(&b.inside))
            .then_with(|| a.root_index.cmp(&b.root_index))
    });
    films
}

/// The series by name, or just one of them.
pub(super) fn series(items: &[Arc<Item>], only: Option<SeriesId>) -> Vec<Series> {
    let mut groups: HashMap<SeriesId, Vec<Arc<Item>>> = HashMap::new();
    for item in items {
        if let Some(id) = item.series
            && only.is_none_or(|only| only == id)
        {
            groups.entry(id).or_default().push(Arc::clone(item));
        }
    }
    let mut series: Vec<_> = groups
        .into_iter()
        .filter_map(|(id, episodes)| one_series(id, episodes))
        .collect();
    series.sort_by(|a, b| {
        natord::compare_ignore_case(&a.name, &b.name)
            .then_with(|| a.year.cmp(&b.year))
            .then_with(|| a.id.cmp(&b.id))
    });
    series
}

fn one_series(id: SeriesId, mut episodes: Vec<Arc<Item>>) -> Option<Series> {
    episodes.sort_by(|a, b| {
        let order = |i: &Item| (i.number(), i.root_index);
        order(a)
            .cmp(&order(b))
            .then_with(|| natord::compare_ignore_case(&a.file_name, &b.file_name))
            .then_with(|| a.inside.cmp(&b.inside))
    });
    // The first episode decides between several spellings of the name.
    let Recognised::Episode { series, year, .. } = &episodes.first()?.recognised else {
        return None;
    };
    let (name, year) = (series.clone(), *year);
    let available = episodes.iter().any(|episode| episode.available);
    let mut seasons: Vec<Season> = Vec::new();
    for episode in episodes {
        let number = episode.number().0;
        match seasons.last_mut() {
            Some(season) if season.number == number => season.episodes.push(episode),
            _ => seasons.push(Season {
                number,
                episodes: vec![episode],
            }),
        }
    }
    Some(Series {
        id,
        name,
        year,
        seasons,
        available,
    })
}

/// Finds what holds every word of `text`, ignoring case and accents. What only its people led to comes last.
pub(super) fn search(items: &[Arc<Item>], text: &str) -> Found {
    let text = fold(text);
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Found::default();
    }
    let holds = |text: &str| words.iter().all(|word| text.contains(word));
    let has = |text: &str, people: &str| {
        let is_in = |word: &&str| text.contains(word) || people.contains(word);
        words.iter().all(is_in)
    };

    let films = films(items);
    let films = films.into_iter().filter(|f| has(&f.search, &f.people));
    let (mut films, by_people): (Vec<_>, Vec<_>) = films.partition(|film| holds(&film.search));
    films.extend(by_people);
    let mut found = Found {
        films,
        ..Found::default()
    };
    let mut by_people = Vec::new();
    for series in series(items, None) {
        let mut episodes = series.seasons.iter().flat_map(|season| &season.episodes);
        if episodes.clone().any(|e| holds(&e.series_search)) {
            found.series.push(series);
        } else if episodes.any(|e| has(&e.series_search, &e.people)) {
            by_people.push(series);
        } else {
            let episodes = series.seasons.iter().flat_map(|season| &season.episodes);
            let found = &mut found.episodes;
            found.extend(episodes.filter(|e| holds(&e.search)).cloned());
        }
    }
    found.series.extend(by_people);
    found
}

/// Alike for spellings of a name that differ only in case, spaces or punctuation.
pub fn bare(name: &str) -> String {
    let lower = name.nfc().collect::<String>().to_lowercase();
    let bare: String = lower.chars().filter(|c| c.is_alphanumeric()).collect();
    if bare.is_empty() {
        return lower.replace('/', " ");
    }
    bare
}

/// Without case and accents, so that `pokemon` finds `Pokémon`.
pub(super) fn fold(text: &str) -> String {
    text.nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect::<String>()
        .to_lowercase()
}

pub(super) fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Nanoseconds since 1970; a time before that counts as 1970.
pub(super) fn to_nanos(time: SystemTime) -> i64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
}

pub(super) fn from_nanos(nanos: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(nanos.max(0) as u64)
}
