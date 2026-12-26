//! The files beside the videos of a folder: subtitles, pictures and texts, and what else may lie there.

use std::cell::LazyCell;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use super::{Level, Names, Role, Survey, View, What, Whose, Within};
use crate::library::remove::disk::Sort;
use crate::library::remove::kinds::{self, Companion, Kind};
use crate::stream::stem;

/// More pictures and texts in one folder that aren't named after a video are somebody's collection.
const MOST_LEFTOVERS: usize = 30;

/// A larger picture or text is something else.
const LARGEST_LEFTOVER: u64 = 32 << 20;

/// The same where a camera may have made it: its pictures are larger. Phones give a clip and its photo the same name.
const LARGEST_IN_DOUBT: u64 = 1 << 20;

/// A picture or a text by its name and path.
type Leftover = (String, Kind, PathBuf);

impl View {
    /// The files of a folder but its videos, by whose names some belong to them.
    pub(super) fn beside(
        &self,
        files: Vec<(OsString, PathBuf, Sort)>,
        (within, own): (Within, &Names),
        loose: bool,
        level: &mut Level,
        survey: &mut Survey,
    ) -> io::Result<()> {
        let names = match within {
            Within::Subtitles(of) => of,
            _ => own,
        };
        let all = names.all();
        let folder = &own.folder;
        // Where an episode lies among them, they may be its own.
        let of_one = match within {
            Within::SubtitlesOf(place) if all.is_empty() && !level.is_kept => Some(place),
            _ => None,
        };
        let mut leftovers = Vec::new();
        let mut litter = Vec::new();
        for (name, inside, sort) in files {
            let is_file = matches!(sort, Sort::File | Sort::Link);
            let name = name.to_str().filter(|_| is_file);
            let Some(name) = name.filter(|_| !self.rules.match_entry(&inside, false)) else {
                level.stays(inside);
                continue;
            };
            match kinds::kind(name) {
                Kind::Subtitles => {
                    let whose = match of_one {
                        Some(place) => Whose::Asked(place.to_owned()),
                        None => names.whose(&kinds::videos_of(&all, name)),
                    };
                    match whose {
                        Whose::Asked(behind) => {
                            let going = self.going(inside, behind, What::Subtitles)?;
                            survey.files.extend(going);
                        }
                        _ if loose => level.stays(inside),
                        _ => {
                            let going = self.going(inside, folder.clone(), What::Subtitles)?;
                            level.along.extend(going);
                        }
                    }
                }
                Kind::Closing => {}
                Kind::Unknown if sort == Sort::Link => self.link(name, inside, loose, level)?,
                Kind::Unplayed | Kind::Unknown => level.stays(inside),
                Kind::Litter => litter.push((name.to_owned(), inside)),
                kind => leftovers.push((name.to_owned(), kind, inside)),
            }
        }
        self.leftovers(leftovers, (within, own), loose, level, survey)?;
        for (name, inside) in litter {
            // A Mac keeps in `._name` what the disk has no place for in `name`.
            let of = name.strip_prefix("._").map(|name| folder.join(name));
            let of = survey
                .files
                .iter()
                .find(|going| Some(&going.inside) == of.as_ref());
            if let Some(behind) = of.map(|of| of.behind.clone()) {
                let going = self.going(inside, behind, What::Other)?;
                survey.files.extend(going);
            } else if loose {
                level.stays(inside);
            } else {
                let going = self.going(inside, folder.clone(), What::Other)?;
                level.along.extend(going);
            }
        }
        Ok(())
    }

