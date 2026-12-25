//! Technical data of a video, read by ffprobe.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::sync::watch;
use tokio::time::timeout;

use super::catalogue::{Item, Version};
use super::{Inner, Options, scan};
use crate::disk::Disk;
use crate::link::MediaId;

/// How many videos are read at once.
pub const AT_ONCE: usize = 2;

/// How often a video is tried that ffprobe didn't finish reading, once after each scan.
const TRIES: u32 = 3;

/// How long a disk may take to hand over a file's first byte, which includes spinning up.
const DISK_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Technical {
    pub duration: Option<Duration>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Pictures a second, the average where it varies.
    pub frame_rate: Option<f64>,
    pub hdr: Option<Hdr>,
    /// As ffmpeg names it, such as `hevc`.
    pub video_codec: Option<String>,
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
    /// The title written in the file, which is often a release's name or an advertisement.
    pub title: Option<String>,
    pub has_cover: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Hdr {
    Hdr10,
    Hdr10Plus,
    DolbyVision,
    Hlg,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub codec: Option<String>,
    /// As written in the file, mostly three letters such as `ger`.
    pub language: Option<String>,
    pub title: Option<String>,
    /// Of an audio track.
    pub channels: Option<u32>,
}

/// Which videos the probing leaves alone for now, and why.
#[derive(Default)]
pub struct Queue(Mutex<Held>);

#[derive(Default)]
struct Held {
    running: HashSet<MediaId>,
    /// These versions couldn't be opened, or changed meanwhile. The next scan clears this.
    skipped: HashMap<MediaId, Version>,
    /// How often ffprobe didn't finish reading these versions.
    unfinished: HashMap<MediaId, (Version, u32)>,
    /// Roots whose disk stopped answering. The next scan clears this too.
    paused: HashSet<usize>,
    /// What was logged already, by root.
    reported: HashSet<(usize, ErrorKind)>,
    no_ffprobe: bool,
}

impl Queue {
    /// Every finished scan gives the files held back another chance.
    pub fn scanned(&self, root: usize) {
        let mut held = self.held();
        held.skipped.clear();
        held.paused.remove(&root);
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The newest video that wasn't read yet. It counts as running from here.
    fn next(&self, inner: &Inner) -> Option<Arc<Item>> {
        let mut held = self.held();
        let next = {
            let catalogue = inner.read();
            let waiting = catalogue.items.values().filter(|item| {
                !item.probed
                    && item.available
                    && !held.paused.contains(&item.root_index)
                    && !held.running.contains(&item.id)
                    && held.skipped.get(&item.id) != Some(&item.version)
            });
            waiting.max_by_key(|item| (item.added, item.id)).cloned()
        }?;
        held.running.insert(next.id);
        Some(next)
    }
}

enum Outcome {
    Read(Technical),
    /// The file is at fault: it isn't tried again until it changes.
    Unreadable(String),
    /// ffprobe took too long or was killed, which may be the disk's or the machine's fault.
    Unfinished(String),
    /// The file couldn't be opened, or is another by now.
    NotNow(io::Error),
    /// The disk is at fault.
    NoAnswer,
    NoFfprobe(io::Error),
}

/// Reads one video after the other. `work` tells when there may be more of them.
pub async fn keep_probing(inner: Arc<Inner>, options: Arc<Options>, mut work: watch::Receiver<()>) {
    loop {
        work.borrow_and_update();
        while let Some(item) = inner.probes.next(&inner) {
            let outcome = probe(&options, &inner.disks[item.root_index], &item).await;
            settle(&inner, &item, outcome);
        }
        if work.changed().await.is_err() {
            return;
        }
    }
}

fn settle(inner: &Inner, item: &Item, outcome: Outcome) {
    match outcome {
        Outcome::Read(technical) => inner.probed(item, Some(technical)),
        Outcome::Unreadable(reason) => {
            tracing::warn!("ffprobe can't read {}: {reason}", item.path.display());
            inner.probed(item, None);
        }
        Outcome::Unfinished(reason) => {
            let is_last = {
                let mut held = inner.probes.held();
                let tries = held.unfinished.entry(item.id).or_insert((item.version, 0));
                if tries.0 != item.version {
                    *tries = (item.version, 0);
                }
                tries.1 += 1;
                let is_last = tries.1 >= TRIES;
                if is_last {
                    held.unfinished.remove(&item.id);
                } else {
                    held.skipped.insert(item.id, item.version);
                }
                is_last
            };
            if is_last {
                let path = item.path.display();
                tracing::warn!("ffprobe didn't finish reading {path} in {TRIES} tries: {reason}");
                inner.probed(item, None);
            }
        }
        Outcome::NotNow(error) => {
            let mut held = inner.probes.held();
            held.skipped.insert(item.id, item.version);
            // One that vanished or changed is the next scan's business.
            let expected = matches!(error.kind(), ErrorKind::NotFound | ErrorKind::Other);
            if !expected && held.reported.insert((item.root_index, error.kind())) {
                let path = item.path.display();
                tracing::warn!("cannot open {path}, and maybe others: {error}");
            }
        }
        Outcome::NoAnswer => {
            tracing::warn!("the root {:?} doesn't answer", item.root);
            inner.probes.held().paused.insert(item.root_index);
        }
        Outcome::NoFfprobe(error) => {
            let mut held = inner.probes.held();
            held.paused.insert(item.root_index);
            if !std::mem::replace(&mut held.no_ffprobe, true) {
                tracing::error!(
                    "cannot run ffprobe, so videos show no duration, resolution or languages: {error}. \
                     Install ffmpeg, which brings it, where the server's PATH finds it"
                );
            }
        }
    }
    inner.probes.held().running.remove(&item.id);
}

async fn probe(options: &Options, disk: &Disk, item: &Item) -> Outcome {
    if let Some(outcome) = trouble(disk, item).await {
        return outcome;
    }
    let read = timeout(options.probe_limit, read(&options.ffprobe, &item.path)).await;
    let failed = match read {
        Ok(Ok(technical)) => return Outcome::Read(technical),
        Ok(Err(Failure::NotStarted(error))) => return Outcome::NoFfprobe(error),
        Ok(Err(Failure::Failed(reason))) => Outcome::Unreadable(reason),
        Ok(Err(Failure::Killed(status))) => Outcome::Unfinished(status.to_string()),
        Err(_) => Outcome::Unfinished(format!("no result within {:?}", options.probe_limit)),
    };
    // It may be the disk that failed, and then this video is fine.
    trouble(disk, item).await.unwrap_or(failed)
}

/// Why the file can't be judged now: it can't be opened, is another version, or its disk hangs.
async fn trouble(disk: &Disk, item: &Item) -> Option<Outcome> {
    let (path, version) = (item.path.clone(), item.version);
    let looked = disk.run(path.clone(), move || {
        let mut file = File::open(path)?;
        if scan::version(&file.metadata()?) != version {
            return Err(io::Error::other("it changed since the last scan"));
        }
        file.read(&mut [0])
    });
    match timeout(DISK_LIMIT, looked).await {
        Ok(Ok(Ok(_))) => None,
        Ok(Ok(Err(error))) => Some(Outcome::NotNow(error)),
        Ok(Err(died)) => Some(Outcome::NotNow(died)),
        Err(_) => Some(Outcome::NoAnswer),
    }
}

enum Failure {
    NotStarted(io::Error),
    Failed(String),
    Killed(ExitStatus),
}

/// Ends ffprobe when it is dropped before it is done.
async fn read(ffprobe: &Path, file: &Path) -> Result<Technical, Failure> {
    let whole = ["-show_format", "-show_streams"];
    let output: Output = run(ffprobe, &whole, file).await?;
    let (mut technical, is_pq) = technical(output);
    if is_pq && technical.hdr == Some(Hdr::Hdr10) {
        // HDR10+ shows only in the pictures.
        let first_picture = [
            "-select_streams",
            "v:0",
            "-read_intervals",
            "%+#1",
            "-show_frames",
            "-show_entries",
            "frame=side_data_list",
        ];
        let frames = run::<Frames>(ffprobe, &first_picture, file).await;
        let mut data = frames.into_iter().flat_map(|f| f.frames);
        if data.any(|frame| has(&frame.side_data_list, "SMPTE2094-40")) {
            technical.hdr = Some(Hdr::Hdr10Plus);
        }
    }
    Ok(technical)
}

async fn run<T: for<'de> Deserialize<'de>>(
    ffprobe: &Path,
    show: &[&str],
    file: &Path,
) -> Result<T, Failure> {
    // Says that it is a file, whatever its name looks like. ffmpeg lets files name other files only, never an address.
    let mut input = std::ffi::OsString::from("file:");
    input.push(file);
    let output = Command::new(ffprobe)
        .args(["-v", "error", "-print_format", "json"])
        .args(show)
        .arg("-i")
        .arg(input)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(Failure::NotStarted)?
        .wait_with_output()
        .await
        .map_err(|error| Failure::Failed(error.to_string()))?;
    if output.status.code().is_none() {
        return Err(Failure::Killed(output.status));
    }
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr);
        let reason = said.lines().last().unwrap_or("it gave no reason");
        return Err(Failure::Failed(reason.to_owned()));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| Failure::Failed(error.to_string()))
}

