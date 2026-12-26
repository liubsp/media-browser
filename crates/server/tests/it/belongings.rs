//! Which subtitles, pictures and texts belong to a video that is deleted, and which are somebody's own.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use media_browser_server::library::Options;

use crate::remove::{add, asked, open, question, series, takes, video};
use crate::shelf::{Shelf, quick};
use crate::site::{Site, no_pictures};

fn shelf_of(paths: &[&str]) -> Shelf {
    let shelf = Shelf::new(&["Media"]);
    add(&shelf, paths);
    shelf
}

#[tokio::test]
async fn a_download_leaves_nothing_behind() {
    let release = "Media/Films/Alien.1979.1080p.WEB-GROUP";
    let film = format!("{release}/Alien.1979.1080p.WEB-GROUP.mkv");
    let gone = [
        "",
        "Alien.1979.1080p.WEB-GROUP.nfo",
        "Alien.1979.1080p.WEB-GROUP.srr",
        "RARBG.txt",
        "WWW.EXAMPLE.ORG.jpg",
        "poster.jpg",
        "Visit us.url",
        "Screens/",
        "Screens/screen 1.png",
        "Screens/screen 2.png",
        "Proof/",
        "Proof/alien-proof.jpg",
        "Sample/",
        "Sample/alien-sample.mkv",
        "Subs/",
        "Subs/2_English.srt",
        "Subs/3_German.idx",
        "Subs/3_German.sub",
    ];
    let gone = gone.map(|path| format!("{release}/{path}"));
    let shelf = shelf_of(&["Media/Films/Brazil.1985.mkv", &film]);
    for path in gone.iter().filter(|path| !path.ends_with('/')) {
        shelf.add(path);
    }
    let site = open(&shelf).await;
    let gone: Vec<&str> = gone.iter().chain([&film]).map(String::as_str).collect();
    let question = takes(&shelf, &site, &video(&site, &film), &gone).await;
    assert!(!question.others_stay);
}

/// Numbered clips read as a series, whose pictures these seem to be.
#[tokio::test]
async fn clips_take_no_photos_of_a_holiday() {
    for clip in ["0", "Day 0", "Lisbon 0"] {
        let clips: Vec<String> = (1..=8)
            .map(|number| format!("Media/Lisbon/{clip}{number}.mp4"))
            .collect();
        let clips: Vec<&str> = clips.iter().map(String::as_str).collect();
        let shelf = shelf_of(&clips);
        for number in 1..=100 {
            shelf.add(&format!("Media/Lisbon/IMG_{number:04}.jpg"));
            shelf.add(&format!("Media/Lisbon/{clip}{number}.jpg"));
        }
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &series(&site, "Lisbon"), &clips).await;
        assert!(question.others_stay);
    }
}

#[tokio::test]
async fn a_clip_takes_nobodys_papers_and_pictures() {
    let clip = "Media/Lisbon/The tram.mp4";
    let own = [
        "Media/Lisbon/The tram.jpg",
        "Media/Lisbon/The tram-thumb.jpg",
    ];
    let shelf = shelf_of(&[
        clip,
        own[0],
        own[1],
        "Media/Lisbon/The tram 2.jpg",
        "Media/Lisbon/The tram at night.jpg",
        "Media/Lisbon/The tram back.jpg",
        "Media/Lisbon/thesis.txt",
        "Media/Lisbon/passwords.txt",
        "Media/Lisbon/settings.xml",
        "Media/Lisbon/Art/own drawing.png",
        "Media/Lisbon/Clips/The harbour.mp4",
    ]);
    for number in 0..25 {
        shelf.add(&format!("Media/Lisbon/IMG_{number}.jpg"));
    }
    let site = open(&shelf).await;
    let gone = [clip, own[0], own[1]];
    takes(&shelf, &site, &video(&site, clip), &gone).await;
    // With no other clip left, there is still nobody's for certain.
    shelf.remove("Media/Lisbon/Clips/The harbour.mp4");
    shelf.add(clip);
    site.library.rescan().await;
    let question = takes(&shelf, &site, &video(&site, clip), &[clip]).await;
    assert!(question.others_stay);
}

