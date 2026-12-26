//! What goes with the videos that are to be deleted, as it lies on the disk now. This only looks.
//!
//! A video's subtitles go with it. Pictures, texts, samples and extras go when no other video is left in the video's own
//! folder, which for an episode is also its series'. Whatever isn't known for certain stays, and so does its folder.

use std::collections::{BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use media_browser_names::{Recognised, is_series_folder, is_shelf, recognise};
use rustix::fs::{Mode, OFlags};

use super::kinds::{self, Kind, is_companion, videos_of};
use crate::library::Options;
use crate::library::catalogue::{FolderId, Version};
use crate::library::ignored::Rules;
use crate::library::scan::{node, version};
use crate::library::walk::{self, is_left_out};
use crate::link::MediaId;

/// More pictures and texts in a folder than this for each video are somebody's collection.
const MOST_LEFTOVERS: usize = 30;

/// A larger picture or text is something else.
const LARGEST_LEFTOVER: u64 = 32 << 20;

/// In a folder with more than this, which is no part of what is deleted, nobody looks whether there is a video.
const MOST_ENTRIES: usize = 1000;

/// Tells whether a file is still the one that was shown. Of a link it is the link's own, not its target's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    is_link: bool,
    pub size: u64,
    modified: (i64, i64),
}

/// A file or a link that goes. All paths begin inside the root.
#[derive(Clone, Debug)]
pub struct Going {
    pub inside: PathBuf,
    pub stamp: Stamp,
    /// Once all videos that were asked for at or below this place are gone, and not before.
    pub behind: PathBuf,
    /// If it is a video the library knows.
    pub video: Option<MediaId>,
    /// Whether it is one of those asked for.
    pub is_asked: bool,
}

/// What there is in one root.
#[derive(Clone, Debug, Default)]
pub struct Survey {
    /// Those asked for come first.
    pub files: Vec<Going>,
    /// Folders without anything in them, and what they wait for as a file does, the inner ones first.
    pub empty: Vec<(PathBuf, PathBuf)>,
    /// What stays in folders that would go without it.
    pub staying: BTreeSet<PathBuf>,
    /// Videos that were asked for and aren't there any more.
    pub missing: Vec<MediaId>,
}

/// What a video the library knows is to the deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Asked,
    /// A sample, a trailer or the like.
    Extra,
    /// Another one that the pages show.
    Shown,
    /// One that never could be read.
    Unread,
}

#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub id: MediaId,
    pub version: Version,
    pub role: Role,
}

/// Where a root is.
pub struct Place {
    pub root: PathBuf,
    /// The folder it was at the last scan. In another one, as where its disk isn't mounted, nothing is decided.
    pub folder: FolderId,
    /// The paths of all roots, and which folders they are, as far as that is known. These never go.
    pub roots: Vec<(PathBuf, Option<FolderId>)>,
}

/// A root as the library knows it.
pub struct View {
    pub place: Place,
    /// What the library goes by.
    pub known_rules: Arc<Rules>,
    /// What the disk says now.
    pub rules: Arc<Rules>,
    /// Every video in it that isn't left out.
    pub videos: HashMap<PathBuf, Known>,
    /// Whether samples and trailers come along. Not where one of them was asked for by itself.
    pub with_extras: bool,
    /// Whether only episodes were asked for. What lies around their season's folder is the series' then.
    pub is_series: bool,
}

/// What a folder holds, with all below it that counts as the same.
#[derive(Default)]
struct Level {
    /// Whether a video that was asked for lies here.
    has_asked: bool,
    /// Whether another film or episode stays, and whether the pages show one.
    has_others: bool,
    shows_others: bool,
    /// What goes unless one does.
    along: Vec<Going>,
    empty: Vec<PathBuf>,
    staying: Vec<PathBuf>,
}

impl Level {
    fn stays(&mut self, inside: PathBuf) {
        self.staying.push(inside);
    }

    /// A film or an episode that no page shows, or not as it is.
    fn hides(&mut self, inside: PathBuf) {
        self.has_others = true;
        self.stays(inside);
    }

