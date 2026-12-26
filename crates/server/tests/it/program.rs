//! The program itself, started from a settings file and stopped by a signal.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::time::{Duration, Instant};

use axum::http::Method;

use crate::support::{Media, Server, collect, handshake, link_path, pattern, send};
use crate::tls::Certificate;

const FILM: &str = "Alien (1979)/Alien (1979).mkv";

struct Program {
    process: Child,
    address: String,
    /// What it logged before it listened.
    start_log: String,
    log: BufReader<ChildStderr>,
}

/// Where the settings file's path is given.
enum By {
    Flag,
    Environment,
}

impl Program {
    fn start(settings: &Path, by: &By) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_media-browser-server"));
        match by {
            By::Flag => command.arg("--settings").arg(settings),
            By::Environment => command.env("MEDIA_BROWSER_SETTINGS", settings),
        };
        let mut process = command.stderr(Stdio::piped()).spawn().unwrap();
        let mut log = BufReader::new(process.stderr.take().unwrap());
        let mut seen = String::new();
        let address = loop {
            let mut line = String::new();
            assert_ne!(log.read_line(&mut line).unwrap(), 0, "it ended:\n{seen}");
            if let Some((_, address)) = line.split_once("listening on ") {
                break address.trim().to_owned();
            }
            seen.push_str(&line);
        };
        Self {
            process,
            address,
            start_log: seen,
            log,
        }
    }

    /// Waits until the films are found.
    fn scanned(mut self) -> Self {
        let mut line = std::mem::take(&mut self.start_log);
        while !line.contains("was scanned") {
            line.clear();
            assert_ne!(self.log.read_line(&mut line).unwrap(), 0, "it ended");
        }
        self
    }

    /// Asks for a film and returns the connection, with nothing of the answer read.
    fn request(&self, path: &str) -> TcpStream {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        write!(
            stream,
            "GET {path} HTTP/1.1\r\nhost: media.example\r\nconnection: close\r\n\r\n"
        )
        .unwrap();
        stream
    }

    /// Stops the program as a service manager does, and returns how long it took to end well.
    fn stop(mut self, signal: &str) -> Duration {
        let id = self.process.id().to_string();
        let asked = Instant::now();
        let sent = Command::new("kill").args([signal, &id]).status().unwrap();
        assert!(sent.success());
        let ended = self.process.wait().unwrap();
        let mut log = String::new();
        self.log.read_to_string(&mut log).unwrap();
        assert!(ended.success(), "{ended}:\n{log}");
        asked.elapsed()
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn settings(media: &Media, data_dir: &str, tls: &str) -> std::path::PathBuf {
    let text = format!(
        r#"(
            listen: "127.0.0.1:0",
            public_url: "https://media.example",
            data_dir: {:?},
            roots: [
                (name: "Media", path: {:?}),
                (name: "Unplugged", path: {:?}),
            ],
            scan_interval_minutes: 15,
            tls: {tls},
        )"#,
        media.path(data_dir),
        media.path(""),
        // Beside the other, for no root may lie inside another.
        media.path("").with_file_name("no such folder"),
    );
    media.add(&format!("{data_dir}.ron"), text)
}

#[test]
fn a_link_outlives_restarts_and_the_data_folder() {
    let media = Media::new();
    let content = pattern(100_000);
    media.add(FILM, &content);
    let link = link_path(FILM);

    for (data_dir, by, signal) in [
        ("first", By::Flag, "-TERM"),
        ("second", By::Environment, "-INT"),
    ] {
        let program = Program::start(&settings(&media, data_dir, "None"), &by).scanned();
        let mut answer = Vec::new();
        program.request(&link).read_to_end(&mut answer).unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 200 OK\r\n"));
        assert!(answer.ends_with(&content));
        let mut page = String::new();
        let mut asked = program.request("/api/folders?path=Media");
        asked.read_to_string(&mut page).unwrap();
        assert!(page.contains(r#""name":"Alien (1979)""#), "{page}");
        let took = program.stop(signal);
        assert!(took < Duration::from_secs(2), "stopping took {took:?}");
    }
}

#[test]
fn a_paused_player_does_not_hold_up_a_stop() {
    let media = Media::new();
    media.add(FILM, pattern(64 * 1024 * 1024));
    let program = Program::start(&settings(&media, "data", "None"), &By::Flag).scanned();
    let mut paused = program.request(&link_path(FILM));
    paused.read_exact(&mut [0; 1000]).unwrap();
    let took = program.stop("-TERM");
    assert!(took < Duration::from_secs(6), "stopping took {took:?}");
}

#[test]
fn a_public_address_without_https_is_warned_about_once() {
    let media = Media::new();
    let file = settings(&media, "data", "None");
    let warnings = || {
        let program = Program::start(&file, &By::Flag);
        program.start_log.matches("unencrypted").count()
    };
    assert_eq!(warnings(), 0);
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("https://", "http://")).unwrap();
    assert_eq!(warnings(), 1);
}

/// Every link begins with it, so players lose the places where films stopped.
#[test]
fn another_public_address_is_warned_about_once() {
    let media = Media::new();
    let file = settings(&media, "data", "None");
    let warnings = || {
        let program = Program::start(&file, &By::Flag);
        let count = program.start_log.matches("lose the places").count();
        program.stop("-TERM");
        count
    };
    assert_eq!((warnings(), warnings()), (0, 0));
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("media.example", "films.example")).unwrap();
    assert_eq!((warnings(), warnings()), (1, 0));
}

