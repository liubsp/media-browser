//! Random ordinary actions on the files, with scans at any moment. Whatever happens, a video that is still there
//! answers under the first link it ever had, and no link gives another video.
//!
//! The test keeps its own book of what lies where. Two things it lets the library do, since nothing on the disk tells
//! better: a new file at a video's last place counts as that video in another version, and where several copies of one
//! video are moved between disks or removed at once, they may get new links.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use media_browser_server::library::{Library, Options};
use media_browser_server::link::MediaId;
use media_browser_server::stream::MediaFiles;

use tokio::task::JoinSet;

use crate::shelf::{Shelf, at, quick};
use crate::support::{Server, serve_library};

/// The first two are on one disk. The third is on another, which keeps only every other second.
const ROOTS: [&str; 3] = ["Media", "Shared", "More"];

/// Marks the paths of files that lie where a disk isn't mounted.
const STRAY: &str = "!";

/// SplitMix64.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, limit: usize) -> usize {
        (self.next() % limit as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len())].clone())
    }
}

type Content = usize;

/// A file that is there.
struct Video {
    content: Content,
    modified: SystemTime,
    /// The link it has to answer under, once it was listed.
    first: Option<String>,
    /// Whether it was replaced since the last settling, and may not be moved too then.
    is_replaced: bool,
}

/// What a link may give.
#[derive(Default)]
struct Given {
    contents: BTreeSet<Content>,
    /// Where its video was since it was last known.
    places: BTreeSet<String>,
}

struct World {
    seed: u64,
    random: Random,
    shelf: Shelf,
    options: fn() -> Options,
    library: Library,
    server: Server,
    videos: BTreeMap<String, Video>,
    links: HashMap<String, Given>,
    /// The contents that lay at each place since it was last known, and the last one before.
    lain: HashMap<String, BTreeSet<Content>>,
    contents: usize,
    /// Contents that were there at a settling.
    listed: BTreeSet<Content>,
    /// Roots whose disk is away.
    off: BTreeSet<&'static str>,
    /// Whether one was away at any time since the last settling.
    was_off: bool,
    /// Copies of a content that went, or changed disks, since the last settling.
    upset: HashMap<Content, usize>,
    /// Contents that had several copies since the last settling.
    several: BTreeSet<Content>,
    /// The same as `upset` of roots that went away before a scan, which will see it once they are back.
    unseen: HashMap<&'static str, (HashMap<Content, usize>, BTreeSet<Content>)>,
    log: Vec<String>,
    /// Whether the server is down, or can't write: then it isn't restarted.
    is_limited: bool,
}

fn root_of(path: &str) -> &'static str {
    let name = path.split('/').next().unwrap().trim_end_matches(STRAY);
    ROOTS.into_iter().find(|root| *root == name).unwrap()
}

/// Of a file with this content: sizes repeat, as they do now and then.
fn bytes(content: Content) -> String {
    let text = format!("video {content} ");
    let size = 40 + content % 37;
    text.chars().cycle().take(size).collect()
}

impl World {
    async fn new(seed: u64, options: fn() -> Options) -> Self {
        let shelf = Shelf::new(&ROOTS);
        let library = shelf.open_with(options()).await;
        let server = serve_library(library.clone(), None).await;
        Self {
            seed,
            random: Random(seed),
            shelf,
            options,
            library,
            server,
            videos: BTreeMap::new(),
            links: HashMap::new(),
            lain: HashMap::new(),
            contents: 0,
            listed: BTreeSet::new(),
            off: BTreeSet::new(),
            was_off: false,
            upset: HashMap::new(),
            several: BTreeSet::new(),
            unseen: HashMap::new(),
            log: Vec::new(),
            is_limited: false,
        }
    }

    fn say(&mut self, what: String) {
        self.log.push(what);
    }

    /// Complete at once, with its time.
    fn write(&self, path: &str, content: Content, modified: SystemTime) {
        let path = self.shelf.path(&path.replace(STRAY, ""));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let unfinished = path.with_file_name(".unfinished");
        std::fs::write(&unfinished, bytes(content)).unwrap();
        let file = std::fs::File::options()
            .write(true)
            .open(&unfinished)
            .unwrap();
        file.set_modified(modified).unwrap();
        std::fs::rename(unfinished, path).unwrap();
    }

