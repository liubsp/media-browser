//! What goes with the videos that are to be deleted, as it lies on the disk now. This only looks.
//!
//! A video's subtitles go with it, and so do the pictures and texts that are named after it. Samples and extras, and
//! other pictures and texts that surely came with it, go when no other video is left in the video's own folder, which for
//! an episode is also its series'. Whatever isn't known for certain stays, and so does its folder.

mod beside;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use media_browser_names::{
    Recognised, is_piece_folder, is_release_of, is_series_folder, is_shelf, recognise,
};

use super::disk::{Place, Sort, Stamp, list, stamp};
use super::kinds::{self, Companion, Kind};
use crate::library::Options;
use crate::library::catalogue::Version;
use crate::library::ignored::Rules;
use crate::library::scan::version;
use crate::library::walk::{self, is_left_out};
use crate::link::MediaId;

/// In a folder with more than this, which is no part of what is deleted, nobody looks whether there is a video.
const MOST_ENTRIES: usize = 1000;

/// What a file that goes is to the question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// A video that was asked for.
    Asked,
    Subtitles,
    /// A picture, a text, a sample and the like.
    Other,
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
    pub what: What,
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

/// A root as the library knows it.
pub struct View {
    pub options: Arc<Options>,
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

    fn shows(&mut self) {
        (self.has_others, self.shows_others) = (true, true);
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

/// The videos of one folder by their names. A name that isn't UTF-8 is like no other, so nothing belongs to it.
#[derive(Default)]
struct Names {
    folder: PathBuf,
    asked: Vec<String>,
    others: Vec<String>,
}

/// To whom a file belongs by its name.
enum Whose {
    Nobodys,
    /// To a video that stays, or comes along at most.
    Others,
    /// To videos that were asked for. It waits for what is at or below this place.
    Asked(PathBuf),
}

impl Names {
    fn all(&self) -> Vec<&str> {
        let all = self.asked.iter().chain(&self.others);
        all.map(String::as_str).collect()
    }

    fn whose(&self, videos: &[&str]) -> Whose {
        let is_in = |names: &[String], name: &str| names.iter().any(|known| known == name);
        let is_asked = |name: &&str| is_in(&self.asked, name) && !is_in(&self.others, name);
        match videos {
            [] => Whose::Nobodys,
            videos if !videos.iter().all(is_asked) => Whose::Others,
            [video] => Whose::Asked(self.folder.join(video)),
            _ => Whose::Asked(self.folder.clone()),
        }
    }
}

/// What a folder is to the videos that were asked for.
#[derive(Clone, Copy)]
enum Within<'a> {
    /// Their own, or that of samples and extras.
    Own,
    /// For the subtitles of the videos beside it.
    Subtitles(&'a Names),
    /// For pictures of what is beside it.
    Pictures,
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
        let level = view.level(top, Within::Own, is_loose(top), &mut survey)?;
        if !level.has_others {
            view.around(top, &tops, &mut survey);
        }
    }
    for (inside, video) in &view.videos {
        if video.role == Role::Asked && view.stamp(inside)?.is_none() {
            survey.missing.push(video.id);
        }
    }
    // What it held is missing too if the disk went meanwhile.
    view.place.check_root()?;
    survey.files.sort_by(|a, b| {
        let order = |going: &Going| (going.what != What::Asked, going.inside.clone());
        order(a).cmp(&order(b))
    });
    Ok(survey)
}

impl View {
    /// With the rules as the disk has them now.
    pub fn with_new_rules(self) -> io::Result<Self> {
        let rules = Rules::now(&self.place.root, &self.known_rules, &self.options)?;
        Ok(Self { rules, ..self })
    }