/// A number is no season for certain, and even around a season there may be other things.
#[tokio::test]
async fn what_lies_above_goes_only_with_a_series_of_its_own() {
    let clips = ["Media/Fotos/3/01.mp4", "Media/Fotos/3/02.mp4"];
    let shelf = shelf_of(&clips);
    add(
        &shelf,
        &[
            "Media/Fotos/4/beach.jpg",
            "Media/Fotos/brief.txt",
            "Media/Fotos/cover.jpg",
            "Media/Sonstiges/Season 1/Coral S01E01.mkv",
            "Media/Sonstiges/testament.txt",
            "Media/Sonstiges/poster.jpg",
            "Media/Sonstiges/season01-poster.jpg",
            "Media/Sonstiges/tvshow.nfo",
        ],
    );
    let site = open(&shelf).await;
    let gone = [clips[0], clips[1], "Media/Fotos/3/"];
    let question = takes(&shelf, &site, &series(&site, "Fotos"), &gone).await;
    assert!(question.others_stay);
    let gone = [
        "Media/Sonstiges/Season 1/Coral S01E01.mkv",
        "Media/Sonstiges/Season 1/",
    ];
    let episode = video(&site, gone[0]);
    let question = takes(&shelf, &site, &episode, &gone).await;
    assert!(question.others_stay);
}

/// Media programs write both for every episode.
#[tokio::test]
async fn a_season_takes_what_is_named_after_its_episodes() {
    let of = |number: usize| {
        [".mkv", ".nfo", "-thumb.jpg"]
            .map(|end| format!("Media/Coral/Season 1/Coral S01E{number:02}{end}"))
    };
    let all: Vec<String> = (1..=24).flat_map(of).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let folders = ["Media/Coral/Season 1/", "Media/Coral/"];
    let shelf = shelf_of(&all);
    let site = open(&shelf).await;
    let gone = [&all[..], &folders].concat();
    let question = takes(&shelf, &site, &series(&site, "Coral"), &gone).await;
    assert_eq!((question.extras, question.others_stay), (48, false));

    // One after the other, as they are watched.
    let shelf = shelf_of(&all[..9]);
    let site = open(&shelf).await;
    for (index, episode) in all[..9].chunks(3).enumerate() {
        let rest: &[&str] = if index == 2 { &folders } else { &[] };
        let gone = [episode, rest].concat();
        let question = takes(&shelf, &site, &video(&site, episode[0]), &gone).await;
        assert!(!question.others_stay);
    }
}

/// A phone gives a clip and the photo taken with it the same name.
#[tokio::test]
async fn a_photo_with_the_name_of_a_clip_stays() {
    for folder in ["Media", "Media/Films", "Media/Lisbon"] {
        let clip = format!("{folder}/IMG_1234.mov");
        let shelf = shelf_of(&[&clip, &format!("{folder}/The tram.mp4")]);
        shelf.write(&format!("{folder}/IMG_1234.jpg"), vec![0; 3 << 20]);
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &video(&site, &clip), &[&clip]).await;
        assert!(question.others_stay, "{folder}");
    }
    // Nor do digits tell whose a small one is.
    let shelf = shelf_of(&["Media/Lisbon/01.mp4", "Media/Lisbon/01.jpg"]);
    shelf.add("Media/Lisbon/._01.jpg");
    let site = open(&shelf).await;
    let clip = "Media/Lisbon/01.mp4";
    takes(&shelf, &site, &video(&site, clip), &[clip]).await;
}

