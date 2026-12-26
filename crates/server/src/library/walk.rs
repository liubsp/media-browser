//! Goes through a root's folders and asks the disk as little as it can, since it may be behind a slow network: one
//! listing per folder and one look at each video, nothing for any other file.

use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rustix::fs::{Access, Dir, FileType, Mode, OFlags};

use super::Options;
use super::ignored::Rules;
use super::scan::node;
use crate::stream::{subtitle_type, video_type};

/// Where Windows and network storage keep deleted files.
const TRASH: [&str; 2] = ["$RECYCLE.BIN", "#recycle"];

/// At the top of Linux disks, where only root may read it.
const LOST_AND_FOUND: &str = "lost+found";

/// Endings that folders don't have. They only save questions where the system doesn't tell a file from a folder.
const OTHER: &[&str] = &[
    "7z", "aac", "apk", "avif", "bak", "bin", "bmp", "bz2", "csv", "dat", "db", "dmg", "doc",
    "docx", "epub", "exe", "flac", "gif", "gz", "heic", "htm", "html", "ico", "idx", "ini", "iso",
    "jpeg", "jpg", "js", "json", "log", "m3u", "m4a", "md", "md5", "mka", "mobi", "mp3", "msi",
    "nfo", "nzb", "ogg", "opus", "part", "pdf", "png", "ppt", "pptx", "py", "rar", "raw", "sfv",
    "sh", "sqlite", "sub", "sup", "svg", "tar", "tif", "tiff", "tmp", "torrent", "txt", "url",
    "wav", "webp", "xls", "xlsx", "xml", "xz", "yaml", "yml", "zip", "zst",
];

/// What a name says about a file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Video,
    Subtitle,
    /// Neither, for certain.
    Other,
    /// It may as well be a folder's: those have dots in their names too.
    Unknown,
}

pub fn kind(name: &OsStr) -> Kind {
    let name = name.to_string_lossy();
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    if video_type(&name).is_some() {
        Kind::Video
    } else if subtitle_type(&name).is_some() {
        Kind::Subtitle
    } else if ending.is_some_and(|ending| OTHER.iter().any(|o| ending.eq_ignore_ascii_case(o))) {
        Kind::Other
    } else {
        Kind::Unknown
    }
}

/// Neither listed nor gone through.
pub fn is_left_out(name: &OsStr) -> bool {
    name.as_bytes().starts_with(b".")
        || name == LOST_AND_FOUND
        || TRASH.iter().any(|trash| name == *trash)
}

/// All paths begin inside the root.
pub enum Met {
    Video(PathBuf, Metadata),
    /// Something went between being listed and being looked at.
    Removal,
    /// A folder with videos in which nothing can be deleted.
    Shut(PathBuf),
    /// What is there can't be told now: a folder that wasn't listed to its end counts as a whole.
    /// `true` for a link that leads nowhere, where nothing can be missed.
    Unreadable(PathBuf, io::Error, bool),
}

/// Nothing that the rules leave out is asked about, let alone looked into. `progress` counts up while the disk answers.
pub fn walk(
    root: &Path,
    rules: &Rules,
    options: &Options,
    progress: &AtomicU64,
    mut met: impl FnMut(Met),
) {
    // Each with whether a link leads to it: what lies there isn't the root's own.
    let mut folders = vec![(PathBuf::new(), false)];
    while let Some((folder, is_linked)) = folders.pop() {
        let entries = match list(&root.join(&folder), options, progress) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                met(Met::Removal);
                continue;
            }
            Err(error) => {
                met(Met::Unreadable(folder, error, false));
                continue;
            }
        };
        let mut has_videos = false;
        for (name, is_folder) in entries {
            let inside = folder.join(&name);
            let is_out = |is_folder| rules.match_entry(&inside, is_folder);
            let is_out_anyway = match is_folder {
                Some(is_folder) => is_out(is_folder),
                None => is_out(true) && is_out(false),
            };
            if is_out_anyway {
                continue;
            }
            if is_folder == Some(true) {
                folders.push((inside, is_linked));
                continue;
            }
            let looked = look(root, &inside, options);
            progress.fetch_add(1, Ordering::Relaxed);
            match looked {
                Ok(Some((there, _))) if is_folder.is_none() && is_out(there.is_dir()) => {}
                Ok(Some((there, is_link))) if there.is_dir() => {
                    folders.push((inside, is_linked || is_link));
                }
                Ok(Some((there, _))) if there.is_file() && kind(&name) == Kind::Video => {
                    has_videos = true;
                    met(Met::Video(inside, there));
                }
                Ok(Some(_)) => {}
                Ok(None) => met(Met::Removal),
                Err(Trouble { error, is_link }) => met(Met::Unreadable(inside, error, is_link)),
            }
        }
        if has_videos && (is_linked || !may_delete_in(&root.join(&folder))) {
            met(Met::Shut(folder));
        }
    }
}

fn may_delete_in(folder: &Path) -> bool {
    rustix::fs::access(folder, Access::WRITE_OK | Access::EXEC_OK).is_ok()
}

/// Whatever may be a video or a folder, and whether it is a folder, where the listing tells.
fn list(
    folder: &Path,
    options: &Options,
    progress: &AtomicU64,
) -> io::Result<Vec<(OsString, Option<bool>)>> {
    (options.on_disk)(folder)?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let listing = Dir::new(rustix::fs::open(folder, flags, Mode::empty())?)?;
    let mut entries = Vec::new();
    for entry in listing {
        progress.fetch_add(1, Ordering::Relaxed);
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if is_left_out(name) {
            continue;
        }
        let told = if options.typed {
            entry.file_type()
        } else {
            FileType::Unknown
        };
        let may_matter = match told {
            FileType::Directory => true,
            FileType::RegularFile => kind(name) == Kind::Video,
            FileType::Symlink | FileType::Unknown => {
                matches!(kind(name), Kind::Video | Kind::Unknown)
            }
            _ => false,
        };
        if may_matter {
            let is_folder = match told {
                FileType::Directory => Some(true),
                FileType::RegularFile => Some(false),
                _ => None,
            };
            entries.push((name.to_owned(), is_folder));
        }
    }
    Ok(entries)
}

struct Trouble {
    error: io::Error,
    is_link: bool,
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Self {
            error,
            is_link: false,
        }
    }
}

/// What is there and whether a link leads to it, or `None` if nothing is any more. A link to nothing is an error.
fn look(
    root: &Path,
    inside: &Path,
    options: &Options,
) -> Result<Option<(Metadata, bool)>, Trouble> {
    let path = root.join(inside);
    (options.on_disk)(&path)?;
    let there = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        there => there?,
    };
    if !there.is_symlink() {
        return Ok(Some((there, false)));
    }
    let there = std::fs::metadata(&path).map_err(|error| Trouble {
        is_link: error.kind() == ErrorKind::NotFound,
        error,
    })?;
    let is_above = |folder: &Path| {
        let above = std::fs::metadata(root.join(folder));
        above.is_ok_and(|above| node(&above) == node(&there))
    };
    if there.is_dir() && inside.ancestors().skip(1).any(is_above) {
        return Err(Trouble {
            error: io::Error::other("it leads back to a folder it lies in"),
            is_link: true,
        });
    }
    Ok(Some((there, true)))
}