    pub fn stamp(&self, inside: &Path) -> io::Result<Option<Stamp>> {
        stamp(&self.place.root, inside, &self.options)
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

    /// Whether the folder is named like a release of the videos that were asked for in it.
    fn is_release(&self, folder: &Path) -> bool {
        let name = folder.file_name().and_then(OsStr::to_str);
        let mut asked = self.asked().filter(|v| v.starts_with(folder)).peekable();
        let is_its_own = |video: &PathBuf| {
            let stem = video.file_stem().and_then(OsStr::to_str);
            name.zip(stem)
                .is_some_and(|(name, stem)| is_release_of(name, stem))
        };
        asked.peek().is_some() && asked.all(is_its_own)
    }

    /// Notes what goes for certain, and returns the rest. In a `loose` folder, which is nobody's own, only what is
    /// named after a video that goes does, and nothing else is looked at.
    fn level(
        &self,
        folder: &Path,
        within: Within,
        loose: bool,
        survey: &mut Survey,
    ) -> io::Result<Level> {
        let mut level = Level::default();
        let mut files = Vec::new();
        let mut folders = Vec::new();
        let mut names = Names {
            folder: folder.to_owned(),
            ..Names::default()
        };
        let mut there = HashSet::new();
        for (name, sort) in list(&self.place.root.join(folder))? {
            let inside = folder.join(&name);
            if sort == Sort::Folder {
                folders.push((name, inside));
                continue;
            }
            if is_left_out(&name) || walk::kind(&name) != walk::Kind::Video {
                if let Some(name) = name.to_str()
                    && kinds::kind(name) == Kind::Unplayed
                {
                    names.others.push(kinds::unplayed_name(name).to_owned());
                }
                files.push((name, inside, sort));
                continue;
            }
            let going = self.video(&inside, loose, &mut level)?;
            let is_asked = going
                .as_ref()
                .is_some_and(|going| going.what == What::Asked);
            if let Some(name) = name.to_str() {
                let of = if is_asked {
                    &mut names.asked
                } else {
                    &mut names.others
                };
                of.push(name.to_owned());
            }
            if is_asked {
                survey.files.extend(going);
            } else {
                level.along.extend(going);
            }
            there.insert(inside);
        }
        // One that another program took away is asked for all the same, and so are its subtitles.
        let missing = self
            .asked()
            .filter(|v| v.parent() == Some(folder) && !there.contains(*v));
        for missing in missing {
            level.has_asked = true;
            let name = missing.file_name().and_then(OsStr::to_str);
            names.asked.extend(name.map(str::to_owned));
        }

        for (name, inside) in folders {
            self.folder(&name, inside, (within, &names), loose, &mut level, survey)?;
        }
        self.beside(files, (within, &names), loose, &mut level, survey)?;
        if folder.as_os_str().is_empty() {
            return Ok(Level::default());
        }
        Ok(level.settle(folder, survey))
    }

    /// A video in a folder. What isn't returned stays, and is noted in `level`.
    fn video(&self, inside: &Path, loose: bool, level: &mut Level) -> io::Result<Option<Going>> {
        let known = self.videos.get(inside);
        level.has_asked |= known.is_some_and(|known| known.role == Role::Asked);
        if self.rules.hide(inside) {
            // To the pages it isn't there, but it is a film or an episode all the same.
            level.stays(inside.to_owned());
            level.has_others |= recognise(inside) != Recognised::Extra;
            return Ok(None);
        }
        let Some(known) = known else {
            level.hides(inside.to_owned());
            return Ok(None);
        };
        let what = match known.role {
            Role::Asked => What::Asked,
            Role::Extra if self.with_extras && !loose => What::Other,
            Role::Extra | Role::Shown => {
                level.shows();
                return Ok(None);
            }
            Role::Unread => {
                level.hides(inside.to_owned());
                return Ok(None);
            }
        };
        let stamp = self.stamp(inside)?;
        let there = std::fs::metadata(self.place.root.join(inside));
        let is_same = there.is_ok_and(|there| version(&there) == known.version);
        let Some(stamp) = stamp.filter(|_| is_same) else {
            level.hides(inside.to_owned());
            return Ok(None);
        };
        Ok(Some(Going {
            inside: inside.to_owned(),
            stamp,
            behind: inside.to_owned(),
            video: Some(known.id),
            what,
        }))
    }

    fn going(&self, inside: PathBuf, behind: PathBuf, what: What) -> io::Result<Option<Going>> {
        let stamp = self.stamp(&inside)?;
        Ok(stamp.map(|stamp| Going {
            inside,
            stamp,
            behind,
            video: None,
            what,
        }))
    }

    /// A folder in another one, whose videos are `names`.
    fn folder(
        &self,
        name: &OsStr,
        inside: PathBuf,
        (within, names): (Within, &Names),
        loose: bool,
        level: &mut Level,
        survey: &mut Survey,
    ) -> io::Result<()> {
        let is_root = names.folder.as_os_str().is_empty();
        if self.place.is_root(&inside) {
            level.hides(inside);
            return Ok(());
        }
        if is_left_out(name) || self.rules.match_entry(&inside, true) {
            level.stays(inside);
            return Ok(());
        }
        // `Subs/Coral S01E01/2_English.srt`
        if let (Within::Subtitles(of), Some(name)) = (within, name.to_str())
            && self.look_into(&inside, &mut 0, &mut Vec::new()) != Holds::Videos
        {
            match of.whose(&kinds::videos_named(&of.all(), name)) {
                Whose::Asked(behind) => return self.subtitles_in(&inside, &behind, level, survey),
                Whose::Others => {
                    level.stays(inside);
                    return Ok(());
                }
                Whose::Nobodys => {}
            }
        }
        let around = names.folder.file_name().unwrap_or_default();
        let companion = name.to_str().and_then(kinds::companion);
        let (as_what, loose_there) = if self.holds(&inside, Role::Asked) {
            // In the root it is looked at for itself.
            ((!is_root).then_some(Within::Own), is_loose(&inside))
        } else if companion == Some(Companion::Subtitles) {
            (Some(Within::Subtitles(names)), loose)
        } else if loose {
            (None, true)
        } else if self.is_series && is_part(around, name) {
            (Some(Within::Own), false)
        } else {
            let as_what = companion.map(|companion| match companion {
                Companion::Pictures => Within::Pictures,
                Companion::Extras | Companion::Subtitles => Within::Own,
            });
            (as_what, false)
        };
        if let Some(as_what) = as_what {
            match self.level(&inside, as_what, loose_there, survey) {
                Ok(below) => level.add(below),
                Err(_) => level.hides(inside),
            }
            return Ok(());
        }
        let shows = self.holds(&inside, Role::Shown);
        if shows {
            level.shows();
        }
        if loose {
            level.stays(inside);
            return Ok(());
        }
        let mut empty = Vec::new();
        match self.look_into(&inside, &mut 0, &mut empty) {
            Holds::Nothing => level.empty.extend(empty),
            Holds::Others if !shows => level.stays(inside),
            Holds::Others | Holds::Videos => level.hides(inside),
        }
        Ok(())
    }

    /// The subtitles in a folder that is named like videos that were asked for.
    fn subtitles_in(
        &self,
        folder: &Path,
        behind: &Path,
        level: &mut Level,
        survey: &mut Survey,
    ) -> io::Result<()> {
        for (name, sort) in list(&self.place.root.join(folder))? {
            let inside = folder.join(&name);
            let name = name
                .to_str()
                .filter(|_| matches!(sort, Sort::File | Sort::Link));
            let name = name.filter(|_| !self.rules.match_entry(&inside, false));
            let what = match name.map(kinds::kind) {
                Some(Kind::Subtitles) => Some(What::Subtitles),
                // What systems put there, but nothing of another file.
                Some(Kind::Litter) => {
                    let of = name.and_then(|name| name.strip_prefix("._"));
                    of.is_none_or(|of| kinds::kind(of) == Kind::Subtitles)
                        .then_some(What::Other)
                }
                _ => None,
            };
            if let Some(what) = what {
                let going = self.going(inside, behind.to_owned(), what)?;
                survey.files.extend(going);
            } else {
                level.stays(inside);
            }
        }
        Ok(())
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
            // A link may lead to anything.
            let may_be_videos = || {
                let name = name.to_string_lossy();
                match kinds::kind(&name) {
                    Kind::Unplayed => true,
                    Kind::Unknown => sort == Sort::Link && kinds::companion(&name).is_none(),
                    _ => false,
                }
            };
            let below = match sort {
                Sort::Folder if self.place.is_root(&inside) => Holds::Videos,
                Sort::Folder if !is_out => self.look_into(&inside, seen, empty),
                _ if !is_out && (walk::kind(&name) == walk::Kind::Video || may_be_videos()) => {
                    Holds::Videos
                }
                _ => Holds::Others,
            };
            holds = holds.max(below);
        }
        empty.push(folder.to_owned());
        holds
    }