/// Journeys and parties have a year, a place in capitals and discs, and sports have seasons.
#[tokio::test]
async fn a_release_has_a_quality_or_a_season_in_its_name() {
    for (folder, name) in [
        ("Lisbon 2019", "Lisbon 2019"),
        ("Lisbon (2019)", "Lisbon (2019)"),
        ("Urlaub-USA", "Urlaub-USA"),
        ("Hochzeit CD1", "Hochzeit CD1"),
        ("Konzert DVD", "Konzert DVD"),
        ("Ski Season 3", "Ski"),
        ("Fussball Saison 2", "Fussball Saison 2 Finale"),
        ("Galaxy S10", "Galaxy"),
    ] {
        let film = format!("Media/{folder}/{name}.mp4");
        let shelf = shelf_of(&[&film, &format!("Media/{folder}/passwords.txt")]);
        for number in 0..20 {
            shelf.add(&format!("Media/{folder}/IMG-WA{number:04}.jpg"));
        }
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &video(&site, &film), &[&film]).await;
        assert!(question.others_stay, "{folder}");
    }
}

#[tokio::test]
async fn folders_for_pictures_go_only_with_a_release() {
    for (folder, picture) in [
        ("Handy", "Screenshots/Pass.jpg"),
        ("Bewerbung", "Cover/anschreiben.jpg"),
        ("Kurs", "Proof/zeugnis.jpg"),
        ("Alien.1979.1080p.WEB-GROUP", "Proof/zeugnis.txt"),
    ] {
        let film = format!("Media/{folder}/{folder}.mp4");
        let others = ["poster.jpg", picture].map(|name| format!("Media/{folder}/{name}"));
        let shelf = shelf_of(&[&film, &others[0], &others[1]]);
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &video(&site, &film), &[&film]).await;
        assert!(question.others_stay, "{picture}");
    }
}

/// The folder stays then, and nobody has to guess what is missing in it.
#[tokio::test]
async fn one_file_that_may_be_somebodys_keeps_all_of_them() {
    let own = [
        "Media/Alien/Alien.mkv",
        "Media/Alien/Alien.srt",
        "Media/Alien/Alien.nfo",
        "Media/Alien/Subs/Alien.de.srt",
    ];
    let along = [
        "Media/Alien/poster.jpg",
        "Media/Alien/movie.nfo",
        "Media/Alien/disc.png",
        "Media/Alien/extrafanart/fanart1.jpg",
        "Media/Alien/.DS_Store",
        "Media/Alien/Sample/sample.mkv",
        "Media/Alien/Extras/Making of.mkv",
        "Media/Alien/Subs/German.srt",
    ];
    let folders = ["", "Sample/", "Extras/", "Subs/", "empty/", "extrafanart/"];
    let folders = folders.map(|folder| format!("Media/Alien/{folder}"));
    for odd in [
        None,
        Some("passwords.txt"),
        Some("beach.jpg"),
        Some("song.mp3"),
        Some("Aliens.wmv"),
        Some("Art/drawing.png"),
        Some("Extras/interview.mka"),
        Some("Subs/notes.txt"),
        Some("a link"),
    ] {
        let shelf = shelf_of(&[&own[..], &along].concat());
        std::fs::create_dir(shelf.path("Media/Alien/empty")).unwrap();
        match odd {
            Some("a link") => {
                shelf.add("elsewhere/notes.txt");
                let to = shelf.path("Media/Alien/a link");
                symlink(shelf.path("elsewhere"), to).unwrap();
            }
            Some(odd) => shelf.add(&format!("Media/Alien/{odd}")),
            None => {}
        }
        let site = open(&shelf).await;
        let mut gone = own.to_vec();
        if odd.is_none() {
            gone.extend(along);
            gone.extend(folders.iter().map(String::as_str));
        }
        let question = takes(&shelf, &site, &video(&site, own[0]), &gone).await;
        assert_eq!(question.others_stay, odd.is_some(), "{odd:?}");
    }
}