#[derive(Deserialize)]
struct Output {
    #[serde(default)]
    streams: Vec<Stream>,
    #[serde(default)]
    format: Format,
}

#[derive(Default, Deserialize)]
struct Format {
    duration: Option<String>,
    #[serde(default)]
    tags: Tags,
}

#[derive(Deserialize)]
struct Stream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    channels: Option<u32>,
    color_transfer: Option<String>,
    #[serde(default)]
    disposition: HashMap<String, u8>,
    #[serde(default)]
    tags: Tags,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Deserialize)]
struct SideData {
    #[serde(default)]
    side_data_type: String,
}

#[derive(Deserialize)]
struct Frames {
    #[serde(default)]
    frames: Vec<Frame>,
}

#[derive(Deserialize)]
struct Frame {
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Default, Deserialize)]
struct Tags(HashMap<String, String>);

impl Tags {
    /// Containers differ in how they write a tag's name.
    fn get(&self, name: &str) -> Option<String> {
        let found = self
            .0
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name));
        let value = found?.1.trim();
        (!value.is_empty()).then(|| value.to_owned())
    }
}

fn has(data: &[SideData], kind: &str) -> bool {
    data.iter().any(|data| data.side_data_type.contains(kind))
}

/// The technical data, and whether the picture uses the brightness scale of HDR10.
fn technical(output: Output) -> (Technical, bool) {
    let mut found = Technical {
        duration: output
            .format
            .duration
            .and_then(|seconds| Duration::try_from_secs_f64(seconds.parse().ok()?).ok()),
        title: output.format.tags.get("title"),
        ..Technical::default()
    };
    let mut is_pq = false;
    for stream in output.streams {
        match stream.codec_type.as_deref() {
            Some("video") if stream.disposition.get("attached_pic") == Some(&1) => {
                found.has_cover = true;
            }
            Some("video") if found.video_codec.is_none() => {
                let transfer = stream.color_transfer.as_deref();
                is_pq = transfer == Some("smpte2084");
                found.hdr = if has(&stream.side_data_list, "DOVI") {
                    Some(Hdr::DolbyVision)
                } else if is_pq {
                    Some(Hdr::Hdr10)
                } else {
                    (transfer == Some("arib-std-b67")).then_some(Hdr::Hlg)
                };
                (found.width, found.height) = (stream.width, stream.height);
                let rates = [&stream.avg_frame_rate, &stream.r_frame_rate];
                found.frame_rate = rates.into_iter().flatten().find_map(|rate| ratio(rate));
                found.video_codec = stream.codec_name;
            }
            Some("audio") => found.audio.push(track(stream)),
            Some("subtitle") => found.subtitles.push(track(stream)),
            _ => {}
        }
    }
    (found, is_pq)
}

/// Of a fraction such as `24000/1001`. ffprobe writes `0/0` for what it can't tell.
fn ratio(text: &str) -> Option<f64> {
    let (above, below) = text.split_once('/')?;
    let ratio = above.parse::<f64>().ok()? / below.parse::<f64>().ok()?;
    (ratio.is_finite() && ratio > 0.0).then_some(ratio)
}

fn track(stream: Stream) -> Track {
    Track {
        language: stream.tags.get("language").filter(|l| l != "und"),
        title: stream.tags.get("title"),
        codec: stream.codec_name,
        channels: stream.channels,
    }
}