/// As a crash of the machine may leave it. Without a word nobody would know why players begin anew.
#[test]
fn an_emptied_file_of_links_is_warned_about_with_what_is_lost() {
    let media = Media::new();
    let file = settings(&media, "data", "None");
    let warnings = || {
        let program = Program::start(&file, &By::Flag);
        let lines = program.start_log.lines();
        let about = lines.filter(|line| line.contains("WARN") && line.contains("links.sqlite"));
        let about: Vec<_> = about.map(str::to_owned).collect();
        program.stop("-TERM");
        about
    };
    assert_eq!(warnings(), Vec::<String>::new(), "at the first start");
    media.add("data/links.sqlite", "");
    let said = warnings();
    assert!(
        said.len() == 1 && said[0].contains("renamed or moved") && said[0].contains("backup"),
        "{said:?}"
    );
    assert_eq!(warnings(), Vec::<String>::new());
}

#[tokio::test]
async fn a_plain_request_to_the_https_port_gets_no_film() {
    let media = Media::new();
    media.add(FILM, "the film");
    let certificate = Certificate::new();
    let tls = format!(
        "Some((certificate: {:?}, key: {:?}))",
        media.add("cert.pem", &certificate.pem),
        media.add("key.pem", &certificate.key),
    );
    let program = Program::start(&settings(&media, "data", &tls), &By::Flag).scanned();

    let mut answer = Vec::new();
    // The server may also just cut the connection, which is an error here.
    let _ = program.request(&link_path(FILM)).read_to_end(&mut answer);
    let answer = String::from_utf8_lossy(&answer);
    assert!(
        !answer.contains("the film") && !answer.contains("HTTP/"),
        "{answer}"
    );

    let server = Server {
        address: program.address.parse().unwrap(),
    };
    let mut connection = handshake(certificate.connect(&server).await.unwrap()).await;
    let response = send(&mut connection, Method::GET, &link_path(FILM), &[]).await;
    assert_eq!(collect(response).await.body, b"the film");
}

/// People read it in a container's log.
#[test]
fn a_start_that_cannot_work_ends_with_the_reason_in_one_line() {
    let run = |arguments: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_media-browser-server"))
            .args(arguments)
            .env_remove("MEDIA_BROWSER_SETTINGS")
            .output()
            .unwrap();
        assert!(!output.status.success(), "{arguments:?} started");
        let said = String::from_utf8(output.stderr).unwrap();
        assert_eq!(said.lines().count(), 1, "{said}");
        said
    };
    assert!(run(&[]).contains("--settings"));
    assert!(run(&["--settings"]).contains("--settings"));
    assert!(run(&["--setings", "a.ron"]).contains("--setings"));
    assert!(run(&["--settings", "missing.ron"]).contains("missing.ron"));

    let media = Media::new();
    let file = settings(&media, "data", "None");
    let right = std::fs::read_to_string(&file).unwrap();
    for (from, to, words) in [
        ("listen:", "lissten:", &["lissten", "listen"][..]),
        ("scan_interval_minutes: 15,", "", &["scan_interval_minutes"]),
        (
            "minutes: 15",
            "minutes: \"15\"",
            &["scan_interval_minutes", "integer"],
        ),
        (
            "minutes: 15",
            "minutes: 0",
            &["scan_interval_minutes", "at least 1"],
        ),
        (
            "127.0.0.1:0",
            "localhost",
            &["listen", "\"localhost\"", "0.0.0.0:8080"],
        ),
        (
            "https://media",
            "media",
            &["public_url", "\"media.example\"", "https://"],
        ),
        ("name: \"Media\", ", "", &["roots", "name"]),
        ("\"Unplugged\"", "\"Media\"", &["roots", "\"Media\""]),
        (
            "tls: None",
            "language: \"German\"",
            &["language", "\"en\"", "\"German\""],
        ),
    ] {
        std::fs::write(&file, right.replacen(from, to, 1)).unwrap();
        let said = run(&["--settings", file.to_str().unwrap()]);
        for word in words {
            assert!(said.contains(word), "{word} isn't in: {said}");
        }
    }
}
