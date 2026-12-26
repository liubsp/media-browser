//! The pictures on the disk. A file's name tells everything about it, so that there is no list which could disagree.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageError};
use media_browser_api::WIDTHS;
use tokio::sync::Notify;

use super::frame::RECIPE;
use crate::library::Version;
use crate::link::MediaId;

const QUALITY: u8 = 85;

/// In place of `jpg` at the end of the name while a picture isn't whole.
const UNFINISHED: &str = "new";

/// What a picture is of, and where it is from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Cover(MediaId),
    Frame(MediaId),
    /// From the provider of metadata, under a name made of letters and digits.
    Fetched(String),
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cover(id) => write!(f, "cover-{id}"),
            Self::Frame(id) => write!(f, "frame-{id}"),
            Self::Fetched(name) => write!(f, "fetched-{name}"),
        }
    }
}

impl FromStr for Key {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (kind, name) = text.split_once('-').ok_or(())?;
        let id = || name.parse().map_err(|_| ());
        match kind {
            "cover" => id().map(Self::Cover),
            "frame" => id().map(Self::Frame),
            "fetched" => Ok(Self::Fetched(name.to_owned())),
            _ => Err(()),
        }
    }
}

/// A picture that is there in every width.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Stored {
    /// The version of the video it was taken from, and of a frame the recipe; or nothing.
    of: String,
    /// Names its content.
    pub version: String,
    pub is_tall: bool,
}

impl Stored {
    /// Whether it is what would be taken from this version of the video now.
    pub fn is_of(&self, key: &Key, version: &Version) -> bool {
        self.of == name_of(key, version)
    }

    /// `cover-0123456789abcdef_1a2b-3c4d_tall_89abcdef01234567_640.jpg`
    fn file_name(&self, key: &Key, width: u32) -> String {
        let shape = if self.is_tall { "tall" } else { "wide" };
        format!("{key}_{}_{shape}_{}_{width}.jpg", self.of, self.version)
    }

    fn read(name: &str) -> Option<(Key, Self, u32)> {
        let parts: Vec<&str> = name.strip_suffix(".jpg")?.split('_').collect();
        let [key, of, shape, version, width] = parts[..] else {
            return None;
        };
        let stored = Self {
            of: of.to_owned(),
            version: version.to_owned(),
            is_tall: shape == "tall",
        };
        Some((key.parse().ok()?, stored, width.parse().ok()?))
    }
}

fn name_of(key: &Key, version: &Version) -> String {
    let name = format!("{:x}-{:x}", version.size, version.modified);
    match key {
        Key::Frame(_) => format!("{name}-{RECIPE}"),
        _ => name,
    }
}

#[derive(Debug)]
pub enum KeepError {
    /// It is no picture, or a broken one.
    Broken(ImageError),
    Disk(io::Error),
}

impl fmt::Display for KeepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Broken(error) => write!(f, "the picture is broken: {error}"),
            Self::Disk(error) => write!(f, "the picture can't be kept: {error}"),
        }
    }
}

impl std::error::Error for KeepError {}

pub struct Artwork {
    folder: PathBuf,
    pictures: Mutex<HashMap<Key, Stored>>,
    /// There may be a picture to be made.
    pub(super) wake: Notify,
}

