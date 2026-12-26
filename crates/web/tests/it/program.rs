//! The program itself, from its settings file on.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent};
use media_browser_web::announce::Announced;
use media_browser_web::settings::{Announce, Settings};
use reqwest::StatusCode;
use serde_json::json;
use tempfile::TempDir;
use tokio::io::{AsyncBufReadExt, BufReader, Lines};
use tokio::process::{Child, ChildStderr, Command};
use tokio::time::timeout;
use url::Url;

use crate::stand_in::StandIn;
use crate::stand_in::library::Library;

const LIMIT: Duration = Duration::from_secs(20);

struct Program {
    child: Child,
    log: Lines<BufReader<ChildStderr>>,
    _folder: TempDir,
}

impl Program {
    fn start(settings: &str) -> Self {
        let folder = TempDir::new().unwrap();
        let file = folder.path().join("web.ron");
        std::fs::write(&file, settings).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_media-browser-web"))
            .arg("--settings")
            .arg(file)
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let log = BufReader::new(child.stderr.take().unwrap()).lines();
        Self {
            child,
            log,
            _folder: folder,
        }
    }

    /// The first line that holds these words.
    async fn says(&mut self, words: &str) -> String {
        let found = async {
            while let Some(line) = self.log.next_line().await.unwrap() {
                if line.contains(words) {
                    return line;
                }
            }
            panic!("the program ended without saying {words:?}");
        };
        timeout(LIMIT, found).await.expect("the line comes soon")
    }

    async fn address(&mut self) -> String {
        let line = self.says("listening on ").await;
        line.rsplit(' ').next().unwrap().to_owned()
    }
}

fn settings(server_url: &str, tls: &str) -> String {
    format!(
        "(listen: \"127.0.0.1:0\", server_url: \"{server_url}\", announce: None, relay: false, tls: {tls})"
    )
}

#[tokio::test]
async fn it_says_whether_it_reaches_the_server() {
    let server = format!("http://{}", StandIn::new(Library::new(3)).start().await);
    let mut program = Program::start(&settings(&server, "None"));
    let address = program.address().await;
    let line = program.says("the server ").await;
    assert!(
        line.contains("answers at") && line.contains(&server),
        "{line}"
    );
    let page = reqwest::get(format!("http://{address}/films"))
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);

    // Nobody listens on port 1.
    let mut program = Program::start(&settings("http://127.0.0.1:1/", "None"));
    let address = program.address().await;
    let line = program.says("the server ").await;
    assert!(
        line.contains("doesn't answer as it should at http://127.0.0.1:1"),
        "{line}"
    );
    let page = reqwest::get(format!("http://{address}/")).await.unwrap();
    assert_eq!(page.status(), StatusCode::SERVICE_UNAVAILABLE);

    for (order, words) in [
        (json!({ "away": true, "proxy": 200 }), "something else"),
        (json!({ "version": "another" }), "update both"),
    ] {
        let server = StandIn::new(Library::new(3));
        server.order(serde_json::from_value(order).unwrap());
        let mut program = Program::start(&settings(
            &format!("http://{}", server.start().await),
            "None",
        ));
        let line = program.says("the server ").await;
        assert!(!line.contains("the server answers"), "{line}");
        assert!(line.contains(words), "{line}");
    }
}

#[tokio::test]
async fn it_serves_https_and_trusts_no_server_with_an_unknown_certificate() {
    let folder = TempDir::new().unwrap();
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned(), "127.0.0.1".to_owned()])
        .unwrap();
    let (certificate, key) = (
        folder.path().join("cert.pem"),
        folder.path().join("key.pem"),
    );
    std::fs::write(&certificate, made.cert.pem()).unwrap();
    std::fs::write(&key, made.signing_key.serialize_pem()).unwrap();
    let tls = format!("Some((certificate: {certificate:?}, key: {key:?}))");
    let server = format!("http://{}", StandIn::new(Library::new(3)).start().await);
    let mut program = Program::start(&settings(&server, &tls));
    let address = program.address().await;
    let trusted = reqwest::Certificate::from_pem(made.cert.pem().as_bytes()).unwrap();
    let browser = reqwest::Client::builder()
        .tls_certs_only([trusted])
        .build()
        .unwrap();
    let page = browser
        .get(format!("https://{address}/films"))
        .send()
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);

    let mut other = Program::start(&settings(&format!("https://{address}"), "None"));
    let line = other.says("the server ").await;
    assert!(
        line.contains("doesn't answer") && line.contains("certificate"),
        "{line}"
    );
}

