use std::path::Path;

use media_browser_server::settings::Settings;

fn load(text: &str) -> Result<Settings, String> {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let file = dir.path().join("server.ron");
    std::fs::write(&file, text).unwrap();
    Settings::load(&file).map_err(|error| format!("{error:#}"))
}

fn with(change: impl Fn(String) -> String) -> Result<Settings, String> {
    load(&change(
        r#"(
            listen: "127.0.0.1:8090",
            public_url: "https://media.example",
            data_dir: "data",
            roots: [(name: "Films", path: "/films"), (name: "Series", path: "/series")],
            scan_interval_minutes: 15,
        )"#
        .to_owned(),
    ))
}

#[test]
fn the_example_file_loads() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../settings/server.example.ron");
    let settings = Settings::load(&example).unwrap();
    assert_eq!(settings.roots[0].name, "Media");
    assert!(settings.tls.is_none());
}

#[test]
fn the_file_for_docker_loads_once_the_address_is_filled_in() {
    let file = "../../docker/media-machine/server.example.ron";
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
    assert!(load(&text).unwrap_err().contains("public_url"));
    let settings = load(&text.replace(
        r#"public_url: """#,
        r#"public_url: "https://media.example""#,
    ))
    .unwrap();
    assert_eq!(settings.data_dir, Path::new("/data"));
    assert_eq!(settings.roots[0].path, Path::new("/media"));
}

#[test]
fn tls_and_the_metadata_key_may_be_left_out() {
    let settings = with(|text| text).unwrap();
    assert!(settings.tls.is_none() && settings.tmdb_key.is_none());
}

#[test]
fn an_unknown_field_is_an_error_that_names_it() {
    let error = with(|text| text.replace("listen:", "lissten: 1, listen:")).unwrap_err();
    assert!(error.contains("lissten"), "{error}");
    let error = with(|text| text.replace(r#"path: "/films""#, r#"path: "/films", size: 3"#));
    assert!(error.as_ref().unwrap_err().contains("size"), "{error:?}");
}

#[test]
fn a_missing_file_is_an_error_that_names_it() {
    let error = Settings::load(Path::new("no/such/server.ron")).unwrap_err();
    assert!(format!("{error:#}").contains("no/such/server.ron"));
}

/// Each of these would give two files the same link, or a file no link at all.
#[test]
fn root_names_that_make_links_ambiguous_are_refused() {
    for name in ["Series", "", "Films/Old"] {
        let error = with(|text| text.replace("\"Films\"", &format!("{name:?}"))).unwrap_err();
        assert!(error.contains("root"), "{name:?}: {error}");
    }
}

/// Every video there would be listed twice, with two links.
#[test]
fn roots_inside_one_another_are_refused_by_both_names() {
    for (films, series) in [
        ("/films", "/films"),
        ("/films", "/films/"),
        ("/films", "/films/./Series"),
        ("/disk/films/old", "/disk"),
        ("films", "films/Series"),
    ] {
        let error = with(|text| {
            text.replace("\"/films\"", &format!("{films:?}"))
                .replace("\"/series\"", &format!("{series:?}"))
        });
        let error = error.expect_err(series);
        assert!(
            error.contains("\"Films\"") && error.contains("\"Series\""),
            "{error}"
        );
        assert_eq!(error.lines().count(), 1, "{error}");
    }
    // Only alike by their names.
    with(|text| text.replace("\"/series\"", "\"/films 2\"")).unwrap();
}

#[test]
fn a_public_url_no_player_can_open_is_refused() {
    for url in [
        "media.example:8090",
        "ftp://media.example",
        "https://media.example/?a=b",
        "https://media.example/#films",
    ] {
        let error = with(|text| text.replace("https://media.example", url)).unwrap_err();
        assert!(error.contains("public_url"), "{url}: {error}");
    }
}

#[test]
fn plain_http_is_accepted_on_every_address() {
    for address in ["127.0.0.1:8090", "0.0.0.0:8090", "[::]:8090"] {
        for scheme in ["http", "https"] {
            with(|text| {
                text.replace("127.0.0.1:8090", address)
                    .replace("https", scheme)
            })
            .unwrap();
        }
    }
}

#[test]
fn a_plain_public_address_and_certificates_contradict_each_other() {
    let error = with(|text| {
        let tls = r#"tls: Some((certificate: "cert.pem", key: "key.pem")), scan_interval"#;
        text.replace("https", "http").replace("scan_interval", tls)
    });
    let error = error.unwrap_err();
    assert!(
        error.contains("public_url") && error.contains("tls"),
        "{error}"
    );
}

#[test]
fn titles_come_in_english_unless_the_settings_name_another_language() {
    assert_eq!(with(|text| text).unwrap().language, "en");
    let in_language = |language: &str| {
        with(|text| text.replace("roots", &format!("language: {language:?}, roots")))
    };
    assert_eq!(in_language("de").unwrap().language, "de");
    assert_eq!(in_language("pt-BR").unwrap().language, "pt-BR");
    assert!(in_language("German").unwrap_err().contains("language"));
}

#[test]
fn the_metadata_key_shows_in_no_print() {
    let settings = with(|text| text.replace("roots", r#"tmdb_key: Some("a-secret"), roots"#));
    let settings = settings.unwrap();
    assert!(!format!("{settings:?}").contains("a-secret"));
    assert_eq!(settings.tmdb_key.unwrap().0, "a-secret");
}

/// The server itself knows no such path: only a proxy that takes it off makes the links work.
#[test]
fn a_path_in_the_public_url_needs_a_proxy() {
    let load = |tls: &str| {
        with(|text| {
            text.replace("https://media.example", "https://media.example/films/")
                .replace("scan_interval", &format!("tls: {tls}, scan_interval"))
        })
    };
    load("None").unwrap();
    let error = load(r#"Some((certificate: "cert.pem", key: "key.pem"))"#).unwrap_err();
    assert!(error.contains("public_url"), "{error}");
}
