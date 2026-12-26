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

const FOLDERS: [&str; 13] = [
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
    "Photos/Screens/",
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

/// The folder of a path in the root, and the name there without its ending.
fn parts(path: &str) -> (&str, &str, &str) {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let ending = ENDINGS.iter().filter(|ending| name.ends_with(*ending));
    let ending = ending.max_by_key(|ending| ending.len()).unwrap();
    (folder, name.strip_suffix(ending).unwrap(), ending)
}

fn is_video(path: &str) -> bool {
    [".mkv", ".mp4", ".wmv", ".part"]
        .iter()
        .any(|ending| path.ends_with(ending))
}

/// Whether a picture or a text is named after one of these videos, and no photo.
fn is_own(path: &str, is_large: bool, videos: &[&str]) -> bool {
    let (folder, stem, ending) = parts(path);
    let has_its_name = |video: &&str| {
        let (its_folder, its_stem, _) = parts(video);
        (its_folder, its_stem) == (folder, stem)
    };
    (ending != ".jpg" || !is_large) && videos.iter().any(has_its_name)
}

/// Whether a file surely came with the videos in its folder, by the names above.
fn is_sure(path: &str, is_large: bool, went: &[&str]) -> bool {
    let (folder, stem, ending) = parts(path);
    let is_picture = ending.ends_with(".jpg");
    // By a quality, or by a season if a video there is an episode.
    let is_release = |folder: &str| {
        let is_episode = |video: &&str| video.starts_with(folder) && parts(video).1.contains(" S0");
        folder.ends_with("1080p.WEB-GROUP")
            || folder.ends_with("Coral S01E01") && went.iter().any(is_episode)
    };
    match ending {
        _ if KEPT.contains(&ending) => false,
        ".txt" => is_release(folder) && !is_large,
        _ if !is_picture => true,
        _ if folder.strip_suffix("/Screens").is_some_and(is_release) => true,
        _ => stem == "poster" || is_release(folder) && !is_large,
    }
}

/// The folder that goes completely or not at all, if this one went where these videos did. For what belongs to no video
/// by its name.
fn whole<'a>(path: &'a str, went: &[&str]) -> Option<&'a str> {
    let folder = parts(path).0;
    let holds = |whole: &&str| went.iter().any(|v| v.starts_with(&format!("{whole}/")));
    let is_part = |inner: &str| {
        // A bare number may be anything.
        ["Season ", "Extras", "Subs", "Screens"]
            .iter()
            .any(|part| inner.starts_with(part))
            || inner == "Coral S01E01"
    };
    let mut whole = folder;
    while !holds(&whole) {
        let (above, inner) = whole.rsplit_once('/')?;
        if !is_part(inner) {
            return None;
        }
        whole = above;
    }
    Some(whole).filter(|whole| !["", "Films"].contains(whole))
}

/// Whether this one has to go with these, whatever else is there: a note or a poster with the name of a video.
fn has_to_go(path: &str, went: &[&str], left: &[&str]) -> bool {
    [".nfo", "-poster.jpg"].contains(&parts(path).2)
        && is_own(path, false, went)
        && !is_own(path, false, left)
}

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
    let mut large = BTreeSet::new();
    for path in &paths {
        shelf.add(path);
        // As a camera makes them.
        if path.ends_with(".jpg") && random.one_in(3) {
            shelf.write(path, format!("{path}{}", " ".repeat(1 << 20)));
            large.insert(shelf.path(path));
        }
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
    let inside = |path: &PathBuf| {
        path.strip_prefix(&root)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    };
    let all: Vec<(String, bool)> = before
        .values()
        .map(|path| (inside(path), large.contains(path)))
        .collect();
    // One that was moved away keeps what belongs to it.
    let videos = all.iter().map(|(path, _)| &**path);
    let (went, left): (Vec<&str>, Vec<&str>) = videos
        .filter(|path| is_video(path))
        .partition(|video| gone.contains(&&root.join(video)));
    for path in gone.iter().map(|path| inside(path)) {
        let is_large = large.contains(&root.join(&path));
        let is_picture_or_text = [".nfo", ".jpg", ".txt"]
            .iter()
            .any(|end| path.ends_with(end));
        if !is_picture_or_text || is_own(&path, is_large, &went) {
            continue;
        }
        let whole = whole(&path, &went).unwrap_or_else(|| panic!("{path} went: {told}"));
        let there = all
            .iter()
            .filter(|(path, _)| path.starts_with(&format!("{whole}/")));
        for (other, is_large) in there {
            // A sample is no other video.
            let may = went.contains(&&**other)
                || parts(other).1 == "sample" && !KEPT.contains(&parts(other).2)
                || !is_video(other)
                    && (is_sure(other, *is_large, &went) || is_own(other, *is_large, &went));
            assert!(may, "{path} went beside {other}: {told}");
        }
        let stays = root.join(whole).exists();
        assert!(
            is_changed || !stays,
            "{path} went, and {whole} stays: {told}"
        );
    }
    if !is_changed && reply.status == StatusCode::OK {
        for path in before.values().filter(|path| path.exists()) {
            assert!(
                !has_to_go(&inside(path), &went, &left),
                "{path:?} stayed: {told}"
            );
        }
    }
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
