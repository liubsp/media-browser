//! `.mediaignore`, a file at the top of a root that says what the library leaves out, in the syntax of `.gitignore`.

use std::fs::{File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use unicode_normalization::UnicodeNormalization;

use super::Options;

const FILE: &str = ".mediaignore";

/// Far more than anyone writes.
const MOST_BYTES: u64 = 1 << 20;

/// A changed file has to stay the same for this long: some editors take it away or empty it before they write it.
const STEADY: Duration = Duration::from_millis(200);

/// How often that is waited for before the next look.
const WAITS: usize = 5;

pub struct Rules {
    /// The file as it was read, which the next start begins with.
    pub text: Vec<u8>,
    matcher: Gitignore,
}

impl Rules {
    /// Lines that can't be understood are logged and left out.
    pub fn new(root: &Path, text: Vec<u8>) -> Self {
        let mut builder = GitignoreBuilder::new("");
        let content = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
        for (index, line) in content.split(|byte| *byte == b'\n').enumerate() {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let read = std::str::from_utf8(line).map_err(|error| error.to_string());
            let added = read.and_then(|line| {
                let added = builder.add_line(None, &as_in_git(line));
                added.map(drop).map_err(|error| error.to_string())
            });
            if let Err(error) = added {
                let file = root.join(FILE);
                let number = index + 1;
                tracing::warn!(
                    "{}: line {number} can't be understood and counts for nothing: {error}",
                    file.display()
                );
            }
        }
        let matcher = builder.build().unwrap_or_else(|error| {
            tracing::error!("{} counts for nothing: {error}", root.join(FILE).display());
            Gitignore::empty()
        });
        Self { text, matcher }
    }

    /// As the file has them now. Fails if it is there and can't be read.
    pub fn now(root: &Path, known: &Arc<Self>, options: &Options) -> io::Result<Arc<Self>> {
        let text = RulesFile::new(root).look(&known.text, options)?;
        Ok(text.map_or_else(|| Arc::clone(known), |text| Arc::new(Self::new(root, text))))
    }

    /// Whether they leave out this entry of a folder that isn't left out itself.
    pub fn match_entry(&self, inside: &Path, is_folder: bool) -> bool {
        if self.matcher.is_empty() {
            return false;
        }
        // The same letter may be written in several ways, and a disk and an editor may choose different ones.
        let plain = inside.to_str().map(|text| text.nfc().collect::<String>());
        let inside = plain.as_deref().map_or(inside, Path::new);
        self.matcher.matched(inside, is_folder).is_ignore()
    }

    /// Whether they leave out this video: nothing in a folder that is left out can be let in.
    pub fn hide(&self, inside: &Path) -> bool {
        let folder = inside.parent().unwrap_or(Path::new(""));
        self.match_entry(inside, false) || self.hide_folder(folder)
    }

    /// Whether they leave out all that lies in this folder.
    pub fn hide_folder(&self, inside: &Path) -> bool {
        // Last comes the root itself, which is no entry of any folder, though `/*` would match it.
        let folders = inside.ancestors();
        let mut folders = folders.filter(|folder| !folder.as_os_str().is_empty());
        folders.any(|folder| self.match_entry(folder, true))
    }
}

/// Braces are plain letters to git, but not to the matcher.
fn as_in_git(line: &str) -> String {
    let mut plain = String::new();
    let mut is_escaped = false;
    for letter in line.nfc() {
        if matches!(letter, '{' | '}') && !is_escaped {
            plain.push('\\');
        }
        is_escaped = letter == '\\' && !is_escaped;
        plain.push(letter);
    }
    plain
}

/// What tells a file from one that was changed or put in its place.
#[derive(Clone, Copy, PartialEq)]
struct Stamp {
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
    inode: u64,
}

impl Stamp {
    fn new(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
            inode: metadata.ino(),
        }
    }
}

/// The file of one root.
pub struct RulesFile {
    root: PathBuf,
    path: PathBuf,
    /// As it was at the last look: `Some(None)` if there was none.
    seen: Option<Option<Stamp>>,
    /// Why it couldn't be read, so that this is logged once.
    trouble: Option<String>,
}