    fn add(&mut self, below: Self) {
        self.has_asked |= below.has_asked;
        self.has_others |= below.has_others;
        self.shows_others |= below.shows_others;
        self.along.extend(below.along);
        self.empty.extend(below.empty);
        self.staying.extend(below.staying);
    }
}

/// Fails if a folder can't be looked into, where nobody knows then what it holds.
pub fn survey(view: &View) -> io::Result<Survey> {
    view.place.check_root()?;
    let mut survey = Survey::default();
    let asked: Vec<&PathBuf> = view.asked().collect();
    let tops: BTreeSet<PathBuf> = asked.iter().map(|inside| view.own_folder(inside)).collect();
    let is_topmost = |top: &&PathBuf| {
        let mut above = top.ancestors().skip(1);
        !above.any(|above| !above.as_os_str().is_empty() && tops.contains(above))
    };
    for top in tops.iter().filter(is_topmost) {
        view.level(top, &mut survey)?;
    }
    for (inside, video) in &view.videos {
        if video.role == Role::Asked && stamp(&view.place.root, inside)?.is_none() {
            survey.missing.push(video.id);
        }
    }
    // What it held is missing too if the disk went meanwhile.
    view.place.check_root()?;
    survey.files.sort_by(|a, b| {
        let order = |going: &Going| (!going.is_asked, going.inside.clone());
        order(a).cmp(&order(b))
    });
    Ok(survey)
}

impl Place {
    /// Fails if the root's disk is gone or another.
    pub fn check_root(&self) -> io::Result<()> {
        if node(&self.root.metadata()?) == self.folder {
            Ok(())
        } else {
            Err(io::Error::other("the root is another folder than before"))
        }
    }

    pub fn is_root(&self, inside: &Path) -> bool {
        let path = self.root.join(inside);
        let there = path.symlink_metadata().ok().map(|there| node(&there));
        let mut roots = self.roots.iter();
        inside.as_os_str().is_empty()
            || roots.any(|(root, folder)| *root == path || folder.is_some() && *folder == there)
    }
}

impl View {
    /// With the rules as the disk has them now.
    pub fn with_new_rules(self, options: &Options) -> io::Result<Self> {
        let rules = Rules::now(&self.place.root, &self.known_rules, options)?;
        Ok(Self { rules, ..self })
    }

    pub fn count_asked(&self) -> usize {
        self.asked().count()
    }

    fn asked(&self) -> impl Iterator<Item = &PathBuf> {
        let asked = self.videos.iter();
        let asked = asked.filter(|(_, video)| video.role == Role::Asked);
        asked.map(|(inside, _)| inside)
    }

    /// The topmost folder that holds only what a video belongs to; empty for one that lies loose in the root.
    fn own_folder(&self, video: &Path) -> PathBuf {
        let mut own = video.parent().unwrap_or(Path::new(""));
        while self.is_series
            && let (Some(above), Some(inner)) = (own.parent(), own.file_name())
            && above.file_name().is_some_and(|name| is_part(name, inner))
        {
            own = above;
        }
        own.to_owned()
    }

    fn holds(&self, folder: &Path, role: Role) -> bool {
        let mut videos = self.videos.iter();
        videos.any(|(inside, video)| video.role == role && inside.starts_with(folder))
    }

