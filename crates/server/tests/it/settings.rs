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
    assert_eq!(settings.roots[0].name, "Films");
    assert!(settings.tls.is_some());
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

#[test]
fn a_public_url_that_is_not_a_plain_https_address_is_refused() {
    for url in [
        "media.example:8090",
        "ftp://media.example",
        "http://media.example",
        "https://media.example/?a=b",
        "https://media.example/#films",
    ] {
        let error = with(|text| text.replace("https://media.example", url)).unwrap_err();
        assert!(error.contains("public_url"), "{url}: {error}");
    }
}

/// Films must not cross a network unencrypted. Loopback stays on the machine, for a proxy that adds HTTPS.
#[test]
fn without_a_certificate_only_loopback_is_listened_on() {
    let listen = |address: &str, tls: &str| {
        with(|text| text.replace(r#""127.0.0.1:8090","#, &format!("{address:?}, {tls}")))
    };
    let certificate = r#"tls: Some((certificate: "cert.pem", key: "key.pem")),"#;

    for address in ["127.0.0.1:8090", "127.8.9.1:8090", "[::1]:8090"] {
        listen(address, "tls: None,").unwrap();
        listen(address, certificate).unwrap();
    }
    for address in [
        "0.0.0.0:8090",
        "[::]:8090",
        "192.168.1.5:8090",
        "[::ffff:192.168.1.5]:8090",
        "[::ffff:0.0.0.0]:8090",
        "[fe80::1]:8090",
    ] {
        for no_tls in ["tls: None,", ""] {
            let error = listen(address, no_tls).unwrap_err();
            assert!(
                error.contains("certificate") && error.contains("127.0.0.1"),
                "{address}: {error}"
            );
        }
        listen(address, certificate).unwrap();
    }
}