#[tokio::test]
async fn one_file_that_may_be_somebodys_keeps_the_series_folder() {
    let first = [
        "Media/Coral/Season 1/Coral S01E01.mkv",
        "Media/Coral/Season 1/cover.jpg",
    ];
    let second = [
        "Media/Coral/Season 2/Coral S02E01.mkv",
        "Media/Coral/Season 2/cover.jpg",
    ];
    let seasons = ["Media/Coral/Season 1/", "Media/Coral/Season 2/"];
    let above = ["Media/Coral/poster.jpg", "Media/Coral/tvshow.nfo"];
    let all = [&first[..], &second, &above].concat();
    for (odd, gone) in [
        // A season's folder can still go.
        (
            "Media/Coral/letter.txt",
            [&first[..], &second, &seasons].concat(),
        ),
        (
            "Media/Coral/Season 1/letter.txt",
            [&first[..1], &second, &seasons[1..]].concat(),
        ),
    ] {
        let shelf = shelf_of(&all);
        shelf.add(odd);
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &series(&site, "Coral"), &gone).await;
        assert!(question.others_stay, "{odd}");
    }
}

/// `Lisbon landscape` is a photo's title.
#[tokio::test]
async fn a_hyphen_or_a_dot_stands_behind_the_name_of_a_video() {
    let gone = [
        "Media/Lisbon.mp4",
        "Media/Lisbon-landscape.jpg",
        "Media/Lisbon.poster.jpg",
    ];
    let shelf = shelf_of(&gone);
    add(
        &shelf,
        &["Media/Lisbon landscape.jpg", "Media/Lisbon Screenshot.png"],
    );
    let site = open(&shelf).await;
    takes(&shelf, &site, &video(&site, gone[0]), &gone).await;
}

/// Those first that may be somebody's after all.
#[tokio::test]
async fn the_question_names_what_goes_along() {
    let season = "Media/Coral.S01.1080p.WEB-GROUP";
    let shelf = Shelf::new(&["Media"]);
    for number in 1..=3 {
        for end in [".mkv", ".en.srt", ".nfo", "-thumb.jpg"] {
            shelf.add(&format!(
                "{season}/Coral.S01E0{number}.1080p.WEB-GROUP{end}"
            ));
        }
    }
    for name in [
        ".DS_Store",
        "Sample/a sample.mkv",
        "Screens/beach.jpg",
        "notes.txt",
        "poster.jpg",
    ] {
        shelf.add(&format!("{season}/{name}"));
    }
    let site = open(&shelf).await;
    let all = question(&site, &series(&site, "Coral")).await;
    assert_eq!(all.extras, 11);
    assert_eq!(all.extra_names, ["notes.txt", "beach.jpg", "a sample.mkv"]);
    let first = video(&site, &format!("{season}/Coral.S01E01.1080p.WEB-GROUP.mkv"));
    let first = question(&site, &first).await;
    let own = ["-thumb.jpg", ".nfo"].map(|end| format!("Coral.S01E01.1080p.WEB-GROUP{end}"));
    assert_eq!(first.extra_names, own);
}

/// It must not hide behind `and 2 more`.
#[tokio::test]
async fn what_may_be_somebodys_is_named_before_all_others() {
    let release = "Alien.1979.1080p.WEB-GROUP";
    let of_release = ["nfo", "sfv", "srr"].map(|end| format!("{release}.{end}"));
    let [nfo, sfv, srr] = of_release.each_ref().map(String::as_str);
    let screens = ["Screens/01.png", "Screens/02.png", "Screens/03.png"];
    let advertisements = ["AhaShare.com.txt", "Downloaded from.txt", "RARBG.txt"];
    let usual = ["backdrop.jpg", "banner.jpg", "cover.jpg", "season.nfo"];
    for (folder, others, first) in [
        (
            release,
            [&screens[..], &["passport.jpg"]].concat(),
            ["passport.jpg", "01.png", "02.png"],
        ),
        (
            release,
            [&advertisements[..], &["notes.txt", "passport.jpg"]].concat(),
            ["notes.txt", "passport.jpg", "AhaShare.com.txt"],
        ),
        (
            release,
            vec![nfo, sfv, srr, "passport.jpg"],
            ["passport.jpg", nfo, sfv],
        ),
        (
            "Papiere",
            [&usual[..], &["steuer.url", "kaufvertrag.nfo"]].concat(),
            ["kaufvertrag.nfo", "steuer.url", "backdrop.jpg"],
        ),
        (
            "Papiere",
            vec![
                ".DS_Store",
                "Sample/sample.mkv",
                "Alien-thumb.jpg",
                "poster.jpg",
            ],
            ["sample.mkv", "poster.jpg", "Alien-thumb.jpg"],
        ),
    ] {
        let film = format!("Media/{folder}/Alien.mkv");
        let shelf = shelf_of(&[&film]);
        for name in others {
            shelf.add(&format!("Media/{folder}/{name}"));
        }
        let site = open(&shelf).await;
        let question = question(&site, &video(&site, &film)).await;
        assert_eq!(question.extra_names, first);
    }
}

