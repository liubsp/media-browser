//! The test's own book of what lies where, and the comparison with the library.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use media_browser_server::library::Library;
use media_browser_server::link::MediaId;
use media_browser_server::stream::MediaFiles;

use super::{ROOTS, STRAY, options};
use crate::replaced::Inodes;
use crate::shelf::{Shelf, at};
use crate::support::{Server, serve_library};

/// SplitMix64.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    pub fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len())].clone())
    }
}

pub type Content = usize;

/// A file that is there.
pub struct Video {
    pub content: Content,
    pub modified: SystemTime,
    /// The link it has to answer under, once it was listed.
    pub first: Option<String>,
    /// Whether it was replaced since the last settling, and may not be moved too then.
    pub is_replaced: bool,
    /// The link it was listed under last, whatever happened to it since.
    pub known: Option<String>,
    /// Where that was.
    pub place: Option<String>,
    /// What it held since then.
    pub had: BTreeSet<Content>,
    /// Whether it is the same file on the disk as then.
    pub is_same_file: bool,
}

impl Video {
    pub fn new(content: Content, modified: SystemTime) -> Self {
        Self {
            content,
            modified,
            first: None,
            is_replaced: false,
            known: None,
            place: None,
            had: BTreeSet::from([content]),
            is_same_file: true,
        }
    }
}

/// What a link may give.
#[derive(Default)]
pub struct Given {
    pub contents: BTreeSet<Content>,
    /// What it gave at the last settling.
    pub last: Option<Content>,
    /// Where its video was since it was last known.
    pub places: BTreeSet<String>,
}

/// What the disks do with inodes.
#[derive(Clone)]
pub enum Disks {
    /// No number is given twice.
    Lasting,
    /// A freed one goes to the next new file.
    Reusing(Inodes),
    /// They have none for good.
    Without,
}

pub struct World {
    pub seed: u64,
    pub random: Random,
    pub shelf: Shelf,
    pub disks: Disks,
    /// Added to the numbers of the disks.
    pub shift: u64,
    /// The contents that had each inode since the last settling, where they are given again.
    pub held: HashMap<u64, BTreeSet<Content>>,
    pub library: Library,
    pub server: Server,
    pub videos: BTreeMap<String, Video>,
    pub links: HashMap<String, Given>,
    /// The contents that lay at each place since it was last known, and the last one before.
    pub lain: HashMap<String, BTreeSet<Content>>,
    pub contents: usize,
    /// Contents that were there at a settling.
    pub listed: BTreeSet<Content>,
    /// Roots whose disk is away.
    pub off: BTreeSet<&'static str>,
    /// Whether one was away at any time since the last settling.
    pub was_off: bool,
    /// Folders that can't be listed now.
    pub closed: BTreeSet<String>,
    /// Those of them that a `.mediaignore` leaves out.
    pub ignored: BTreeSet<String>,
    /// All contents that were there since the last settling.
    pub around: BTreeSet<Content>,
    /// New files at the last place of a link whose own video can still be found elsewhere. It must not play them.
    pub withheld: Vec<(String, String, Content)>,
    /// Copies of a content that went, or changed disks, since the last settling.
    pub upset: HashMap<Content, usize>,
    /// Contents that had several copies since the last settling.
    pub several: BTreeSet<Content>,
    /// The same as `upset` of roots that went away before a scan, which will see it once they are back.
    pub unseen: HashMap<String, (HashMap<Content, usize>, BTreeSet<Content>)>,
    pub log: Vec<String>,
    /// Whether the server is down, or can't write: then it isn't restarted.
    pub is_limited: bool,
}

pub fn root_of(path: &str) -> &'static str {
    let name = path.split('/').next().unwrap().trim_end_matches(STRAY);
    ROOTS.into_iter().find(|root| *root == name).unwrap()
}

/// Sizes repeat, as they do now and then. Others are as near as an edit leaves them, most are further apart.
fn size(content: Content) -> u64 {
    let n = content as u64 % 37;
    TEXT as u64 + n % 2 + n / 2 * (2 << 20)
}

fn is_near(one: Content, other: Content) -> bool {
    size(one).abs_diff(size(other)) <= 1 << 20
}

/// How much of a file says what it is. The rest is a hole.
const TEXT: usize = 40;

fn text(content: Content) -> String {
    let text = format!("video {content} ");
    text.chars().cycle().take(TEXT).collect()
}