    /// Notes what goes for certain, and returns the rest.
    fn level(&self, folder: &Path, survey: &mut Survey) -> io::Result<Level> {
        let is_root = folder.as_os_str().is_empty();
        let mut level = Level::default();
        let mut videos = Vec::new();
        let mut files = Vec::new();
        for (name, sort) in list(&self.place.root.join(folder))? {
            let inside = folder.join(&name);
            let is_folder = sort == Sort::Folder;
            if !is_folder && !is_left_out(&name) && walk::kind(&name) == walk::Kind::Video {
                videos.push((name, inside));
            } else if !is_folder {
                files.push((name, inside, sort));
            } else if !is_root {
                self.folder(folder, &name, inside, &mut level, survey);
            }
        }

        let mut asked = Vec::new();
        let mut others = Vec::new();
        for (name, inside) in &videos {
            let going = self.video(inside, &mut level)?;
            let names = if going.as_ref().is_some_and(|going| going.is_asked) {
                &mut asked
            } else {
                &mut others
            };
            names.push(name.to_string_lossy().into_owned());
            match going {
                Some(going) if going.is_asked => survey.files.push(going),
                going => level.along.extend(going),
            }
        }
        // One that another program took away is asked for all the same, and so are its subtitles.
        let is_missing = |inside: &&PathBuf| {
            inside.parent() == Some(folder) && !videos.iter().any(|(_, there)| there == *inside)
        };
        for missing in self.asked().filter(is_missing) {
            level.has_asked = true;
            asked.push(file_name(missing));
        }
        self.beside(folder, (&asked, &others), files, &mut level, survey)?;

        if is_root {
            return Ok(Level::default());
        }
        let name = folder.file_name().unwrap_or_default();
        if is_shelf(&name.to_string_lossy()) {
            // It is nobody's own, so who knows whose these are.
            let along = std::mem::take(&mut level.along).into_iter();
            level.staying.extend(along.map(|going| going.inside));
            level.staying.append(&mut level.empty);
        }
        Ok(level.settle(folder, survey))
    }

    /// A video in a folder. What isn't returned stays, and is noted in `level`.
    fn video(&self, inside: &Path, level: &mut Level) -> io::Result<Option<Going>> {
        if self.rules.hide(inside) {
            // To the pages it isn't there, but it is a film or an episode all the same.
            if recognise(inside) == Recognised::Extra {
                level.stays(inside.to_owned());
            } else {
                level.hides(inside.to_owned());
            }
            return Ok(None);
        }
        let known = self.videos.get(inside);
        let role = known.map(|known| known.role);
        level.has_asked |= role == Some(Role::Asked);
        match (known, role) {
            (Some(known), Some(Role::Asked | Role::Extra))
                if role == Some(Role::Asked) || self.with_extras =>
            {
                let there = std::fs::metadata(self.place.root.join(inside));
                let is_same = there.is_ok_and(|there| version(&there) == known.version);
                if let Some(stamp) = stamp(&self.place.root, inside)?.filter(|_| is_same) {
                    let is_asked = role == Some(Role::Asked);
                    return Ok(Some(Going {
                        inside: inside.to_owned(),
                        stamp,
                        behind: inside.to_owned(),
                        video: Some(known.id),
                        is_asked,
                    }));
                }
                level.hides(inside.to_owned());
            }
            (_, Some(Role::Extra | Role::Shown)) => {
                (level.has_others, level.shows_others) = (true, true);
            }
            _ => level.hides(inside.to_owned()),
        }
        Ok(None)
    }