/// However many videos there are.
#[tokio::test]
async fn more_than_thirty_pictures_and_texts_are_a_collection() {
    let gone = [
        "Media/Coral/Season 1/Coral S01E01.mkv",
        "Media/Coral/Season 1/Coral S01E02.mkv",
    ];
    let shelf = shelf_of(&gone);
    for number in 0..31 {
        shelf.add(&format!("Media/Coral/Season 1/{number}.nfo"));
    }
    let site = open(&shelf).await;
    let question = takes(&shelf, &site, &series(&site, "Coral"), &gone).await;
    assert!(question.others_stay);
}

#[tokio::test]
async fn subtitles_in_a_folder_of_their_episode_go_with_it() {
    let season = "Media/Coral.S01.1080p.WEB-GROUP";
    let episode = |number| format!("{season}/Coral.S01E0{number}.1080p.WEB-GROUP");
    let [first, second] = [1, 2].map(|number| format!("{}.mkv", episode(number)));
    let subtitles = |number: usize| {
        let folder = format!("{season}/Subs/Coral.S01E0{number}.1080p.WEB-GROUP");
        [
            format!("{folder}/2_English.srt"),
            format!("{folder}/._2_English.srt"),
            format!("{folder}/"),
        ]
    };
    let shelf = shelf_of(&[&first, &second]);
    for path in [1, 2].into_iter().flat_map(|n| subtitles(n)[..2].to_vec()) {
        shelf.add(&path);
    }
    let site = open(&shelf).await;
    let with = |number: usize, others: &[&str]| -> Vec<String> {
        let others = others.iter().map(|path| path.to_string());
        subtitles(number).into_iter().chain(others).collect()
    };
    let gone = with(1, &[&first]);
    let gone: Vec<&str> = gone.iter().map(String::as_str).collect();
    let question = takes(&shelf, &site, &video(&site, &first), &gone).await;
    assert!(!question.others_stay);
    let [subs, folder] = [format!("{season}/Subs/"), format!("{season}/")];
    let gone = with(2, &[&second, &subs, &folder]);
    let gone: Vec<&str> = gone.iter().map(String::as_str).collect();
    let question = takes(&shelf, &site, &video(&site, &second), &gone).await;
    assert!(!question.others_stay);
}

/// Such a folder is more than one for subtitles.
#[tokio::test]
async fn an_episode_among_the_subtitles_is_an_episode() {
    let first = "Media/Coral/Season 1/Coral S01E01.mkv";
    let others = [
        "Media/Coral/Season 1/Subs/Coral S01E01/English.srt",
        "Media/Coral/Season 1/Coral S01E02.nfo",
        "Media/Coral/poster.jpg",
    ];
    let folders = [
        "Media/Coral/",
        "Media/Coral/Season 1/",
        "Media/Coral/Season 1/Subs/",
        "Media/Coral/Season 1/Subs/Coral S01E01/",
        "Media/Coral/Season 1/Subs/Coral S01E01/More/",
    ];
    for (folders, folder) in [(&folders[..4], folders[3]), (&folders, folders[4])] {
        let second = &*format!("{folder}Coral S01E02.mkv");
        let shelf = shelf_of(&[first, &format!("{second}.part")]);
        add(&shelf, &others);
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &video(&site, first), &[first]).await;
        assert!(question.others_stay);
        shelf.add(first);
        shelf.rename(&format!("{second}.part"), second);
        site.library.rescan().await;
        let gone = [&[first, second], &others[..], folders].concat();
        let question = takes(&shelf, &site, &series(&site, "Coral"), &gone).await;
        assert_eq!(question.videos, 2);
    }
}