    /// Notes what stays around a folder that goes, where that is only a part of the one around it, such as a disc.
    fn around(&self, top: &Path, tops: &BTreeSet<PathBuf>, survey: &mut Survey) {
        let mut folder = top;
        while let (Some(name), Some(around)) = (folder.file_name(), folder.parent())
            && name.to_str().is_some_and(is_piece_folder)
            && !is_loose(around)
            && !self.holds(around, Role::Shown)
        {
            let entries = list(&self.place.root.join(around)).unwrap_or_default();
            let entries = entries
                .into_iter()
                .map(|(name, sort)| (around.join(name), sort));
            let stays = |(inside, sort): &(PathBuf, Sort)| {
                let goes = tops.iter().any(|top| top.starts_with(inside));
                let is_empty = || {
                    let holds = self.look_into(inside, &mut 0, &mut Vec::new());
                    *sort == Sort::Folder && holds == Holds::Nothing
                };
                !goes && !is_empty()
            };
            let staying: Vec<_> = entries.filter(stays).map(|(inside, _)| inside).collect();
            if !staying.is_empty() {
                survey.staying.extend(staying);
                return;
            }
            folder = around;
        }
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

/// Whether a folder is nobody's own: the root itself, or one such as `Films`.
fn is_loose(folder: &Path) -> bool {
    let name = folder.file_name();
    name.is_none_or(|name| is_shelf(&name.to_string_lossy()))
}

/// Whether the folder `inner` holds a season or an episode of the series whose own folder is around it.
fn is_part(around: &OsStr, inner: &OsStr) -> bool {
    is_series_folder(&around.to_string_lossy(), &inner.to_string_lossy())
}