    /// The files beside the videos of a folder, by whose names some belong to them.
    fn beside(
        &self,
        folder: &Path,
        (asked, others): (&[String], &[String]),
        files: Vec<(OsString, PathBuf, Sort)>,
        level: &mut Level,
        survey: &mut Survey,
    ) -> io::Result<()> {
        let names: Vec<&str> = asked.iter().chain(others).map(String::as_str).collect();
        let is_asked = |name: &&str| asked.iter().any(|asked| asked == name);
        let mut leftovers = Vec::new();
        let mut litter = Vec::new();
        for (name, inside, sort) in files {
            let name = name.to_string_lossy();
            let kind = kinds::kind(&name);
            // Of a link only the link goes, so what it leads to doesn't matter.
            let is_link_to_extras = sort == Sort::Link
                && is_companion(OsStr::new(&*name))
                && !self.holds(&inside, Role::Shown);
            let is_file = matches!(sort, Sort::File | Sort::Link);
            if self.rules.match_entry(&inside, false) || !is_file {
                level.stays(inside);
                continue;
            }
            match kind {
                Kind::Subtitles => {
                    let of = videos_of(&names, &name);
                    if !of.is_empty() && of.iter().all(is_asked) {
                        let behind = match of[..] {
                            [video] => folder.join(video),
                            _ => folder.to_owned(),
                        };
                        survey.files.extend(self.going(inside, behind)?);
                    } else {
                        level.along.extend(self.going(inside, folder.to_owned())?);
                    }
                }
                Kind::Leftover => leftovers.push(inside),
                Kind::Litter => litter.push((name.strip_prefix("._").map(str::to_owned), inside)),
                Kind::Closing => {}
                Kind::Unknown if is_link_to_extras => {
                    level.along.extend(self.going(inside, folder.to_owned())?);
                }
                Kind::Unknown => level.stays(inside),
            }
        }
        let are_few = leftovers.len() <= MOST_LEFTOVERS * asked.len().max(1);
        for inside in leftovers {
            let going = self.going(inside.clone(), folder.to_owned())?;
            match going.filter(|going| are_few && going.stamp.size <= LARGEST_LEFTOVER) {
                Some(going) => level.along.push(going),
                None => level.stays(inside),
            }
        }
        for (of, inside) in litter {
            // A Mac keeps in `._name` what the disk has no place for in `name`.
            if of.is_some_and(|of| level.staying.contains(&folder.join(of))) {
                level.stays(inside);
            } else {
                level.along.extend(self.going(inside, folder.to_owned())?);
            }
        }
        Ok(())
    }

    fn going(&self, inside: PathBuf, behind: PathBuf) -> io::Result<Option<Going>> {
        let stamp = stamp(&self.place.root, &inside)?;
        Ok(stamp.map(|stamp| Going {
            inside,
            stamp,
            behind,
            video: None,
            is_asked: false,
        }))
    }

    /// A folder in one that is a video's own.
    fn folder(
        &self,
        around: &Path,
        name: &OsStr,
        inside: PathBuf,
        level: &mut Level,
        survey: &mut Survey,
    ) {
        if self.place.is_root(&inside) {
            return level.hides(inside);
        }
        if is_left_out(name) || self.rules.match_entry(&inside, true) {
            return level.stays(inside);
        }
        let around = around.file_name().unwrap_or_default();
        let is_own = self.holds(&inside, Role::Asked)
            || is_companion(name)
            || self.is_series && is_part(around, name);
        if is_own {
            match self.level(&inside, survey) {
                Ok(below) => level.add(below),
                Err(_) => level.hides(inside),
            }
            return;
        }
        let mut empty = Vec::new();
        let shows = self.holds(&inside, Role::Shown);
        level.shows_others |= shows;
        match self.look_into(&inside, &mut 0, &mut empty) {
            Holds::Nothing => level.empty.extend(empty),
            Holds::Videos => level.hides(inside),
            Holds::Others if shows => level.hides(inside),
            Holds::Others => level.stays(inside),
        }
    }