    fn some_time(&mut self) -> SystemTime {
        let nanos = self.random.next() % 100_000_000_000_000;
        UNIX_EPOCH + Duration::from_secs(1_700_000_000) + Duration::from_nanos(nanos)
    }

    /// A place where nothing lies, on a disk that is there.
    fn free_place(&mut self) -> Option<String> {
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
        self.is_free(&path).then_some(path)
    }

    /// Also on disks that ignore case.
    fn is_free(&self, path: &str) -> bool {
        self.videos
            .keys()
            .all(|there| !there.eq_ignore_ascii_case(path))
    }

    fn some_video(&mut self) -> Option<String> {
        let there = self
            .videos
            .keys()
            .filter(|path| !self.off.contains(root_of(path)));
        let there: Vec<String> = there.cloned().collect();
        self.random.pick(&there)
    }

    /// A new file, which counts as another version of what was at its place.
    fn written(&mut self, path: &str) -> (Content, SystemTime) {
        self.contents += 1;
        self.may_replace(path, self.contents);
        (self.contents, self.some_time())
    }

    /// The video there may have been taken for any other copy of it, and so have that one's links.
    fn may_replace(&mut self, path: &str, content: Content) {
        let lain = self.lain.get(path).cloned().unwrap_or_default();
        let stray = path.replacen('/', &format!("{STRAY}/"), 1);
        for given in self.links.values_mut() {
            if given.places.contains(path)
                || given.places.contains(&stray)
                || !given.contents.is_disjoint(&lain)
            {
                given.contents.insert(content);
            }
        }
    }

    fn has_inodes(&self) -> bool {
        let there = std::fs::metadata(self.shelf.path("")).unwrap();
        ((self.options)().node)(&there).is_some()
    }

    fn upset(&mut self, content: Content) {
        *self.upset.entry(content).or_default() += 1;
    }