/// What a file with this content holds.
fn whole(content: Content) -> String {
    format!("{} of {}", text(content), size(content))
}

/// What the file holds.
fn read(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut text = [0; TEXT];
    file.read_exact(&mut text)?;
    let size = file.metadata()?.len();
    Ok(format!("{} of {size}", String::from_utf8_lossy(&text)))
}

/// Into the file itself, if there is one.
pub fn fill(path: &Path, content: Content) {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path);
    let mut file = file.unwrap();
    file.set_len(size(content)).unwrap();
    file.write_all(text(content).as_bytes()).unwrap();
}

impl World {
    pub async fn new(seed: u64, disks: Disks) -> Self {
        let shelf = Shelf::new(&ROOTS);
        let library = shelf.open_with(options(&disks, 0)).await;
        let server = serve_library(library.clone(), None).await;
        Self {
            seed,
            random: Random(seed),
            shelf,
            disks,
            shift: 0,
            held: HashMap::new(),
            library,
            server,
            videos: BTreeMap::new(),
            links: HashMap::new(),
            lain: HashMap::new(),
            contents: 0,
            listed: BTreeSet::new(),
            off: BTreeSet::new(),
            was_off: false,
            closed: BTreeSet::new(),
            ignored: BTreeSet::new(),
            around: BTreeSet::new(),
            withheld: Vec::new(),
            upset: HashMap::new(),
            several: BTreeSet::new(),
            unseen: HashMap::new(),
            log: Vec::new(),
            is_limited: false,
        }
    }

    pub fn say(&mut self, what: String) {
        self.log.push(what);
    }

    /// Complete at once, with its time.
    pub fn write(&self, path: &str, content: Content, modified: SystemTime) {
        let path = self.shelf.path(&path.replace(STRAY, ""));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let unfinished = path.with_file_name(".unfinished");
        fill(&unfinished, content);
        let file = File::options().write(true).open(&unfinished).unwrap();
        file.set_modified(modified).unwrap();
        let old = path.metadata();
        if let Disks::Reusing(inodes) = &self.disks {
            inodes.give(&unfinished);
        }
        std::fs::rename(unfinished, path).unwrap();
        if let (Disks::Reusing(inodes), Ok(old)) = (&self.disks, old) {
            inodes.free(&old);
        }
    }

    pub fn some_time(&mut self) -> SystemTime {
        let nanos = self.random.next() % 100_000_000_000_000;
        UNIX_EPOCH + Duration::from_secs(1_700_000_000) + Duration::from_nanos(nanos)
    }

    /// A place where nothing lies, on a disk that is there.
    pub fn free_place(&mut self) -> Option<String> {
        let roots: Vec<_> = ROOTS
            .into_iter()
            .filter(|root| !self.off.contains(root))
            .collect();
        let root = self.random.pick(&roots)?;
        let folder = self
            .random
            .pick(&["", "Severance/", "Severance/Season 1/", "new/"])?;
        let name = self
            .random
            .pick(&["Alien", "brazil", "Contact", "Dune", "e01", "e02", "e03"])?;
        let path = format!("{root}/{folder}{name}.mkv");
        (self.is_free(&path) && !self.is_closed(&path)).then_some(path)
    }

    /// Also on disks that ignore case.
    pub fn is_free(&self, path: &str) -> bool {
        self.videos
            .keys()
            .all(|there| !there.eq_ignore_ascii_case(path))
    }

    pub fn some_video(&mut self) -> Option<String> {
        let there = self
            .videos
            .keys()
            .filter(|path| !self.off.contains(root_of(path)) && !self.is_closed(path));
        let there: Vec<String> = there.cloned().collect();
        self.random.pick(&there)
    }

    /// What an edit makes of it.
    pub fn edited(&mut self, path: &str) -> (Content, SystemTime) {
        let had = self.videos[path].content;
        while !is_near(self.contents + 1, had) {
            self.contents += 1;
        }
        self.written(path)
    }

    /// A new file, which counts as another version of what was at its place.
    pub fn written(&mut self, path: &str) -> (Content, SystemTime) {
        self.contents += 1;
        self.may_replace(path, self.contents);
        (self.contents, self.some_time())
    }

