//! What nothing from outside brings about.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::time::timeout;

use super::{Library, Options, Refusal, Target};
use crate::link::MediaId;
use crate::settings::{Root, Settings};
use crate::stream::MediaFiles;

/// Whoever dies amid a change may leave videos in no table, as if nobody had ever seen them.
#[tokio::test]
async fn a_death_amid_a_change_costs_no_video_its_link() {
    let folder = tempfile::tempdir().unwrap();
    let path = |inside: &str| folder.path().join(inside);
    let root = |name: &str| {
        std::fs::create_dir(path(name)).unwrap();
        Root {
            name: name.to_owned(),
            path: path(name),
        }
    };
    let settings = Settings {
        listen: "127.0.0.1:0".parse().unwrap(),
        public_url: "https://media.example".parse().unwrap(),
        data_dir: path("data"),
        roots: ["Media", "More"].map(root).into(),
        tls: None,
        scan_interval_minutes: 60,
        tmdb_key: None,
        language: "en".to_owned(),
    };
    // While `More` is scanned, another thread dies that has just taken out this video.
    let dying: Arc<Mutex<Option<(Library, MediaId)>>> = Arc::default();
    let options = |dying: &Arc<Mutex<Option<(Library, MediaId)>>>| Options {
        settle: Duration::ZERO,
        ffprobe: "none/ffprobe".into(),
        on_disk: Box::new({
            let (dying, more) = (Arc::clone(dying), path("More"));
            move |path: &Path| {
                if path.starts_with(&more)
                    && let Some((library, id)) = dying.lock().unwrap().take()
                {
                    let dies = move || {
                        let mut catalogue = library.0.catalogue.write().unwrap();
                        catalogue.take(id).unwrap();
                        panic!("a test lets it die amid a change");
                    };
                    std::thread::spawn(dies).join().unwrap_err();
                }
                Ok(())
            }
        }),
        ..Options::default()
    };
    let id = |library: &Library, name: &str| {
        let films = library.by_name();
        let film = films.iter().find(|film| film.file_name == name);
        film.map(|film| film.id)
    };

    std::fs::write(path("Media/Alien.mkv"), "Alien").unwrap();
    std::fs::write(path("Media/Contact.mkv"), "Contact").unwrap();
    let library = Library::open(&settings, options(&dying)).await.unwrap();
    library.rescan().await;
    let [alien, contact] = ["Alien.mkv", "Contact.mkv"].map(|name| id(&library, name).unwrap());
    // From now on only the store knows the link that belongs to the file.
    std::fs::rename(path("Media/Alien.mkv"), path("Media/Alien (1979).mkv")).unwrap();
    library.rescan().await;
    assert_eq!(id(&library, "Alien (1979).mkv"), Some(alien));

    std::fs::write(path("More/Brazil.mkv"), "Brazil").unwrap();
    *dying.lock().unwrap() = Some((library.clone(), alien));
    for _ in 0..2 {
        let looked = timeout(Duration::from_secs(5), library.look_now()).await;
        assert_eq!(looked.expect("it ends").silent, ["Media", "More"]);
    }
    for name in ["Alien (1979).mkv", "Brazil.mkv"] {
        assert_eq!(id(&library, name), None);
    }
    // What is known goes on playing, and stays.
    assert!(library.file(&contact).is_some());
    let plan = library.plan(Target::Video(contact)).await.unwrap();
    assert_eq!(library.remove(plan).await, Err(Refusal::Forbidden));
    assert!(path("Media/Contact.mkv").exists());
    library.close().await;

    let library = Library::open(&settings, options(&dying)).await.unwrap();
    library.rescan().await;
    assert_eq!(id(&library, "Alien (1979).mkv"), Some(alien));
    assert!(id(&library, "Brazil.mkv").is_some());
    library.close().await;
}
