//! What there is to look up in the library.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use media_browser_metadata::Clues;
use media_browser_names::Recognised;
use serde::{Deserialize, Serialize};

use super::clues;
use crate::library::{Item, Library, SeriesId};
use crate::link::MediaId;

/// No episode that is only counted is taken for a film below this length.
const SHORTEST_FILM: Duration = Duration::from_secs(40 * 60);

/// What is looked up as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Subject {
    Video(MediaId),
    /// By the name its files have.
    Series(SeriesId),
}

pub struct Wanted {
    pub clues: Clues,
    /// `false` while ffprobe still has to read a file of it, which will tell more.
    pub is_ready: bool,
    pub added: SystemTime,
}

#[derive(Default)]
pub struct Seen {
    pub wanted: HashMap<Subject, Wanted>,
    /// Episodes that are only counted, such as `Rocky/Rocky 2.mkv`, with the series they are looked up as first.
    pub counted: Vec<(MediaId, SeriesId, Wanted)>,
    /// What the rules leave out, and what ffprobe couldn't read yet or not again since its readings were lost: it isn't
    /// looked up, and what is known of it stays.
    pub hidden: HashSet<Subject>,
    /// Every video that isn't left out.
    pub present: HashSet<MediaId>,
}

impl Seen {
    pub fn new(library: &Library) -> Self {
        let items = library.by_name();
        let mut seen = Self {
            hidden: library
                .left_out()
                .iter()
                .map(|item| subject(item))
                .collect(),
            present: items.iter().map(|item| item.id).collect(),
            ..Self::default()
        };

        let place = |item: &Item| -> (Arc<str>, Box<Path>) {
            let folder = item.inside.parent().unwrap_or(Path::new(""));
            (Arc::clone(&item.root), folder.into())
        };
        let mut in_folder: HashMap<_, usize> = HashMap::new();
        for item in items
            .iter()
            .filter(|item| item.recognised != Recognised::Extra)
        {
            *in_folder.entry(place(item)).or_default() += 1;
        }

        let mut series: HashMap<SeriesId, (Vec<Arc<Item>>, bool)> = HashMap::new();
        for item in items {
            let is_ready = !library.is_to_be_read(&item);
            if !library.can_play(&item) {
                // One that is only counted may be known as either.
                seen.hidden.extend([Subject::Video(item.id), subject(&item)]);
            }
            if let Some(id) = item.series {
                let (episodes, are_ready) = series.entry(id).or_insert_with(|| (Vec::new(), true));
                *are_ready &= is_ready;
                if library.can_play(&item) {
                    episodes.push(item);
                }
            } else if library.can_play(&item) && item.recognised != Recognised::Extra {
                let is_alone = in_folder.get(&place(&item)) == Some(&1);
                let wanted = Wanted {
                    clues: clues::of_video(&item, is_alone),
                    is_ready,
                    added: item.added,
                };
                seen.wanted.insert(Subject::Video(item.id), wanted);
            }
        }
        for (id, (episodes, is_ready)) in series {
            let Some(clues) = clues::of_series(&episodes) else {
                continue;
            };
            for item in &episodes {
                let is_long = clues::length(item).is_some_and(|length| length >= SHORTEST_FILM);
                if let Some(Recognised::Film { title, .. }) = &item.other
                    && is_long
                {
                    let wanted = Wanted {
                        clues: clues::of_counted_film(item, title),
                        is_ready,
                        added: item.added,
                    };
                    seen.counted.push((item.id, id, wanted));
                }
            }
            let added = episodes.iter().map(|item| item.added).max();
            let wanted = Wanted {
                clues,
                is_ready,
                added: added.unwrap_or(SystemTime::UNIX_EPOCH),
            };
            seen.wanted.insert(Subject::Series(id), wanted);
        }
        seen.hidden
            .retain(|subject| !seen.wanted.contains_key(subject));
        seen
    }
}

/// As its name alone tells it.
fn subject(item: &Item) -> Subject {
    item.series.map_or(Subject::Video(item.id), Subject::Series)
}