    /// Pictures and texts: those named after a video, and of the others those that surely came with one. None of these is
    /// looked at if there are too many.
    fn leftovers(
        &self,
        files: Vec<Leftover>,
        (within, own): (Within, &Names),
        loose: bool,
        level: &mut Level,
        survey: &mut Survey,
    ) -> io::Result<()> {
        let (release, are_pictures) = match within {
            Within::Pictures(around) => (around, true),
            _ => (&*own.folder, false),
        };
        let is_release = LazyCell::new(|| self.is_release(release));
        let mut along = Vec::new();
        for file in &files {
            if self.named(file, &files, own, loose, level, survey)? {
                continue;
            }
            let (name, kind, inside) = file;
            let is_picture = *kind == Kind::Picture;
            let is_sure = *kind == Kind::Description
                || is_picture && (kinds::is_usual(name) || are_pictures && *is_release);
            if loose || !is_sure && (are_pictures || !*is_release) {
                level.stays(inside.clone());
            } else if is_sure {
                along.push((inside.clone(), LARGEST_LEFTOVER));
            } else {
                along.push((inside.clone(), LARGEST_IN_DOUBT));
            }
        }
        if along.len() > MOST_LEFTOVERS {
            for (inside, _) in along {
                level.stays(inside);
            }
            return Ok(());
        }
        for (inside, largest) in along {
            let going = self.going(inside.clone(), own.folder.clone(), What::Other)?;
            match going.filter(|going| going.stamp.size <= largest) {
                Some(going) => level.along.push(going),
                None => level.stays(inside),
            }
        }
        Ok(())
    }

    /// Decides about a picture or a text, one of `files`, if it is named after a video. Returns whether it is.
    fn named(
        &self,
        (name, kind, inside): &Leftover,
        files: &[Leftover],
        own: &Names,
        loose: bool,
        level: &mut Level,
        survey: &mut Survey,
    ) -> io::Result<bool> {
        let all = own.all();
        // A shelf may hold thousands of others.
        if loose
            && !own
                .asked
                .iter()
                .any(|video| kinds::is_named_after(video, name))
        {
            return Ok(false);
        }
        let of = kinds::videos_of_picture(&all, name);
        let whose = own.whose(&of);
        let behind = match &whose {
            Whose::Nobodys => return Ok(false),
            Whose::Others => &own.folder,
            Whose::Asked(behind) => behind,
        };
        let is_asked = matches!(whose, Whose::Asked(_));

        // With nothing behind the video's name it may be a photo. `Day 01.jpg` isn't the picture of `Day 01.mp4` if there
        // is a `Day 57.jpg`, and digits alone say nothing.
        let is_bare =
            *kind != Kind::Description && !kinds::videos_named(&of, stem(name)).is_empty();
        let is_one_of_many = || {
            let shape = kinds::shape(name);
            files.iter().any(|(other, kind, _)| {
                *kind != Kind::Description
                    && kinds::shape(other) == shape
                    && kinds::videos_of_picture(&all, other).is_empty()
            })
        };
        let is_photo = is_bare && (!stem(name).contains(char::is_alphabetic) || is_one_of_many());
        let largest = if is_bare && *kind == Kind::Picture {
            LARGEST_IN_DOUBT
        } else {
            LARGEST_LEFTOVER
        };
        let going = if is_photo || loose && !is_asked {
            None
        } else {
            self.going(inside.clone(), behind.clone(), What::Other)?
        };
        match going.filter(|going| going.stamp.size <= largest) {
            Some(going) if is_asked => survey.files.push(going),
            Some(going) => level.along.push(going),
            // It has the name of what goes, so the question tells of it wherever it lies.
            None => {
                if is_asked {
                    survey.staying.insert(inside.clone());
                }
                level.stays(inside.clone());
            }
        }
        Ok(true)
    }

    /// A link that isn't named like a file. Of a link only the link goes, so what it leads to doesn't matter, unless the
    /// pages show it.
    fn link(&self, name: &str, inside: PathBuf, loose: bool, level: &mut Level) -> io::Result<()> {
        if self.holds(&inside, Role::Shown) {
            level.shows();
        } else if loose || matches!(kinds::companion(name), None | Some(Companion::Pictures)) {
            level.stays(inside);
        } else {
            let folder = inside.parent().unwrap_or(Path::new("")).to_owned();
            let going = self.going(inside, folder, What::Other)?;
            level.along.extend(going);
        }
        Ok(())
    }
}
