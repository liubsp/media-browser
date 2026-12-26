//! Carries out a plan: takes away one file after the other, each looked at once more, and then the folders that are empty.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashSet};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::disk::{Place, check_folders, list};
use super::kinds::{self, Kind};
use super::survey::{Going, Survey, View, What};
use crate::library::Inner;
use crate::library::identity::Finished;
use crate::link::MediaId;

/// Whole paths.
#[derive(Default)]
pub struct Carried {
    /// With files that were gone already when their turn came.
    pub deleted: Vec<PathBuf>,
    pub bytes: u64,
    /// Videos that weren't there any more. They may only have been moved.
    pub lost: Vec<MediaId>,
    pub folders: Vec<PathBuf>,
    /// Files that stayed, and why.
    pub refused: Vec<(PathBuf, String)>,
}

impl Carried {
    pub fn add(&mut self, other: Self) {
        self.deleted.extend(other.deleted);
        self.bytes += other.bytes;
        self.lost.extend(other.lost);
        self.folders.extend(other.folders);
        self.refused.extend(other.refused);
    }

    /// One line for each deletion.
    pub fn log(&self) {
        let (files, folders) = (self.deleted.len(), self.folders.len());
        if files > 0 {
            tracing::info!(
                "deleted {files} files ({} bytes) {:?} and {folders} empty folders {:?}",
                self.bytes,
                self.deleted,
                self.folders
            );
        }
        if !self.refused.is_empty() {
            tracing::warn!("couldn't delete {:?}", self.refused);
        }
    }
}

/// `gone` are files of the plan that another program took away.
pub fn carry_out(
    inner: &Inner,
    root: usize,
    view: &View,
    survey: &Survey,
    gone: &[PathBuf],
) -> Carried {
    let mut carried = Carried::default();
    // Videos that were asked for and may still be somewhere.
    let mut stayed: Vec<&Path> = Vec::new();
    for going in &survey.files {
        // What belongs to a video goes only with it.
        let is_asked = going.what == What::Asked;
        let is_held_up = !is_asked && stayed.iter().any(|video| video.starts_with(&going.behind));
        let removed = remove(inner, root, view, going, is_held_up);
        let path = view.place.root.join(&going.inside);
        match removed {
            Ok(false) => {
                carried.deleted.push(path);
                carried.lost.extend(going.video);
                if is_asked {
                    stayed.push(&going.inside);
                }
            }
            Ok(true) => {
                carried.deleted.push(path);
                carried.bytes += going.stamp.size;
                if let Some(id) = going.video
                    && let Some(mut catalogue) = inner.write()
                {
                    let mut done = Finished::default();
                    catalogue.end(id, &mut done);
                    inner.settle(catalogue, done);
                }
            }
            Err(error) => {
                carried.refused.push((path, error.to_string()));
                if is_asked {
                    stayed.push(&going.inside);
                }
            }
        }
    }

    let files = survey.files.iter().map(|going| &going.inside);
    let mut folders: Vec<PathBuf> = files
        .chain(gone)
        .filter_map(|inside| Some(inside.parent()?.to_owned()))
        .collect();
    let empty = survey.empty.iter();
    let empty = empty.filter(|(_, behind)| !stayed.iter().any(|video| video.starts_with(behind)));
    folders.extend(empty.map(|(folder, _)| folder.clone()));
    let cleared = remove_folders(&view.place, folders);
    let removed = cleared.removed.iter();
    carried.folders = removed.map(|folder| view.place.root.join(folder)).collect();
    inner.emptied.keep(root, cleared.waiting);
    carried
}

/// Returns whether the file was deleted; not if it was gone already.
fn remove(
    inner: &Inner,
    root: usize,
    view: &View,
    going: &Going,
    is_held_up: bool,
) -> io::Result<bool> {
    if inner.closing.load(Ordering::Relaxed) {
        return Err(io::Error::other("the server stops"));
    }
    if inner.is_broken() {
        return Err(io::Error::other("the server has to be restarted"));
    }
    let inside = &going.inside;
    {
        let catalogue = inner.read();
        let state = &catalogue.roots[root];
        if !state.available {
            return Err(io::Error::other("its disk is gone"));
        }
        // Whoever left it out meanwhile wants to keep it.
        if !Arc::ptr_eq(&state.rules, &view.known_rules) && state.rules.hide(inside) {
            return Err(io::Error::other("it is left out"));
        }
        let is_known = |id| catalogue.items.contains_key(id) && catalogue.leaving.contains(id);
        if !going.video.as_ref().is_none_or(is_known) {
            return Err(io::Error::other("it is another video now"));
        }
    }
    view.place.check_root()?;
    match view.stamp(inside)? {
        None => return view.place.check_root().map(|()| false),
        Some(_) if is_held_up => return Err(io::Error::other("its video stayed or was moved")),
        Some(there) if there == going.stamp => {}
        Some(_) => return Err(io::Error::other("it has changed")),
    }
    match std::fs::remove_file(view.place.root.join(inside)) {
        // Who took it away in between may have moved it.
        Err(error) if error.kind() == ErrorKind::NotFound => {
            view.place.check_root().map(|()| false)
        }
        removed => removed.map(|()| true),
    }
}

/// Folders, by their paths in the root.
#[derive(Default)]
pub struct Cleared {
    pub removed: Vec<PathBuf>,
    /// Those to try again: they hold nothing but files that are deleted and still read by somebody, or their disk went.
    pub waiting: Vec<PathBuf>,
}

/// Removes those of the folders that are empty, and then the ones around them, but no root.
pub fn remove_folders(place: &Place, folders: Vec<PathBuf>) -> Cleared {
    let depth = |folder: &Path| Reverse(folder.components().count());
    let mut open: BTreeSet<_> = folders.into_iter().map(|f| (depth(&f), f)).collect();
    let mut cleared = Cleared::default();
    let mut tried = HashSet::new();
    while let Some((_, folder)) = open.pop_first() {
        if place.is_root(&folder) || !tried.insert(folder.clone()) {
            continue;
        }
        if place.check_root().is_err() {
            cleared.waiting.push(folder);
            continue;
        }
        let path = place.root.join(&folder);
        let removed = check_folders(&place.root, &folder).and_then(|()| std::fs::remove_dir(&path));
        match removed {
            Ok(()) => cleared.removed.push(folder.clone()),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                if is_closing(&path) {
                    cleared.waiting.push(folder);
                } else if error.kind() != ErrorKind::DirectoryNotEmpty {
                    tracing::warn!("the folder {path:?} stays: {error}");
                }
                continue;
            }
        }
        if let Some(above) = folder.parent() {
            open.insert((depth(above), above.to_owned()));
        }
    }
    cleared
}

/// Whether a folder holds nothing but files that NFS keeps under other names until nobody reads them any more.
fn is_closing(folder: &Path) -> bool {
    let is_closing = |name: &std::ffi::OsStr| kinds::kind(&name.to_string_lossy()) == Kind::Closing;
    list(folder).is_ok_and(|entries| {
        !entries.is_empty() && entries.iter().all(|(name, _)| is_closing(name))
    })
}