/// People read it in a container's log.
#[tokio::test]
async fn settings_that_are_wrong_end_it_with_one_line_that_says_what_to_change() {
    let right = settings("http://10.0.0.2:8090", "None");
    let announce =
        |inside: &str| right.replace("announce: None", &format!("announce: Some(({inside}))"));
    for (text, words) in [
        (
            right.replace("listen: ", "lissten: "),
            &["lissten", "listen"][..],
        ),
        (
            right.replace("server_url: \"http://10.0.0.2:8090\", ", ""),
            &["server_url"],
        ),
        (
            right.replace("127.0.0.1:0", "8080"),
            &["listen", "\"8080\"", "0.0.0.0:8080"],
        ),
        (
            right.replace("127.0.0.1:0", "192.0.2.1:80"),
            &["listen", "192.0.2.1:80"],
        ),
        (
            right.replace("http://", ""),
            &["server_url", "\"10.0.0.2:8090\"", "http://"],
        ),
        (
            right.replace("\"http://10.0.0.2:8090\"", "5"),
            &["server_url", "string"],
        ),
        (
            announce(r#"name: "Films", url: "nas:8080""#),
            &["announce", "url", "\"nas:8080\"", "http://"],
        ),
        (
            announce(r#"name: "", url: "http://10.0.0.3""#),
            &["announce.name", "1 to 63"],
        ),
        (
            announce(r#"name: "Films", url: "http://nas.local""#),
            &["announce.url", "nas.local", "every device"],
        ),
        (
            announce(r#"name: "Films", url: "http://10.0.0.3""#).replace(
                "tls: None",
                r#"tls: Some((certificate: "a.pem", key: "b.pem"))"#,
            ),
            &["announce.url", "https://", "tls"],
        ),
        (
            right.replace("relay: false", "relay: true"),
            &["relay", "address", "announce"],
        ),
        (
            right.replace(
                "tls: None",
                r#"tls: Some((certificate: "a.pem", key: "b.pem"))"#,
            ),
            &["tls", "a.pem", "PEM"],
        ),
        (right.replace(')', ""), &["line 1"]),
    ] {
        let mut program = Program::start(&text);
        let mut lines = Vec::new();
        while let Some(line) = program.log.next_line().await.unwrap() {
            lines.push(line);
        }
        assert_eq!(lines.len(), 1, "{lines:#?}");
        for word in words {
            assert!(lines[0].contains(word), "{word} isn't in: {}", lines[0]);
        }
        assert!(!program.child.wait().await.unwrap().success());
    }
}

#[test]
fn the_example_settings_are_valid() {
    let example = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../settings/web.example.ron"
    );
    let settings = Settings::load(example.as_ref()).unwrap();
    assert!(settings.announce.is_some());
}

#[test]
fn the_file_for_docker_beside_the_server_is_valid() {
    let file = "../../docker/media-machine/web.ron";
    let settings = Settings::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join(file)).unwrap();
    // It wouldn't leave the container's own network.
    assert!(settings.announce.is_none());
}

#[test]
fn the_file_for_docker_without_the_server_loads_once_both_addresses_are_filled_in() {
    let example = "../../docker/web-only/web.example.ron";
    let empty =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(example)).unwrap();
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("web.ron");
    let load = |text: &str| {
        std::fs::write(&file, text).unwrap();
        Settings::load(&file).map_err(|error| format!("{error:#}"))
    };
    assert!(load(&empty).unwrap_err().contains("server_url"));
    let half = empty.replace(
        r#"server_url: """#,
        r#"server_url: "https://media.example""#,
    );
    assert!(load(&half).unwrap_err().contains("announce.url"));
    let filled = half.replace(r#" url: """#, r#" url: "http://192.168.1.20:8080""#);
    let settings = load(&filled).unwrap();
    assert!(settings.announce.is_some() && settings.relay_url().is_none());
    let passing = filled.replace("relay: false", "relay: true");
    let relay_url = load(&passing).unwrap().relay_url().map(Url::to_string);
    assert_eq!(relay_url.as_deref(), Some("http://192.168.1.20:8080/"));
}

#[test]
fn addresses_that_can_not_work_are_refused() {
    let folder = TempDir::new().unwrap();
    let file = folder.path().join("web.ron");
    let load = |server_url: &str, announced: &str| {
        let announce = format!("Some((name: \"Films\", url: \"{announced}\"))");
        let text = format!(
            "(listen: \"[::]:80\", server_url: \"{server_url}\", announce: {announce}, relay: false, tls: None)"
        );
        std::fs::write(&file, text).unwrap();
        Settings::load(&file)
            .map(drop)
            .map_err(|error| format!("{error:#}"))
    };
    let (server, pages) = ("http://10.0.0.2:8096", "http://10.0.0.3:8080");
    assert_eq!(load(server, pages), Ok(()));
    assert_eq!(
        load("https://films.example", "https://pages.example/"),
        Ok(())
    );
    for wrong in ["ftp://10.0.0.2", "http://10.0.0.2/?a=b"] {
        assert!(
            load(wrong, pages).unwrap_err().contains("server_url"),
            "{wrong}"
        );
    }
    // Not every device can find these.
    for wrong in [
        "http://nas.local:8080",
        "http://nas.local.:8080",
        "http://localhost:8080",
        "http://127.0.0.1",
        "http://0.0.0.0",
        "http://[::1]",
    ] {
        assert!(
            load(server, wrong).unwrap_err().contains("announce"),
            "{wrong}"
        );
    }
}

/// On the loopback interface alone, so that nothing else hears of it.
#[tokio::test]
async fn the_app_finds_the_pages_by_their_announcement() {
    let quiet = || {
        let daemon = ServiceDaemon::new().unwrap();
        daemon.disable_interface(IfKind::All).unwrap();
        daemon.enable_interface(IfKind::LoopbackV4).unwrap();
        daemon.set_multicast_loop_v4(true).unwrap();
        daemon
    };
    // This machine may run the program, too.
    let is_ours = |name: &str| name.starts_with("Films & more.");
    let browser = quiet();
    let found = browser.browse("_media-browser._tcp.local.").unwrap();
    let announce = Announce {
        name: "Films & more".to_owned(),
        url: "http://192.0.2.7:8080/".parse().unwrap(),
    };
    let announced = Announced::by(quiet(), &announce, 8080).unwrap();
    let next = async |wanted: &dyn Fn(&ServiceEvent) -> bool| {
        let event = async {
            loop {
                let event = found.recv_async().await.unwrap();
                if wanted(&event) {
                    return event;
                }
            }
        };
        timeout(LIMIT, event).await.expect("it is heard soon")
    };
    let ServiceEvent::ServiceResolved(service) = next(
        &|event| matches!(event, ServiceEvent::ServiceResolved(it) if is_ours(it.get_fullname())),
    )
    .await
    else {
        unreachable!()
    };
    assert_eq!(
        service.get_property_val_str("url"),
        Some("http://192.0.2.7:8080/")
    );
    drop(announced);
    next(&|event| matches!(event, ServiceEvent::ServiceRemoved(_, name) if is_ours(name))).await;
    browser.shutdown().unwrap();
}