    /// Whether there is a video in a folder that is no part of what is deleted. In doubt there is.
    fn look_into(&self, folder: &Path, seen: &mut usize, empty: &mut Vec<PathBuf>) -> Holds {
        let Ok(entries) = list(&self.place.root.join(folder)) else {
            return Holds::Videos;
        };
        *seen += entries.len();
        if *seen > MOST_ENTRIES {
            return Holds::Videos;
        }
        let mut holds = Holds::Nothing;
        for (name, sort) in entries {
            let inside = folder.join(&name);
            let is_out = is_left_out(&name) || self.rules.match_entry(&inside, true);
            let below = match sort {
                Sort::Folder if self.place.is_root(&inside) => Holds::Videos,
                Sort::Folder if !is_out => self.look_into(&inside, seen, empty),
                _ if !is_out && walk::kind(&name) == walk::Kind::Video => Holds::Videos,
                _ => Holds::Others,
            };
            holds = holds.max(below);
        }
        empty.push(folder.to_owned());
        holds
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Holds {
    /// Folders at most, which hold nothing either.
    Nothing,
    Others,
    Videos,
}

impl Level {
    /// Decides about what goes only where no other film or episode is left. The folder around this one decides about a
    /// folder in which nothing was asked for.
    fn settle(self, folder: &Path, survey: &mut Survey) -> Self {
        if !self.has_asked {
            return self;
        }
        let along = self.along.into_iter();
        if !self.has_others {
            survey.files.extend(along.map(|going| Going {
                behind: folder.to_owned(),
                ..going
            }));
            let empty = self.empty.into_iter();
            survey
                .empty
                .extend(empty.map(|empty| (empty, folder.to_owned())));
        } else if !self.shows_others {
            survey.staying.extend(along.map(|going| going.inside));
        }
        if !self.shows_others {
            survey.staying.extend(self.staying);
        }
        Self {
            has_asked: true,
            has_others: self.has_others,
            shows_others: self.shows_others,
            ..Self::default()
        }
    }
}

/// Whether the folder `inner` holds a season or an episode of the series whose own folder is around it.
fn is_part(around: &OsStr, inner: &OsStr) -> bool {
    is_series_folder(&around.to_string_lossy(), &inner.to_string_lossy())
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    File,
    Folder,
    Link,
    /// A pipe or the like.
    Other,
}

/// What a folder holds; nothing if it isn't there.
pub fn list(folder: &Path) -> io::Result<Vec<(OsString, Sort)>> {
    let entries = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let sorted = entries.map(|entry| {
        let entry = entry?;
        let kind = entry.file_type()?;
        let sort = if kind.is_symlink() {
            Sort::Link
        } else if kind.is_dir() {
            Sort::Folder
        } else if kind.is_file() {
            Sort::File
        } else {
            Sort::Other
        };
        Ok((entry.file_name(), sort))
    });
    let mut entries = sorted.collect::<io::Result<Vec<_>>>()?;
    entries.sort_by(|(a, _), (b, _)| a.cmp(b));
    Ok(entries)
}

/// What is at this place now, or `None` if nothing is. It fails for what is neither a file nor a link, and for a place
/// that a link leads to, since that lies elsewhere.
pub fn stamp(root: &Path, inside: &Path) -> io::Result<Option<Stamp>> {
    let missing = |error: io::Error| match error.kind() {
        ErrorKind::NotFound => Ok(None),
        _ => Err(error),
    };
    if let Some(folder) = inside.parent()
        && let Err(error) = check_folders(root, folder)
    {
        return missing(error);
    }
    let path = root.join(inside);
    let there = match path.symlink_metadata() {
        Ok(there) => there,
        Err(error) => return missing(error),
    };
    if there.is_symlink() {
        return Ok(Some(Stamp::new(&there)));
    }
    if !there.is_file() {
        return Err(io::Error::other("it is no file"));
    }
    // NFS answers from its memory for up to a minute, unless the file is opened.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    match rustix::fs::open(&path, flags, Mode::empty()) {
        Ok(file) => Ok(Some(Stamp::new(&std::fs::File::from(file).metadata()?))),
        Err(error) => match io::Error::from(error) {
            // A right to read isn't needed to delete.
            error if error.kind() == ErrorKind::PermissionDenied => Ok(Some(Stamp::new(&there))),
            error => missing(error),
        },
    }
}

/// Fails unless this folder and all above it, up to the root, are folders and no links.
pub fn check_folders(root: &Path, inside: &Path) -> io::Result<()> {
    let folders: Vec<&Path> = inside.ancestors().collect();
    for folder in folders.into_iter().rev() {
        // The root itself may be a link.
        let is_root = folder.as_os_str().is_empty();
        if !is_root && !root.join(folder).symlink_metadata()?.is_dir() {
            return Err(ErrorKind::NotADirectory.into());
        }
    }
    Ok(())
}

impl Stamp {
    fn new(there: &Metadata) -> Self {
        Self {
            is_link: there.is_symlink(),
            size: there.len(),
            modified: (there.mtime(), there.mtime_nsec()),
        }
    }
}