/// It is a film or an episode all the same, and what lies there may be its own.
#[tokio::test]
async fn a_video_nobody_plays_keeps_what_may_be_its_own() {
    for other in ["Aliens.wmv", "Aliens.vob", "Aliens.mkv.part"] {
        let film = "Media/Alien/Alien.mkv";
        let shelf = shelf_of(&[film, &format!("Media/Alien/{other}")]);
        for name in ["Aliens.srt", "Aliens.nfo", "Aliens.jpg", "English.srt"] {
            shelf.add(&format!("Media/Alien/{name}"));
        }
        let site = open(&shelf).await;
        let question = takes(&shelf, &site, &video(&site, film), &[film]).await;
        assert!(question.others_stay, "{other}");
    }
    let films = ["Media/Alien.mkv", "Media/Brazil/Brazil.mkv"];
    let shelf = shelf_of(&films);
    add(
        &shelf,
        &[
            "Media/Alien.mkv.part",
            "Media/Alien.srt",
            "Media/Brazil/poster.jpg",
            "Media/Brazil/Old/Brazil 1985.wmv",
        ],
    );
    let site = open(&shelf).await;
    for film in films {
        takes(&shelf, &site, &video(&site, film), &[film]).await;
    }
}

/// On a library that learns nothing by itself any more.
async fn unaware(shelf: &Shelf) -> Site {
    let hour = Duration::from_secs(60 * 60);
    let options = Options {
        gather: hour,
        between_rules: hour,
        ..quick()
    };
    Site::open(shelf, options, no_pictures()).await
}

/// Nobody has seen it on a page yet.
#[tokio::test]
async fn a_new_video_keeps_what_may_be_its_own() {
    let film = "Media/Alien/Alien.mkv";
    let shelf = shelf_of(&[film]);
    let site = unaware(&shelf).await;
    for name in ["Aliens.mkv", "English.srt", "poster.jpg", "Aliens.nfo"] {
        shelf.add(&format!("Media/Alien/{name}"));
    }
    let question = takes(&shelf, &site, &video(&site, film), &[film]).await;
    assert!(question.others_stay);
}

/// What a camera made is larger than what comes with a download.
#[tokio::test]
async fn a_release_has_no_large_pictures() {
    let film = "Media/Lisbon 1080p/Lisbon 1080p.mp4";
    let shelf = shelf_of(&[film]);
    shelf.write("Media/Lisbon 1080p/beach.jpg", vec![0; 3 << 20]);
    let site = open(&shelf).await;
    let question = takes(&shelf, &site, &video(&site, film), &[film]).await;
    assert!(question.others_stay);
}

#[tokio::test]
async fn a_season_that_is_a_link_keeps_the_pictures_of_the_series() {
    let first = "Media/Coral/Season 1/Coral S01E01.mkv";
    let shelf = shelf_of(&[
        first,
        "Media/Coral/poster.jpg",
        "elsewhere/Coral S02E01.mkv",
    ]);
    symlink(shelf.path("elsewhere"), shelf.path("Media/Coral/Season 2")).unwrap();
    let site = open(&shelf).await;
    let gone = [first, "Media/Coral/Season 1/"];
    takes(&shelf, &site, &video(&site, first), &gone).await;

    // One further down, to what no page shows.
    let film = "Media/Alien/Alien.mkv";
    let shelf = shelf_of(&[film, "Media/Alien/poster.jpg", "elsewhere/Aliens.wmv"]);
    std::fs::create_dir(shelf.path("Media/Alien/Old")).unwrap();
    symlink(shelf.path("elsewhere"), shelf.path("Media/Alien/Old/More")).unwrap();
    let site = open(&shelf).await;
    takes(&shelf, &site, &video(&site, film), &[film]).await;
}