    /// Notes that the video at `from` may be at `to` now.
    fn moves(&mut self, from: &str, to: &str) {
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
        }
    }

    /// Copies a file, with its time as far as the disk keeps it.
    fn copy(&mut self, from: &str, to: &str) -> SystemTime {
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

    fn remove(&self, path: &str) {
        self.shelf.remove(&path.replace(STRAY, ""));
    }

    fn copies(&self) -> HashMap<Content, usize> {
        let mut copies = HashMap::new();
        for video in self.videos.values() {
            *copies.entry(video.content).or_default() += 1;
        }
        copies
    }

    /// Notes what lies where.
    fn note(&mut self) {
        self.several.extend(
            self.copies()
                .iter()
                .filter(|(_, n)| **n > 1)
                .map(|(c, _)| c),
        );
        for (path, video) in &self.videos {
            self.lain
                .entry(path.clone())
                .or_default()
                .insert(video.content);
        }
    }

    fn rename(&self, from: &str, to: &str) {
        self.shelf.rename(from, to);
    }

    fn crosses_disks(from: &str, to: &str) -> bool {
        (root_of(from) == "More") != (root_of(to) == "More")
    }

    async fn act(&mut self) {
        self.note();
        let action = self.random.below(100);
        let video = self.some_video();
        match (action, video) {
            (0..14, _) | (14..86, None) => {
                let Some(path) = self.free_place() else {
                    return;
                };
                if self.videos.len() > 15 {
                    return;
                }
                self.say(format!("add {path}"));
                let (content, modified) = self.written(&path);
                self.write(&path, content, modified);
                self.videos.insert(
                    path,
                    Video {
                        content,
                        modified,
                        first: None,
                        is_replaced: false,
                    },
                );
            }
            (14..38, Some(from)) => {
                let Some(to) = self.free_place() else { return };
                if Self::crosses_disks(&from, &to) {
                    self.say(format!("move {from} to the other disk {to}"));
                    self.move_by_copy(&from, &to).await;
                } else {
                    self.say(format!("rename {from} {to}"));
                    self.moves(&from, &to);
                    self.rename(&from, &to);
                }
            }
            (38..46, Some(from)) => {
                let name = from.rsplit_once('/').unwrap();
                let other = if name.1.starts_with(char::is_uppercase) {
                    name.1.to_lowercase()
                } else {
                    name.1.to_uppercase().replace(".MKV", ".mkv")
                };
                let to = format!("{}/{other}", name.0);
                if to == from || self.videos.contains_key(&to) {
                    return;
                }
                self.say(format!("rename {from} {to}"));
                self.moves(&from, &to);
                self.rename(&from, &to);
            }
            (46..54, Some(one)) => {
                let Some(two) = self.some_video() else { return };
                if one == two || Self::crosses_disks(&one, &two) {
                    return;
                }
                self.say(format!("swap {one} {two}"));
                let between = format!("{}/.between", root_of(&one));
                for (from, to) in [(&one, &between), (&two, &one), (&between, &two)] {
                    self.moves(from, to);
                    self.rename(from, to);
                }
            }
            (54..62, Some(from)) => {
                let Some(to) = self.free_place() else { return };
                self.say(format!("copy {from} {to}"));
                let modified = self.copy(&from, &to);
                let content = self.videos[&from].content;
                self.videos.insert(
                    to,
                    Video {
                        content,
                        modified,
                        first: None,
                        is_replaced: false,
                    },
                );
            }
            (62..68, Some(from)) => {
                let Some(to) = self.free_place() else { return };
                self.say(format!("copy {from} {to}, then delete the original"));
                self.move_by_copy(&from, &to).await;
            }
            (68..76, Some(path)) => {
                self.say(format!("replace {path}"));
                let had = self.videos[&path].content;
                let (content, modified) = self.written(&path);
                let is_moved = self.is_moved(&path);
                let has_copies = self
                    .videos
                    .values()
                    .filter(|video| video.content == had)
                    .count()
                    > 1
                    || self.upset.contains_key(&had);
                self.upset(had);
                let mut video = self.videos.remove(&path).unwrap();
                if is_moved || has_copies || video.is_replaced {
                    video.first = None;
                }
                (video.content, video.modified, video.is_replaced) = (content, modified, true);
                self.videos.insert(path.clone(), video);
                if self.random.one_in(2) {
                    self.write(&path, content, modified);
                } else {
                    // Into the same file.
                    let file = self.shelf.path(&path);
                    std::fs::write(&file, bytes(content)).unwrap();
                    self.shelf.set_modified(&path, modified);
                }
            }
            (76..79, Some(from)) => {
                let Some(to) = self.some_video() else { return };
                if self.videos[&from].content == self.videos[&to].content {
                    return;
                }
                self.say(format!("copy {from} over {to}"));
                self.upset(self.videos[&to].content);
                let modified = self.copy(&from, &to);
                let content = self.videos[&from].content;
                self.videos.insert(
                    to,
                    Video {
                        content,
                        modified,
                        first: None,
                        is_replaced: true,
                    },
                );
            }
            (79..86, Some(path)) => {
                self.say(format!("delete {path}"));
                let video = self.videos.remove(&path).unwrap();
                self.upset(video.content);
                self.remove(&path);
            }
            (86..92, _) => self.mount_or_unmount(),
            (92..95, _) if !self.is_limited => {
                self.is_limited = true;
                self.say("restart".to_owned());
                self.library.close().await;
                for _ in 0..self.random.below(3) {
                    Box::pin(self.act()).await;
                }
                self.library = self.shelf.open_with((self.options)()).await;
                self.server = serve_library(self.library.clone(), None).await;
                self.is_limited = false;
            }
            (95..100, _) if !self.is_limited => {
                self.is_limited = true;
                self.say("no change can be written for a while".to_owned());
                self.allow_writes(false);
                for _ in 0..3 {
                    Box::pin(self.act()).await;
                }
                self.library.rescan().await;
                self.allow_writes(true);
                self.is_limited = false;
            }
            _ => {}
        }
    }

    fn allow_writes(&self, allow: bool) {
        let mode = if allow { 0o755 } else { 0o555 };
        let permissions = PermissionsExt::from_mode(mode);
        std::fs::set_permissions(&self.shelf.settings.data_dir, permissions).unwrap();
    }

    /// Whether it was elsewhere since the last settling.
    fn is_moved(&self, path: &str) -> bool {
        let first = self.videos[path].first.as_ref();
        first.is_some_and(|link| self.links[link].places.len() > 1)
    }

    async fn move_by_copy(&mut self, from: &str, to: &str) {
        let modified = self.copy(from, to);
        // Both may be listed for a moment.
        self.several.insert(self.videos[from].content);
        // Its time may change, and then it is copied from there.
        if self.random.one_in(2) {
            self.library.rescan().await;
        }
        // Another file now, which only its size and time prove.
        if self.has_inodes() && root_of(from) == root_of(to) {
            self.upset(self.videos[from].content);
        }
        self.moves(from, to);
        self.videos.get_mut(to).unwrap().modified = modified;
        self.remove(from);
    }

    fn mount_or_unmount(&mut self) {
        let root = ROOTS[self.random.below(ROOTS.len())];
        let away = format!("{root}.away");
        if self.off.remove(root) {
            self.say(format!("mount {root}"));
            let _ = std::fs::remove_dir_all(self.shelf.path(root));
            let (upset, several) = self.unseen.remove(root).unwrap_or_default();
            for (content, times) in upset {
                *self.upset.entry(content).or_default() += times;
            }
            self.several.extend(several);
            self.rename(&away, root);
            self.videos
                .retain(|path, _| !path.starts_with(&format!("{root}{STRAY}/")));
            return;
        }
        // A root without a known video can't be told from the folder it is mounted on.
        let is_known = |(path, video): (&String, &Video)| {
            root_of(path) == root && video.first.is_some() && !self.is_moved(path)
        };
        if !self.videos.iter().any(is_known) {
            return;
        }
        self.say(format!("unmount {root}"));
        // Which videos moved to or from it shows only when it is back.
        let moved: Vec<String> = self
            .videos
            .keys()
            .filter(|path| self.is_moved(path))
            .cloned()
            .collect();
        for path in moved {
            let video = self.videos.get_mut(&path).unwrap();
            let link = video.first.as_ref().unwrap();
            if self.links[link]
                .places
                .iter()
                .any(|place| root_of(place) == root)
            {
                video.first = None;
            }
        }
        self.rename(root, &away);
        self.off.insert(root);
        self.note();
        self.unseen
            .insert(root, (self.upset.clone(), self.several.clone()));
        self.was_off = true;
        if self.random.one_in(3) {
            return;
        }
        std::fs::create_dir(self.shelf.path(root)).unwrap();
        for name in ["Stray", "Alien", "brazil"] {
            if self.random.one_in(2) {
                self.say(format!("add {name} where {root} isn't mounted"));
                self.contents += 1;
                let content = self.contents;
                let modified = self.some_time();
                let path = format!("{root}{STRAY}/{name}.mkv");
                for given in self.links.values_mut() {
                    if given.places.contains(&path) {
                        given.contents.insert(content);
                    }
                }
                self.write(&path, content, modified);
                self.videos.insert(
                    path,
                    Video {
                        content,
                        modified,
                        first: None,
                        is_replaced: false,
                    },
                );
            }
        }
    }

    /// Asks for a video at any moment, as a player does.
    async fn play(&mut self) {
        let links: Vec<&String> = self.links.keys().collect();
        let Some(link) = self.random.pick(&links).cloned() else {
            return;
        };
        let path = link.strip_prefix("https://media.example").unwrap();
        let reply = self.server.get(path, &[]).await;
        if reply.status == StatusCode::OK {
            let is_right = |content: &Content| bytes(*content).as_bytes() == reply.body;
            let given = &self.links[&link];
            let body = String::from_utf8_lossy(&reply.body);
            assert!(
                given.contents.iter().any(is_right),
                "{link} plays {body}, not {:?}",
                given.contents
            );
        }
    }

    /// Lets the library see everything, and compares.
    async fn settle(&mut self) {
        self.say("settle".to_owned());
        self.library.rescan().await;
        let id = |link: &str| -> MediaId { link.rsplit('/').nth(1).unwrap().parse().unwrap() };

        self.note();
        let copies = self.copies();
        for (path, video) in &mut self.videos {
            let root = root_of(path);
            let is_stray = path.contains(STRAY);
            let is_off = self.off.contains(root) && !is_stray;
            let upset = self.upset.get(&video.content).copied().unwrap_or_default();
            let excused = upset > 1 && self.several.contains(&video.content)
                || video.is_replaced && self.was_off;
            if excused {
                video.first = None;
            }
            if let Some(first) = &video.first {
                let file = self.library.file(&id(first));
                let file = file.unwrap_or_else(|| panic!("{path} isn't found under {first}"));
                // Another copy of the video may answer for it, or may have, on a disk that is away.
                let there = file.path.strip_prefix(self.shelf.path("")).unwrap();
                let there = root_of(there.to_str().unwrap());
                let is_itself = file.path == self.shelf.path(&path.replace(STRAY, ""));
                let is_away = !file.is_available && self.off.contains(there);
                assert!(
                    is_itself || is_away || copies[&video.content] > 1,
                    "{path} {first}"
                );
                assert!(file.is_available || is_away, "{path} {first}");
                if file.is_available {
                    let body = std::fs::read(&file.path).unwrap();
                    assert_eq!(
                        String::from_utf8(body).unwrap(),
                        bytes(video.content),
                        "{path} {first}"
                    );
                }
            }
            if is_off {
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
            self.links
                .entry(link.clone())
                .or_default()
                .contents
                .insert(video.content);
            self.listed.insert(video.content);
            video.first.get_or_insert(link);
            video.is_replaced = false;
        }

        for (link, given) in &mut self.links {
            let Some(file) = self.library.file(&id(link)) else {
                continue;
            };
            let path = file
                .path
                .strip_prefix(self.shelf.path(""))
                .unwrap()
                .to_str()
                .unwrap();
            let mut path = path.to_owned();
            if file.is_available {
                let body = std::fs::read(&file.path);
                let body = body.unwrap_or_else(|error| panic!("{link}, {path}: {error}"));
                let body = String::from_utf8(body).unwrap();
                let is_right = given.contents.iter().any(|content| bytes(*content) == body);
                assert!(
                    is_right,
                    "{link} plays {body} at {path}, not {:?}",
                    given.contents
                );
                if self.off.contains(root_of(&path)) {
                    path = path.replacen('/', &format!("{STRAY}/"), 1);
                }
            }
            given.places = BTreeSet::from([path]);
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
        self.was_off = !self.off.is_empty();
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let last = self.log.len().saturating_sub(60);
            eprintln!("seed {}:\n{}", self.seed, self.log[last..].join("\n"));
        }
    }
}

/// Stops after the steps or the time.
async fn run(seed: u64, options: fn() -> Options, steps: usize, time: Duration) -> usize {
    let started = Instant::now();
    let mut world = World::new(seed, options).await;
    for step in 0..steps {
        if started.elapsed() > time {
            return step;
        }
        world.act().await;
        if world.random.one_in(4) {
            world.settle().await;
        } else if world.random.one_in(5) {
            world.library.rescan().await;
        } else if world.random.one_in(10) {
            world.play().await;
        }
    }
    world.library.close().await;
    steps
}

fn with_inodes() -> Options {
    Options {
        gather: Duration::from_millis(5),
        ..quick()
    }
}

fn without_inodes() -> Options {
    Options {
        node: |_| None,
        ..with_inodes()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_ordinary_action_breaks_a_link() {
    let time = Duration::from_secs(20);
    tokio::join!(
        run(1, with_inodes, 150, time),
        run(2, without_inodes, 150, time)
    );
}

/// For as many seconds as RANDOM_SECONDS says, from the seed RANDOM_SEED.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes as long as it is told to"]
async fn no_ordinary_action_breaks_a_link_for_long() {
    let number = |name: &str, default: u64| {
        std::env::var(name).map_or(default, |value| value.parse().unwrap())
    };
    let time = Duration::from_secs(number("RANDOM_SECONDS", 60));
    let started = Instant::now();
    let mut seed = number("RANDOM_SEED", 1000);
    let mut steps = 0;
    while started.elapsed() < time {
        let left = time.saturating_sub(started.elapsed());
        let mut runs = JoinSet::new();
        for (seed, options) in (seed..).zip([
            with_inodes as fn() -> Options,
            without_inodes,
            with_inodes,
            without_inodes,
        ]) {
            runs.spawn(run(seed, options, 400, left));
        }
        while let Some(done) = runs.join_next().await {
            steps += done.unwrap();
        }
        seed += 4;
        eprintln!("{steps} steps, next seed {seed}");
    }
}
