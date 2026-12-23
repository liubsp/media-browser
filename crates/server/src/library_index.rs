//! The files of the roots, found by one walk when the server starts.

use std::collections::HashMap;
use std::path::PathBuf;

use walkdir::{DirEntry, WalkDir};

use crate::link::MediaId;
use crate::settings::Root;
use crate::stream::{MediaFiles, film_type};

pub struct LibraryIndex(HashMap<MediaId, PathBuf>);

impl LibraryIndex {
    /// Folders that can't be read are logged and left out.
    pub fn walk(roots: &[Root]) -> Self {
        let mut files = HashMap::new();
        for root in roots {
            let entries = WalkDir::new(&root.path).follow_links(true).into_iter();
            for entry in entries.filter_entry(|entry| !is_hidden(entry)) {
                match entry {
                    Ok(entry) if is_film(&entry) => {
                        if let Ok(inside) = entry.path().strip_prefix(&root.path) {
                            files.insert(MediaId::new(&root.name, inside), entry.into_path());
                        }
                    }
                    Ok(_) => {}
                    Err(error) => tracing::warn!("the root {:?}: {error}", root.name),
                }
            }
        }
        Self(files)
    }
}

impl MediaFiles for LibraryIndex {
    fn path(&self, id: &MediaId) -> Option<PathBuf> {
        self.0.get(id).cloned()
    }
}

/// The root itself may be hidden, nothing in it.
fn is_hidden(entry: &DirEntry) -> bool {
    entry.depth() > 0 && entry.file_name().as_encoded_bytes().starts_with(b".")
}

fn is_film(entry: &DirEntry) -> bool {
    entry.file_type().is_file() && film_type(&entry.file_name().to_string_lossy()).is_some()
}
