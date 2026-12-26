//! What is on the disk now.

use std::ffi::OsString;
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{Mode, OFlags};

use crate::library::Options;
use crate::library::catalogue::FolderId;
use crate::library::scan::node;

/// Tells whether a file is still the one that was shown. Of a link it is the link's own, not its target's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    is_link: bool,
    pub size: u64,
    modified: (i64, i64),
}

/// Where a root is.
pub struct Place {
    pub root: PathBuf,
    /// The folder it was at the last scan. In another one, as where its disk isn't mounted, nothing is decided.
    pub folder: FolderId,
    /// The paths of all roots, and which folders they are, as far as that is known. These never go.
    pub roots: Vec<(PathBuf, Option<FolderId>)>,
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
pub fn stamp(root: &Path, inside: &Path, options: &Options) -> io::Result<Option<Stamp>> {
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
    (options.on_disk)(&path)?;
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
