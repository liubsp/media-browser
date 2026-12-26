//! Random trees from which something is deleted, while files come, go and move before the answer or in the middle of the
//! deletion. Nothing goes that the question didn't count, and only what the server deleted loses its link.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use media_browser_api::{Removal, Removed};
use media_browser_server::library::{Library, Options};

use super::world::Random;
use crate::remove::{answer, asked, count, later};
use crate::shelf::{Shelf, quick};
use crate::site::{Site, no_pictures};

const FOLDERS: [&str; 12] = [
    "",
    "Films/",
    "Coral/",
    "Coral/Season 1/",
    "Coral/Season 1/Subs/",
    "Coral/Season 1/Subs/Coral S01E01/",
    "Coral/Season 2/",
    "Coral/Extras/",
    "Coral/3/",
    "Coral.1979.1080p.WEB-GROUP/",
    "Coral.1979.1080p.WEB-GROUP/Screens/",
    "Photos/",
];
const STEMS: [&str; 12] = [
    "Coral",
    "Coral 2",
    "Coral S01E01",
    "Coral S01E02",
    "Coral S02E01",
    "Coral.1979.1080p.WEB-GROUP",
    "Coral (German)",
    "Coral ",
    "01",
    "IMG_0011",
    "poster",
    "sample",
];
const ENDINGS: [&str; 16] = [
    ".mkv",
    ".mkv",
    ".mkv",
    ".mp4",
    ".wmv",
    ".mkv.part",
    ".srt",
    ".en.srt",
    ".de.srt",
    ".idx",
    ".nfo",
    ".jpg",
    "-poster.jpg",
    ".txt",
    ".docx",
    ".rar",
];

/// Nothing of these kinds may ever go.
const KEPT: [&str; 4] = [".wmv", ".part", ".docx", ".rar"];

/// By what was in it at first, where each file is now, for as long as it isn't changed.
fn files(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.insert(std::fs::read_to_string(&path).unwrap(), path);
            }
        }
    }
    found
}

fn rename(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    // It may be gone by then.
    _ = std::fs::rename(from, to);
}

/// Moves at a certain look at the disk.
type Move = Arc<Mutex<Option<(usize, PathBuf, PathBuf)>>>;

async fn try_one(random: &mut Random) -> bool {
    let shelf = Shelf::new(&["Media"]);
    let mut any = |from: &[&'static str]| random.pick(from).unwrap();
    let paths: BTreeSet<String> = (0..24)
        .map(|_| format!("Media/{}{}{}", any(&FOLDERS), any(&STEMS), any(&ENDINGS)))
        .collect();
    for path in &paths {
        shelf.add(path);
    }
    let next: Move = Arc::default();
    let moves = Arc::clone(&next);
    let options = Options {
        gather: Duration::from_secs(60 * 60),
        on_disk: Box::new(move |_| {
            let mut next = moves.lock().unwrap();
            match &mut *next {
                Some((0, from, to)) => {
                    rename(from, to);
                    *next = None;
                }
                Some((looks, ..)) => *looks -= 1,
                None => {}
            }
            Ok(())
        }),
        ..quick()
    };
    let site = Site::open(&shelf, options, no_pictures()).await;
    let root = shelf.path("Media");
    let links = |library: &Library| -> BTreeMap<PathBuf, _> {
        let items = library.by_name().into_iter();
        items
            .map(|item| (root.join(&item.inside), item.id))
            .collect()
    };
    let ids = links(&site.library);
    let before = files(&root);

    let series = site.library.series();
    let videos: Vec<_> = ids.values().collect();
    let query = match (random.pick(&series), random.pick(&videos)) {
        (Some(series), _) if random.one_in(2) => format!("series={}", series.id),
        (_, Some(id)) => format!("item={id}"),
        _ => return false,
    };
    let reply = asked(&site, &query).await;
    if reply.status != StatusCode::OK {
        assert!(files(&root) == before);
        return false;
    }
    let question: Removal = serde_json::from_slice(&reply.body).unwrap();

    // Of a file, or of its whole folder.
    let from = random.pick(&before.values().cloned().collect::<Vec<_>>());
    let mut from = from.unwrap();
    if from.parent() != Some(&*root) && random.one_in(2) {
        from.pop();
    }
    let to = root.join("Moved").join(from.file_name().unwrap());
    let mut taken = BTreeSet::new();
    let mut is_changed = true;
    match random.below(8) {
        0 | 1 => is_changed = false,
        2 => shelf.add("Media/Coral/Season 1/Coral S01E03.srt"),
        3 => rename(&from, &to),
        4 if from.is_file() => {
            taken.insert(from.clone());
            std::fs::remove_file(&from).unwrap();
        }
        5 => shelf.write("Media/.mediaignore", "Coral S01E01*\n"),
        _ => {
            // The answer looks at each file twice at least.
            let looks = random.below(4 * count(&question) + 2);
            *next.lock().unwrap() = Some((looks, from, to));
        }
    }
    later(Duration::from_secs(1)).await;
    let there = files(&root);
    let reply = answer(&site, &query, &question.token).await;
    // One that comes only now would stand for any other program.
    next.lock().unwrap().take();
    let after = files(&root);
    let gone: Vec<&PathBuf> = there
        .iter()
        .filter(|(content, _)| !after.contains_key(*content))
        .filter_map(|(content, _)| before.get(content))
        .collect();
    let told = format!("{query} of {paths:#?}\n{question:?}\n{gone:#?}");
    assert!(gone.len() <= count(&question), "{told}");
    let is_kept = |path: &&PathBuf| {
        let name = path.file_name().unwrap().to_str().unwrap();
        KEPT.iter().any(|kept| name.ends_with(kept))
    };
    assert!(!gone.iter().any(is_kept), "{told}");
    if reply.status == StatusCode::OK {
        let removed: Removed = serde_json::from_slice(&reply.body).unwrap();
        assert!(is_changed || removed.refused.is_empty(), "{told}");
        assert!(is_changed || gone.len() == count(&question), "{told}");
    } else {
        assert!(is_changed && gone.is_empty(), "{told}");
    }

    _ = std::fs::remove_file(shelf.path("Media/.mediaignore"));
    site.library.rescan().await;
    let now = links(&site.library);
    for (content, first) in &before {
        let Some(id) = ids.get(first) else { continue };
        match after.get(content) {
            Some(path) => assert_eq!(now.get(path), Some(id), "{path:?} {told}"),
            None if taken.contains(first) => {}
            None => assert!(site.library.item(id).is_none(), "{first:?} {told}"),
        }
    }
    site.close().await;
    true
}

/// For as many seconds as RANDOM_SECONDS says, from the seed RANDOM_SEED.
#[tokio::test]
#[ignore = "takes as long as it is told to"]
async fn nothing_goes_that_the_question_did_not_count() {
    let time = Duration::from_secs(super::number("RANDOM_SECONDS", 60));
    let mut seed = super::number("RANDOM_SEED", 1000);
    let started = Instant::now();
    let mut asked = 0;
    while started.elapsed() < time {
        eprintln!("seed {seed}");
        asked += usize::from(try_one(&mut Random(seed)).await);
        seed += 1;
    }
    eprintln!("{asked} questions, next seed {seed}");
}
