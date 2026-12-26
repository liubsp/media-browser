//! Random ordinary actions on the files, with scans at any moment. Whatever happens, a video that is still there
//! answers under the first link it ever had, and no link gives another video.
//!
//! The test keeps its own book of what lies where. Two things it lets the library do, since nothing on the disk tells
//! better: a new file at a video's last place counts as that video in another version, and where several copies of one
//! video are moved between disks or removed at once, they may get new links.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::{Duration, Instant};

use media_browser_server::library::Options;
use tokio::task::JoinSet;

use self::world::{Disks, Video, World, fill, root_of};
use crate::replaced::Inodes;
use crate::shelf::quick;
use crate::support::serve_library;

mod deletions;
mod world;

/// The first two are on one disk. The third is on another, which keeps only every other second.
const ROOTS: [&str; 3] = ["Media", "Shared", "More"];

/// Marks the paths of files that lie where a disk isn't mounted.
const STRAY: &str = "!";

impl World {
    async fn act(&mut self) {
        self.note();
        let action = self.random.below(115);
        let video = self.some_video();
        match (action, video) {
            (0..14, _) | (14..86, None) => {
                let Some(path) = self.free_place() else {
                    return;
                };
                if self.videos.len() > 15 {
                    return;
                }
                self.add(path);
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
                self.videos.insert(to, Video::new(content, modified));
            }
            (62..68, Some(from)) => {
                let Some(to) = self.free_place() else { return };
                self.say(format!("copy {from} {to}, then delete the original"));
                self.move_by_copy(&from, &to).await;
            }
            (68..76, Some(path)) => {
                let is_edit = self.random.one_in(3);
                let in_place = is_edit || self.random.one_in(3);
                self.replace(&path, in_place, is_edit);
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
                        is_replaced: true,
                        ..Video::new(content, modified)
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
                if self.random.one_in(3) {
                    self.name_a_root_anew();
                }
                self.shift += self.random.next() % 2;
                let options = options(&self.disks, self.shift);
                self.library = self.shelf.open_with(options).await;
                self.server = serve_library(self.library.clone(), None).await;
                self.is_limited = false;
            }
            (100..104, Some(from)) => {
                let Some(to) = self.free_place() else { return };
                if Self::crosses_disks(&from, &to) {
                    return;
                }
                self.say(format!("edit {from}, rename it {to}, put another there"));
                self.replace(&from, true, true);
                self.moves(&from, &to);
                self.rename(&from, &to);
                self.add(from);
            }
            (104..109, _) => self.open_or_close(),
            (112..115, _) if !self.is_limited => self.hide_or_show().await,
            (109..112, _) if !self.is_limited => self.copy_a_root().await,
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

    fn add(&mut self, path: String) {
        self.say(format!("add {path}"));
        let (content, modified) = self.written(&path);
        self.write(&path, content, modified);
        self.videos.insert(path, Video::new(content, modified));
    }

    fn replace(&mut self, path: &str, in_place: bool, is_edit: bool) {
        self.say(format!("replace {path}, in place: {in_place}"));
        let had = self.videos[path].content;
        let (content, modified) = if is_edit {
            self.edited(path)
        } else {
            self.written(path)
        };
        let is_moved = self.is_moved(path);
        let copies = self.videos.values().filter(|video| video.content == had);
        let has_copies = copies.count() > 1 || self.upset.contains_key(&had);
        self.upset(had);
        let video = self.videos.get_mut(path).unwrap();
        if is_moved || has_copies || video.is_replaced {
            video.first = None;
        }
        (video.content, video.modified, video.is_replaced) = (content, modified, true);
        video.is_same_file &= in_place;
        video.had.insert(content);
        if in_place {
            fill(&self.shelf.path(path), content);
            self.shelf.set_modified(path, modified);
        } else {
            self.write(path, content, modified);
        }
    }

    /// The settings name a root by another path, which leads to the same folder.
    fn name_a_root_anew(&mut self) {
        let index = self.random.below(ROOTS.len());
        if self.off.contains(ROOTS[index]) {
            return;
        }
        self.say(format!("another path for {}", ROOTS[index]));
        let links = self.shelf.path("links");
        std::fs::create_dir_all(&links).unwrap();
        let folder = links.join(self.random.next().to_string());
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join(ROOTS[index]);
        std::os::unix::fs::symlink(self.shelf.path(ROOTS[index]), &path).unwrap();
        self.shelf.settings.roots[index].path = path;
        // Nothing there is a new version of what was known.
        self.was_off = true;
    }

    /// Everything in a root is copied to a new disk, which takes its place.
    async fn copy_a_root(&mut self) {
        let root = ROOTS[self.random.below(ROOTS.len())];
        if self.off.contains(root) || !self.closed.is_empty() {
            return;
        }
        self.settle().await;
        self.say(format!("all of {root} is copied to a new disk"));
        self.library.close().await;
        let old = format!("{root}.old");
        self.rename(root, &old);
        std::fs::create_dir(self.shelf.path(root)).unwrap();
        for (path, video) in &self.videos {
            if root_of(path) == root {
                self.write(path, video.content, video.modified);
            }
        }
        std::fs::remove_dir_all(self.shelf.path(&old)).unwrap();
        let options = options(&self.disks, self.shift);
        self.library = self.shelf.open_with(options).await;
        self.server = serve_library(self.library.clone(), None).await;
        self.settle().await;
    }

    fn open_or_close(&mut self) {
        let is_closed = |folder: &String| !self.ignored.contains(folder);
        let closed = self.closed.iter().find(|folder| is_closed(folder));
        if let Some(folder) = closed.cloned() {
            self.closed.remove(&folder);
            self.say(format!("open {folder}"));
            self.allow(&folder, 0o755);
            self.returns(&folder);
            return;
        }
        let folder = self
            .random
            .pick(&["Severance", "Severance/Season 1", "new"]);
        let folder = format!("{}/{}", ROOTS[self.random.below(3)], folder.unwrap());
        if self.off.contains(root_of(&folder))
            || !self.shelf.path(&folder).exists()
            || self.is_closed(&folder)
            || self.closed.iter().any(|closed| closed.starts_with(&folder))
        {
            return;
        }
        // Some hide a video that was elsewhere, and another takes its place.
        let hidden = self.some_video().filter(|from| {
            let to = format!("{folder}/hidden.mkv");
            !Self::crosses_disks(from, &to) && self.is_free(&to)
        });
        if let Some(from) = &hidden {
            let to = format!("{folder}/hidden.mkv");
            self.say(format!("rename {from} {to}"));
            self.moves(from, &to);
            self.rename(from, &to);
        }
        self.say(format!("close {folder}"));
        self.allow(&folder, 0o000);
        self.closed.insert(folder.clone());
        self.goes(folder);
        if let Some(from) = hidden.filter(|from| !self.is_closed(from)) {
            self.add(from);
        }
    }

    /// By a line in the root's `.mediaignore`.
    async fn hide_or_show(&mut self) {
        if let Some(folder) = self.ignored.pop_first() {
            self.say(format!("show {folder}"));
            self.closed.remove(&folder);
            self.returns(&folder);
            self.write_rules(root_of(&folder));
            return;
        }
        let folder = self
            .random
            .pick(&["Severance", "Severance/Season 1", "new"]);
        let folder = format!("{}/{}", ROOTS[self.random.below(3)], folder.unwrap());
        if self.off.contains(root_of(&folder)) || !self.closed.is_empty() {
            return;
        }
        // Afterwards nobody looks where a video went that was moved just before.
        self.settle().await;
        self.say(format!("hide {folder}"));
        self.closed.insert(folder.clone());
        self.ignored.insert(folder.clone());
        self.write_rules(root_of(&folder));
        self.goes(folder);
    }

    fn write_rules(&self, root: &str) {
        let folders = self.ignored.iter().filter(|folder| root_of(folder) == root);
        let lines: Vec<&str> = folders.map(|folder| &folder[root.len()..]).collect();
        let rules = lines.join("\n");
        self.shelf.write(&format!("{root}/.mediaignore"), rules);
    }

    fn allow(&self, folder: &str, mode: u32) {
        let permissions = PermissionsExt::from_mode(mode);
        std::fs::set_permissions(self.shelf.path(folder), permissions).unwrap();
    }

    /// What happens while a root or a folder is away shows only when it is back.
    fn goes(&mut self, what: String) {
        self.note();
        let since = (self.upset.clone(), self.several.clone());
        self.unseen.insert(what, since);
        self.was_off = true;
    }

    fn returns(&mut self, what: &str) {
        let (upset, several) = self.unseen.remove(what).unwrap_or_default();
        for (content, times) in upset {
            *self.upset.entry(content).or_default() += times;
        }
        self.several.extend(several);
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
        self.videos.get_mut(to).unwrap().is_same_file = false;
        self.release();
        self.videos.get_mut(to).unwrap().modified = modified;
        self.remove(from);
    }

    fn mount_or_unmount(&mut self) {
        let root = ROOTS[self.random.below(ROOTS.len())];
        let away = format!("{root}.away");
        if self.off.remove(root) {
            self.say(format!("mount {root}"));
            let _ = std::fs::remove_dir_all(self.shelf.path(root));
            self.returns(root);
            self.rename(&away, root);
            self.videos
                .retain(|path, _| !path.starts_with(&format!("{root}{STRAY}/")));
            return;
        }
        // A root without a known video can't be told from the folder it is mounted on.
        let is_known = |(path, video): (&String, &Video)| {
            root_of(path) == root && video.first.is_some() && !self.is_moved(path)
        };
        let has_closed = self.closed.iter().any(|folder| root_of(folder) == root);
        if has_closed || !self.videos.iter().any(is_known) {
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
        self.goes(root.to_owned());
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
                self.videos.insert(path, Video::new(content, modified));
            }
        }
    }
}

/// Stops after the steps or the time.
async fn run(seed: u64, disks: Disks, steps: usize, time: Duration) -> usize {
    let started = Instant::now();
    let mut world = World::new(seed, disks).await;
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

fn options(disks: &Disks, shift: u64) -> Options {
    let disks = disks.clone();
    Options {
        // Nothing counts before it was seen twice.
        settle: Duration::from_millis(3),
        node: Box::new(move |file| {
            let inode = match &disks {
                Disks::Lasting => file.ino(),
                Disks::Reusing(inodes) => inodes.of(file),
                Disks::Without => return None,
            };
            Some((file.dev() + shift, inode))
        }),
        gather: Duration::from_millis(5),
        ..quick()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_ordinary_action_breaks_a_link() {
    let time = Duration::from_secs(20);
    tokio::join!(
        run(1, Disks::Lasting, 150, time),
        run(2, Disks::Without, 150, time),
        run(3, Disks::Reusing(Inodes::default()), 150, time)
    );
}

/// For as many seconds as RANDOM_SECONDS says, from the seed RANDOM_SEED.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes as long as it is told to"]
async fn no_ordinary_action_breaks_a_link_for_long() {
    run_for_long(|seed| match seed % 2 {
        0 => Disks::Lasting,
        _ => Disks::Without,
    })
    .await;
}

/// The same on the usual disks of Linux.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes as long as it is told to"]
async fn no_ordinary_action_breaks_a_link_where_inodes_are_used_again() {
    run_for_long(|_| Disks::Reusing(Inodes::default())).await;
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |value| value.parse().unwrap())
}

async fn run_for_long(disks: fn(u64) -> Disks) {
    let time = Duration::from_secs(number("RANDOM_SECONDS", 60));
    let started = Instant::now();
    let mut seed = number("RANDOM_SEED", 1000);
    let mut steps = 0;
    while started.elapsed() < time {
        let left = time.saturating_sub(started.elapsed());
        let mut runs = JoinSet::new();
        for seed in seed..seed + 4 {
            runs.spawn(run(seed, disks(seed), 400, left));
        }
        while let Some(done) = runs.join_next().await {
            steps += done.unwrap();
        }
        seed += 4;
        eprintln!("{steps} steps, next seed {seed}");
    }
}