    /// The video there may have been taken for any other copy of it, and so have that one's links.
    pub fn may_replace(&mut self, path: &str, content: Content) {
        let lain = self.lain.get(path).cloned().unwrap_or_default();
        let stray = path.replacen('/', &format!("{STRAY}/"), 1);
        let has_inodes = self.has_inodes();
        for (link, given) in &mut self.links {
            let is_elsewhere = is_elsewhere(&self.videos, (link, given.last), path, has_inodes);
            if given.places.contains(path)
                || given.places.contains(&stray)
                || !given.contents.is_disjoint(&lain)
            {
                // The link's own video keeps it when it is edited, and so does a copy that has it since the other one was
                // edited or went.
                let is_its_own = self.videos.get(path).is_some_and(|video| {
                    video.known.as_ref() == Some(link) || !video.had.is_disjoint(&given.contents)
                });
                if !is_its_own && is_elsewhere {
                    let new = (link.clone(), path.to_owned(), content);
                    self.withheld.push(new);
                } else {
                    given.contents.insert(content);
                }
            }
        }
    }

    /// Once a link's own video is gone too, the new file may have been taken for its next version.
    pub fn release(&mut self) {
        let has_inodes = self.has_inodes();
        let (videos, links) = (&self.videos, &self.links);
        let is_free = |(link, path, _): &mut (String, String, Content)| {
            !is_elsewhere(videos, (link, links[link].last), path, has_inodes)
        };
        let free: Vec<_> = self.withheld.extract_if(.., is_free).collect();
        for (link, _, content) in free {
            self.links.get_mut(&link).unwrap().contents.insert(content);
        }
    }

    pub fn is_closed(&self, path: &str) -> bool {
        self.closed
            .iter()
            .any(|folder| Path::new(path).starts_with(folder))
    }

    pub fn has_inodes(&self) -> bool {
        !matches!(self.disks, Disks::Without)
    }

    /// Notes which inodes the files have, as far as they can be seen.
    fn note_inodes(&mut self) {
        let Disks::Reusing(inodes) = &self.disks else {
            return;
        };
        for (path, video) in &self.videos {
            let root = root_of(path);
            let place = if path.contains(STRAY) {
                path.replace(STRAY, "")
            } else if self.off.contains(root) {
                path.replacen(root, &format!("{root}.away"), 1)
            } else {
                path.clone()
            };
            if let Ok(file) = self.shelf.path(&place).metadata() {
                let held = self.held.entry(inodes.of(&file)).or_default();
                held.insert(video.content);
            }
        }
    }

    pub fn upset(&mut self, content: Content) {
        *self.upset.entry(content).or_default() += 1;
    }

    /// Notes that the video at `from` may be at `to` now.
    pub fn moves(&mut self, from: &str, to: &str) {
        // Within a root, a scan sees both places, and the inode proves it.
        if !self.has_inodes() || root_of(from) != root_of(to) {
            self.upset(self.videos[from].content);
        }
        for given in self.links.values_mut() {
            if given.places.contains(from) {
                given.places.insert(to.to_owned());
            }
        }
        self.note();
        let content = self.videos[from].content;
        if !self.listed.contains(&content) {
            // Nobody knows that it comes from elsewhere.
            self.may_replace(to, content);
        }
        if let Some(mut video) = self.videos.remove(from) {
            if video.is_replaced {
                video.first = None;
            }
            self.videos.insert(to.to_owned(), video);
            self.release();
        }
    }

    /// Copies a file, with its time as far as the disk keeps it.
    pub fn copy(&mut self, from: &str, to: &str) -> SystemTime {
        let video = &self.videos[from];
        let mut time = video.modified;
        if root_of(to) == "More" {
            let seconds = time.duration_since(UNIX_EPOCH).unwrap().as_secs();
            time = UNIX_EPOCH + Duration::from_secs(seconds / 2 * 2);
        }
        let content = video.content;
        self.write(to, content, time);
        if !self.listed.contains(&content) {
            // Both copies are new, and this one may be another version of what lay there.
            self.may_replace(to, content);
        }
        // A new version that also lies elsewhere may be another video.
        let video = self.videos.get_mut(from).unwrap();
        if video.is_replaced {
            video.first = None;
        }
        time
    }

    pub fn remove(&self, path: &str) {
        let path = path.replace(STRAY, "");
        if let Disks::Reusing(inodes) = &self.disks {
            inodes.free(&self.shelf.path(&path).metadata().unwrap());
        }
        self.shelf.remove(&path);
    }

    pub fn copies(&self) -> HashMap<Content, usize> {
        let mut copies = HashMap::new();
        for video in self.videos.values() {
            *copies.entry(video.content).or_default() += 1;
        }
        copies
    }