impl Artwork {
    /// With the pictures of the last run. Waits for the disk.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        let folder = super::folder(data_dir);
        fs::create_dir_all(&folder)?;
        let mut widths: HashMap<(Key, Stored), BTreeSet<u32>> = HashMap::new();
        let mut unfinished = Vec::new();
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some((key, stored, width)) = Stored::read(&name) {
                widths.entry((key, stored)).or_default().insert(width);
            } else if name
                .strip_suffix(UNFINISHED)
                .is_some_and(|name| Stored::read(&format!("{name}jpg")).is_some())
            {
                unfinished.push(entry.path());
            }
        }
        let artwork = Self {
            folder,
            pictures: Mutex::default(),
            wake: Notify::new(),
        };
        // What was being written when the server ended. Whatever else lies here is somebody else's, such as the `@eaDir`
        // of a NAS.
        for path in unfinished {
            remove(&path);
        }
        for ((key, stored), there) in widths {
            let is_whole = WIDTHS.iter().all(|width| there.contains(width));
            if !is_whole || artwork.pictures().contains_key(&key) {
                artwork.remove_files(&key, &stored);
            } else {
                artwork.pictures().insert(key, stored);
            }
        }
        Ok(artwork)
    }

    fn pictures(&self) -> MutexGuard<'_, HashMap<Key, Stored>> {
        self.pictures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, key: &Key) -> Option<Stored> {
        self.pictures().get(key).cloned()
    }

    /// The picture with its key, for a choice among several.
    pub fn find(&self, key: Key) -> Option<(Key, Stored)> {
        let stored = self.get(&key)?;
        Some((key, stored))
    }

    /// A JPEG at least `width` wide, or as wide as there is. Waits for the disk.
    pub fn read(&self, key: &Key, stored: &Stored, width: u32) -> io::Result<Vec<u8>> {
        fs::read(self.folder.join(stored.file_name(key, wide_enough(width))))
    }

    /// Keeps a picture in every width, in place of an earlier one. Takes a while.
    pub fn keep(&self, key: &Key, of: Option<&Version>, bytes: &[u8]) -> Result<(), KeepError> {
        let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format();
        let picture = reader.map_err(KeepError::Disk)?.decode();
        let picture = picture.map_err(KeepError::Broken)?.into_rgb8();
        let picture = DynamicImage::ImageRgb8(picture);
        let stored = Stored {
            of: of.map(|of| name_of(key, of)).unwrap_or_default(),
            version: blake3::hash(bytes).to_hex()[..16].to_owned(),
            is_tall: picture.height() > picture.width(),
        };
        for width in WIDTHS {
            let mut jpeg = Vec::new();
            let encoder = JpegEncoder::new_with_quality(&mut jpeg, QUALITY);
            let written = if picture.width() > width {
                let height = u64::from(picture.height()) * u64::from(width);
                let height = (height / u64::from(picture.width())).max(1) as u32;
                let smaller = picture.resize_exact(width, height, FilterType::CatmullRom);
                smaller.write_with_encoder(encoder)
            } else {
                picture.write_with_encoder(encoder)
            };
            written.map_err(KeepError::Broken)?;
            let path = self.folder.join(stored.file_name(key, width));
            // Its own name while it isn't whole.
            let unfinished = path.with_extension(UNFINISHED);
            let written = fs::write(&unfinished, jpeg);
            written
                .and_then(|()| fs::rename(&unfinished, &path))
                .map_err(KeepError::Disk)?;
        }
        let before = self.pictures().insert(key.clone(), stored.clone());
        if let Some(before) = before.filter(|before| *before != stored) {
            self.remove_files(key, &before);
        }
        Ok(())
    }

    /// Removes all but those for which `is_wanted`.
    pub fn retain(&self, is_wanted: impl Fn(&Key) -> bool) {
        let removed: Vec<_> = {
            let mut pictures = self.pictures();
            pictures.extract_if(|key, _| !is_wanted(key)).collect()
        };
        for (key, stored) in removed {
            self.remove_files(&key, &stored);
        }
    }

    fn remove_files(&self, key: &Key, stored: &Stored) {
        for width in WIDTHS {
            remove(&self.folder.join(stored.file_name(key, width)));
        }
    }

    /// Looks for pictures to be made.
    pub fn wake(&self) {
        self.wake.notify_one();
    }
}

/// A leftover picture is no reason to stop anything.
fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!("cannot remove {}: {error}", path.display());
    }
}

/// The smallest width there is that is no smaller than `width`.
pub fn wide_enough(width: u32) -> u32 {
    let widths = WIDTHS.into_iter();
    let [.., widest] = WIDTHS;
    widths
        .filter(|there| *there >= width)
        .min()
        .unwrap_or(widest)
}