#[tokio::test]
async fn only_a_language_stands_behind_the_name_of_subtitles() {
    let gone = [
        "Media/Look.mkv",
        "Media/Look.de.srt",
        "Media/Look.pt-BR.forced.srt",
        "Media/Look.en.cc.srt",
        "Media/Look.en.2.srt",
    ];
    let shelf = shelf_of(&gone);
    add(
        &shelf,
        &[
            "Media/Look Up.wmv",
            "Media/Look Up.srt",
            "Media/Look ii.srt",
            "Media/Look.2.srt",
            "Media/Look no 2.srt",
            "Media/Look.en.1979.srt",
            "Media/Look.forced.2.srt",
        ],
    );
    let site = open(&shelf).await;
    takes(&shelf, &site, &video(&site, gone[0]), &gone).await;
}

/// The folder of a disc or a quality goes, but not the one around it.
#[tokio::test]
async fn the_question_tells_of_what_stays_around_a_disc() {
    for (folder, file) in [
        ("Coral/Season 1/1080p", "Coral S01E01.mkv"),
        ("Coral/Season 1/Disc 1", "Coral S01E01.mkv"),
        ("Alien/CD1", "Alien.mkv"),
    ] {
        let video_there = format!("Media/{folder}/{file}");
        let around = folder.rsplit_once('/').unwrap().0;
        let shelf = shelf_of(&[&video_there, &format!("Media/{around}/cover.jpg")]);
        let site = open(&shelf).await;
        let gone = [&*video_there, &format!("Media/{folder}/")];
        let question = takes(&shelf, &site, &video(&site, &video_there), &gone).await;
        assert!(question.others_stay, "{folder}");
    }
    let shelf = shelf_of(&["Media/Alien/CD1/Alien.mkv", "Media/Alien/CD2/Alien.mkv"]);
    let site = open(&shelf).await;
    let first = "Media/Alien/CD1/Alien.mkv";
    assert!(!question(&site, &video(&site, first)).await.others_stay);
    // An empty folder is no file.
    std::fs::create_dir(shelf.path("Media/Alien/empty")).unwrap();
    shelf.remove_folder("Media/Alien/CD2");
    site.library.rescan().await;
    let gone = [first, "Media/Alien/CD1/"];
    let question = takes(&shelf, &site, &video(&site, first), &gone).await;
    assert!(!question.others_stay);
}

/// Beside a loose film may lie thousands of files.
#[tokio::test]
async fn beside_a_loose_film_no_other_file_is_looked_at() {
    for folder in ["Media", "Media/Films"] {
        let in_folder = |name: &str| format!("{folder}/{name}");
        let gone = [
            "Alien.mkv",
            "Alien.en.srt",
            "Subs/Alien.de.srt",
            "Alien.nfo",
            "Alien.jpg",
            "Alien-poster.jpg",
        ];
        let gone = gone.map(in_folder);
        let shelf = shelf_of(&gone.each_ref().map(String::as_str));
        for name in [
            "Alien-trailer.mkv",
            "Alien 2.jpg",
            "Alien at night.jpg",
            "Brazil.nfo",
            "Brazil-poster.jpg",
            "poster.jpg",
            "notes.txt",
            ".DS_Store",
            "Brazil.mkv",
            "Brazil.srt",
            "Screens/screen.png",
            "Subs/German.srt",
        ] {
            shelf.add(&in_folder(name));
        }
        let touched: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
        let seen = Arc::clone(&touched);
        let options = Options {
            on_disk: Box::new(move |path| {
                seen.lock().unwrap().push(path.to_owned());
                Ok(())
            }),
            ..quick()
        };
        let site = Site::open(&shelf, options, no_pictures()).await;
        // All that is to see is seen already.
        site.library.rescan().await;
        touched.lock().unwrap().clear();
        let query = video(&site, &gone[0]);
        question(&site, &query).await;
        let mut touched = std::mem::take(&mut *touched.lock().unwrap());
        touched.sort();
        touched.dedup();
        let mut own: Vec<PathBuf> = gone.iter().map(|path| shelf.path(path)).collect();
        own.push(shelf.path("Media/.mediaignore"));
        own.sort();
        assert_eq!(touched, own);
        takes(&shelf, &site, &query, &gone.each_ref().map(String::as_str)).await;
    }
}