    /// Notes what lies where.
    pub fn note(&mut self) {
        self.note_inodes();
        self.several.extend(
            self.copies()
                .iter()
                .filter(|(_, n)| **n > 1)
                .map(|(c, _)| c),
        );
        for (path, video) in &self.videos {
            self.around.insert(video.content);
            self.lain
                .entry(path.clone())
                .or_default()
                .insert(video.content);
        }
    }

    pub fn rename(&self, from: &str, to: &str) {
        self.shelf.rename(from, to);
    }

    pub fn crosses_disks(from: &str, to: &str) -> bool {
        (root_of(from) == "More") != (root_of(to) == "More")
    }

    /// Asks for a video at any moment, as a player does.
    pub async fn play(&mut self) {
        let links: Vec<&String> = self.links.keys().collect();
        let Some(link) = self.random.pick(&links).cloned() else {
            return;
        };
        self.release();
        let path = link.strip_prefix("https://media.example").unwrap();
        let range = format!("bytes=0-{}", TEXT - 1);
        let reply = self.server.get(path, &[("range", &range)]).await;
        assert_ne!(reply.status, StatusCode::OK);
        if reply.status == StatusCode::PARTIAL_CONTENT {
            let range = reply.headers["content-range"].to_str().unwrap();
            let size = range.rsplit_once('/').unwrap().1;
            let body = format!("{} of {size}", String::from_utf8_lossy(&reply.body));
            let is_right = |content: &Content| whole(*content) == body;
            let given = &self.links[&link];
            assert!(
                given.contents.iter().any(is_right),
                "{link} plays {body}, not {:?}",
                given.contents
            );
        }
    }

