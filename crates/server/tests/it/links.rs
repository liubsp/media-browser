use std::path::Path;

use media_browser_server::link::{MediaId, media_url};
use url::Url;

/// Players remember where a film stopped by its link, so these strings may never change. The ids were computed
/// apart from this program, with a separate BLAKE3 implementation.
#[test]
fn links_are_permanent() {
    let link = |public_url: &str, root: &str, inside: &str| {
        let inside = Path::new(inside);
        let name = inside.file_name().unwrap().to_str().unwrap();
        media_url(
            &Url::parse(public_url).unwrap(),
            &MediaId::new(root, inside),
            name,
        )
    };

    assert_eq!(
        link(
            "https://media.example",
            "Films",
            "Alien (1979)/Alien (1979).mkv"
        ),
        "https://media.example/media/a8810c97fc4457cf/Alien%20%281979%29.mkv"
    );
    assert_eq!(
        link(
            "https://10.0.0.5:8090/films/",
            "Serien",
            "Größe 100%/S01E01 – «Начало»?.mkv"
        ),
        "https://10.0.0.5:8090/films/media/7c12eafb91e89e09/\
         S01E01%20%E2%80%93%20%C2%AB%D0%9D%D0%B0%D1%87%D0%B0%D0%BB%D0%BE%C2%BB%3F.mkv"
    );
}

#[test]
fn an_id_reads_back_from_its_text_and_from_nothing_else() {
    let id = MediaId::new("Films", Path::new("Alien (1979)/Alien (1979).mkv"));
    assert_eq!(id.to_string().parse(), Ok(id));

    for text in [
        "",
        "a8810c97fc4457c",
        "a8810c97fc4457cf0",
        "A8810C97FC4457CF",
        "+8810c97fc4457cf",
        "g8810c97fc4457cf",
        "../../etc/passwd",
    ] {
        assert!(
            text.parse::<MediaId>().is_err(),
            "{text:?} was taken for an id"
        );
    }
}