/// Such names may only seem the same.
#[tokio::test]
async fn nothing_belongs_to_a_name_that_is_no_text() {
    let shelf = shelf_of(&["Media/Brazil/Brazil.mkv"]);
    let folder = shelf.path("Media/Coral");
    std::fs::create_dir(&folder).unwrap();
    let path = |name: &[u8]| folder.join(OsStr::from_bytes(name));
    for name in [&b"F\xe4hre.mkv"[..], b"F\xf6hre.mkv", b"F\xf6hre.srt"] {
        if std::fs::write(path(name), name).is_err() {
            // A Mac's disk takes no such names.
            return;
        }
    }
    let site = open(&shelf).await;
    let there = site.library.folder("Media/Coral").unwrap().files;
    let first = there
        .iter()
        .find(|item| item.inside.ends_with(OsStr::from_bytes(b"F\xe4hre.mkv")));
    let query = format!("item={}", first.unwrap().id);
    let asked = question(&site, &query).await;
    assert_eq!((asked.videos, asked.subtitles, asked.extras), (1, 0, 0));
}

#[tokio::test]
async fn nothing_goes_while_nobody_can_tell_what_is_left_out() {
    let film = "Media/Alien.mkv";
    let shelf = shelf_of(&[film]);
    let site = open(&shelf).await;
    let rules = "Media/.mediaignore";
    shelf.write(rules, "Alien*");
    let permissions = PermissionsExt::from_mode(0o000);
    std::fs::set_permissions(shelf.path(rules), permissions).unwrap();
    let reply = asked(&site, &video(&site, film)).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_question_tells_of_a_season_that_is_left_out_just_now() {
    let gone = ["Media/Coral S02/Coral S02E01.mkv", "Media/Coral S02/"];
    let shelf = shelf_of(&[gone[0], "Media/Coral S01/Coral S01E01.mkv"]);
    let site = unaware(&shelf).await;
    shelf.write("Media/.mediaignore", "Coral S01E*\n");
    let question = takes(&shelf, &site, &series(&site, "Coral"), &gone).await;
    assert!(question.others_stay);
}

#[tokio::test]
async fn what_is_let_in_again_just_now_goes_along() {
    let gone = [
        "Media/Alien/Alien.mkv",
        "Media/Alien/poster.jpg",
        "Media/Alien/",
    ];
    let shelf = shelf_of(&gone[..2]);
    shelf.write("Media/.mediaignore", "poster.jpg\n");
    let site = unaware(&shelf).await;
    shelf.remove("Media/.mediaignore");
    takes(&shelf, &site, &video(&site, gone[0]), &gone).await;
}

/// Photos are numbered, too, but nobody calls them `thumb`.
#[tokio::test]
async fn the_last_episode_takes_the_picture_made_for_it() {
    let gone = [
        "Media/Coral/Coral S01E03.mkv",
        "Media/Coral/Coral S01E03-thumb.jpg",
    ];
    let shelf = shelf_of(&gone);
    shelf.add("Media/Coral/Coral S01E02-thumb.jpg");
    let site = open(&shelf).await;
    takes(&shelf, &site, &video(&site, gone[0]), &gone).await;
}