    /// Lets the library see everything, and compares.
    pub async fn settle(&mut self) {
        self.say("settle".to_owned());
        // Until everything new was seen twice, and until no root has to be looked at for another's sake.
        self.library.look_now().await;
        self.library.rescan().await;
        self.release();
        let id = |link: &str| -> MediaId { link.rsplit('/').nth(1).unwrap().parse().unwrap() };

        self.note();
        let copies = self.copies();
        let closed = std::mem::take(&mut self.closed);
        let is_ignored = |path: &str| {
            self.ignored
                .iter()
                .any(|folder| Path::new(path).starts_with(folder))
        };
        let is_closed = |path: &str| {
            closed
                .iter()
                .any(|folder| Path::new(path).starts_with(folder))
        };
        for (path, video) in &mut self.videos {
            let root = root_of(path);
            // Another file of the same size may be what a replaced one was.
            let is_like = |other: &Content| {
                !video.had.contains(other) && video.had.iter().any(|had| size(*had) == size(*other))
            };
            // So may one that had its inode.
            let has_shared = self.held.values().any(|held| {
                let had = held.intersection(&video.had);
                let mut pairs = had.flat_map(|had| held.iter().map(move |other| (*had, *other)));
                pairs.any(|(had, other)| !video.had.contains(&other) && is_near(had, other))
            });
            let is_doubtful = self.was_off || self.around.iter().any(is_like) || has_shared;
            let is_stray = path.contains(STRAY);
            let is_off = self.off.contains(root) && !is_stray;
            let upset = self.upset.get(&video.content).copied().unwrap_or_default();
            let excused = upset > 1 && self.several.contains(&video.content)
                || video.is_replaced && is_doubtful;
            if excused {
                video.first = None;
            }
            if let Some(first) = &video.first {
                let file = self.library.file(&id(first));
                let file = match file {
                    // One that is left out goes on playing.
                    None if is_closed(path) && !is_ignored(path) => continue,
                    // It came there just before the disk went, and nobody knows yet.
                    None if is_off && video.place.as_ref() != Some(path) => continue,
                    file => file.unwrap_or_else(|| panic!("{path} isn't found under {first}")),
                };
                // Another copy of the video may answer for it, or may have, on a disk that is away.
                let there = place(&self.shelf, &file.path);
                let is_itself = there == path.replace(STRAY, "");
                let is_away =
                    !file.is_available && (self.off.contains(root_of(&there)) || is_closed(&there));
                assert!(
                    is_itself || is_away || copies[&video.content] > 1,
                    "{path} {first}"
                );
                assert!(file.is_available || is_away, "{path} {first}");
                if file.is_available {
                    let body = read(&file.path).unwrap();
                    assert_eq!(body, whole(video.content), "{path} {first}");
                }
            }
            if is_off || is_closed(path) {
                continue;
            }
            let plain = path.replace(STRAY, "");
            let item = at(&self.library, &plain);
            // One that lies where a video of the missing disk belongs isn't listed.
            let Some(item) = item.filter(|item| item.available) else {
                assert!(is_stray, "{path} isn't listed");
                continue;
            };
            let link = item.url(&self.shelf.settings.public_url);
            let given = self.links.entry(link.clone()).or_default();
            assert!(
                given.contents.is_empty() || given.contents.contains(&video.content),
                "{path} took {link}, which stood for {:?}",
                given.contents
            );
            given.contents.insert(video.content);
            self.listed.insert(video.content);
            video.known = Some(link.clone());
            video.place = Some(path.clone());
            video.first.get_or_insert(link);
            (video.is_replaced, video.is_same_file) = (false, true);
            video.had = BTreeSet::from([video.content]);
        }

        for (link, given) in &mut self.links {
            let Some(file) = self.library.file(&id(link)) else {
                continue;
            };
            let mut path = place(&self.shelf, &file.path);
            if file.is_available {
                let body = read(&file.path);
                let body = body.unwrap_or_else(|error| panic!("{link}, {path}: {error}"));
                let is_it = |content: &&Content| whole(**content) == body;
                given.last = given.contents.iter().find(is_it).copied();
                assert!(
                    given.last.is_some(),
                    "{link} plays {body} at {path}, not {:?}",
                    given.contents
                );
                if self.off.contains(root_of(&path)) {
                    path = path.replacen('/', &format!("{STRAY}/"), 1);
                }
            }
            let item = at(&self.library, &path.replace(STRAY, ""));
            let url = item.map(|item| item.url(&self.shelf.settings.public_url));
            if url.as_ref() == Some(link) {
                given.places.clear();
            } else {
                // A copy answers for one that was deleted. Once no copy is left, what comes to its old place is its next
                // version.
                let videos = &self.videos;
                given.places.retain(|old| !videos.contains_key(old));
            }
            given.places.insert(path);
        }
        for (path, contents) in &mut self.lain {
            if let Some(video) = self.videos.get(path) {
                *contents = BTreeSet::from([video.content]);
            } else {
                // One that is elsewhere now went there.
                contents.retain(|content| !copies.contains_key(content));
            }
        }
        self.upset.clear();
        self.several.clear();
        // Of what is away nothing was decided.
        let off = &self.off;
        self.withheld
            .retain(|(_, path, _)| off.contains(root_of(path)) || is_closed(path));
        self.around.clear();
        for held in self.held.values_mut() {
            held.retain(|content| copies.contains_key(content));
        }
        self.closed = closed;
        self.was_off = !self.off.is_empty() || !self.closed.is_empty();
    }
}

/// Where a file lies, also when the settings name its root by one of the links to it.
fn place(shelf: &Shelf, path: &Path) -> String {
    let inside = path.strip_prefix(shelf.path("")).unwrap();
    let inside = match inside.strip_prefix("links") {
        Ok(linked) => linked.iter().skip(1).collect(),
        Err(_) => inside.to_owned(),
    };
    inside.to_str().unwrap().to_owned()
}

/// Whether the video that was listed under the link is at another path, and shows that it may be it; or a listed one
/// that holds the same as the link gave last.
fn is_elsewhere(
    videos: &BTreeMap<String, Video>,
    (link, last): (&str, Option<Content>),
    path: &str,
    has_inodes: bool,
) -> bool {
    videos.iter().any(|(there, video)| {
        let is_unchanged = video.had.len() == 1;
        // With another size the same inode proves nothing.
        let is_edited = video.had.iter().all(|had| is_near(*had, video.content));
        let is_its_own = video.known.as_deref() == Some(link)
            && (is_unchanged || has_inodes && video.is_same_file && is_edited);
        let is_copy = video.known.is_some() && is_unchanged && last == Some(video.content);
        there != path && (is_its_own || is_copy)
    })
}

impl Drop for World {
    fn drop(&mut self) {
        for folder in &self.closed {
            let _ =
                std::fs::set_permissions(self.shelf.path(folder), PermissionsExt::from_mode(0o755));
        }
        if std::thread::panicking() {
            let last = self.log.len().saturating_sub(60);
            eprintln!("seed {}:\n{}", self.seed, self.log[last..].join("\n"));
        }
    }
}