impl RulesFile {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            path: root.join(FILE),
            seen: None,
            trouble: None,
        }
    }

    /// The next look reads it whether it changed or not.
    pub fn read_again(&mut self) {
        self.seen = None;
    }

    /// Its text if that is another than `known`; empty if there is no file. If it can't be read, nothing is new.
    pub fn new_text(&mut self, known: &[u8], options: &Options) -> Option<Vec<u8>> {
        match self.look(known, options) {
            Ok(text) => {
                self.trouble = None;
                text
            }
            Err(error) => {
                self.seen = None;
                let trouble = error.to_string();
                if self.trouble.as_ref() != Some(&trouble) {
                    let path = self.path.display();
                    tracing::warn!("cannot read {path}, so what it said last goes on: {error}");
                    self.trouble = Some(trouble);
                }
                None
            }
        }
    }

    fn look(&mut self, known: &[u8], options: &Options) -> io::Result<Option<Vec<u8>>> {
        for _ in 0..WAITS {
            let file = self.open(options)?;
            let stamp = file.as_ref().map(|(_, stamp)| *stamp);
            if self.seen == Some(stamp) {
                return Ok(None);
            }
            let mut text = Vec::new();
            if let Some((file, _)) = file {
                file.take(MOST_BYTES + 1).read_to_end(&mut text)?;
            }
            if text.len() as u64 > MOST_BYTES {
                return Err(io::Error::other("it is too long"));
            }
            if text == known {
                self.seen = Some(stamp);
                return Ok(None);
            }
            std::thread::sleep(STEADY);
            let now = self.open(options)?.map(|(_, stamp)| stamp);
            if now == stamp {
                self.seen = Some(stamp);
                return Ok(Some(text));
            }
        }
        Ok(None)
    }

    /// `None` if there is no such file.
    fn open(&self, options: &Options) -> io::Result<Option<(File, Stamp)>> {
        (options.on_disk)(&self.path)?;
        // NFS answers a question about a name from its memory for up to a minute, unless the folder was opened, and
        // one about a file unless that was.
        drop(File::open(&self.root)?);
        let there = match std::fs::metadata(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let is_link = std::fs::symlink_metadata(&self.path).is_ok();
                return if is_link { Err(error) } else { Ok(None) };
            }
            there => there?,
        };
        if !there.is_file() {
            return Err(io::Error::other("it is no file"));
        }
        let file = File::open(&self.path)?;
        let stamp = Stamp::new(&file.metadata()?);
        Ok(Some((file, stamp)))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::AtomicU64;

    use super::super::walk::{Met, walk};
    use super::*;

    const LINES: [&str; 20] = [
        "*", "/*", "**", "/**", "*/", "/", "a", "a/", "/a/", "/a/*", "a/b/", "**/b", "*.mkv", "!*",
        "!*/", "!a", "!/a/", "!/a/b/", "!b/", "!*.mkv",
    ];

    /// What is known is shown by `hide` alone, and what is new is found by the walk.
    #[test]
    fn the_same_is_left_out_with_and_without_a_look_at_the_disk() {
        let root = tempfile::tempdir().unwrap();
        let videos = [
            "1.mkv",
            "a/2.mkv",
            "a/b/3.mkv",
            "a/c/4.mkv",
            "b/5.mkv",
            "b/a/6.mkv",
        ];
        for video in videos.map(|video| root.path().join(video)) {
            std::fs::create_dir_all(video.parent().unwrap()).unwrap();
            std::fs::write(video, "").unwrap();
        }
        let options = Options::default();
        let agree = |text: String| {
            let rules = Rules::new(root.path(), text.clone().into());
            let mut found = BTreeSet::new();
            walk(root.path(), &rules, &options, &AtomicU64::new(0), |met| {
                if let Met::Video(inside, _) = met {
                    found.insert(inside);
                }
            });
            let shown = videos.map(PathBuf::from).into_iter();
            let shown: BTreeSet<_> = shown.filter(|video| !rules.hide(video)).collect();
            assert_eq!(shown, found, "{text}");
        };
        for first in LINES {
            for second in LINES {
                for third in LINES {
                    agree([first, second, third].join("\n"));
                }
            }
        }
    }
}
