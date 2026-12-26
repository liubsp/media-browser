//! Technical data of a video, read by ffprobe.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use tokio::time::timeout;

use super::catalogue::Item;
use super::{Options, scan};
use crate::disk::Disk;
use crate::reads;

/// How long a disk may take to hand over a file's first byte, which includes spinning up.
pub const DISK_LIMIT: Duration = Duration::from_secs(30);

/// A narrower cover, such as a thumbnail or an icon, is worse than a frame.
const NARROWEST_COVER: u32 = 300;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Technical {
    pub duration: Option<Duration>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Pictures a second, the average where it varies.
    pub frame_rate: Option<f64>,
    pub hdr: Option<Hdr>,
    pub light: Light,
    /// As ffmpeg names it, such as `hevc`.
    pub video_codec: Option<String>,
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
    /// The title written in the file, which is often a release's name or an advertisement.
    pub title: Option<String>,
    /// Which of its streams is the largest cover, if any is large enough to be looked at.
    pub cover: Option<u32>,
}

impl Technical {
    /// Whether a picture taken out of it can look right.
    pub fn has_frames(&self) -> bool {
        self.light != Light::Dolby && self.duration.is_some_and(|d| !d.is_zero())
    }
}

/// How its pictures hold brightness and colour, which decides what makes them fit every screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Light {
    #[default]
    Standard,
    /// By the scale of HDR10.
    Pq,
    Hlg,
    /// In Dolby Vision's own way alone (profile 5), which ffmpeg shows in green and purple.
    Dolby,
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

pub enum Outcome {
    Read(Technical),
    /// ffprobe finds no video in it, takes too long, or was killed: by what is in the file now, or for no fault of it.
    Unreadable(String),
    /// What it is asked for isn't in what it may read of the video, and won't be before the file changes.
    TooFar,
    /// The file couldn't be opened, or is another by now.
    NotNow(io::Error),
    /// The disk is at fault.
    NoAnswer,
    NoFfprobe(io::Error),
}

/// `limit` is how long ffprobe may take.
pub async fn probe(options: &Options, disk: &Disk, item: &Item, limit: Duration) -> Outcome {
    if let Some(outcome) = trouble(disk, item, DISK_LIMIT).await {
        return outcome;
    }
    let read = timeout(limit, read(&options.ffprobe, &item.path)).await;
    let failed = match read {
        Ok(Ok(technical)) => return Outcome::Read(technical),
        Ok(Err(Failure::TooFar)) => return Outcome::TooFar,
        Ok(Err(Failure::NotStarted(error))) => return Outcome::NoFfprobe(error),
        Ok(Err(Failure::Failed(reason))) => Outcome::Unreadable(reason),
        Ok(Err(Failure::Killed(status))) => Outcome::Unreadable(status.to_string()),
        Err(_) => Outcome::Unreadable(format!("no result within {limit:?}")),
    };
    // It may be the disk that failed, and then this video is fine.
    trouble(disk, item, DISK_LIMIT).await.unwrap_or(failed)
}

/// Why the file can't be judged now: it can't be opened, is another version, or its disk says nothing for `limit`.
pub async fn trouble(disk: &Disk, item: &Item, limit: Duration) -> Option<Outcome> {
    let (path, version) = (item.path.clone(), item.version);
    let looked = disk.run(path.clone(), move || {
        let mut file = File::open(path)?;
        if scan::version(&file.metadata()?) != version {
            return Err(io::Error::other("it changed since the last scan"));
        }
        file.read(&mut [0])
    });
    match timeout(limit, looked).await {
        Ok(Ok(Ok(_))) => None,
        Ok(Ok(Err(error))) => Some(Outcome::NotNow(error)),
        Ok(Err(died)) => Some(Outcome::NotNow(died)),
        Err(_) => Some(Outcome::NoAnswer),
    }
}

enum Failure {
    NotStarted(io::Error),
    TooFar,
    Failed(String),
    Killed(ExitStatus),
}

/// Ends ffprobe when it is dropped before it is done.
async fn read(ffprobe: &Path, file: &Path) -> Result<Technical, Failure> {
    let whole = ["-show_format", "-show_streams"];
    let output: Output = run(ffprobe, &whole, file).await?;
    let (mut technical, is_pq) =
        technical(output).ok_or_else(|| Failure::Failed("there is no video in it".to_owned()))?;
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
    let child = Command::new(ffprobe)
        .args(["-v", "error", "-print_format", "json"])
        .args(show)
        .arg("-i")
        .arg(input)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(Failure::NotStarted)?;
    let reads_too_much = reads::too_much(child.id());
    let output = tokio::select! {
        output = child.wait_with_output() => output,
        () = reads_too_much => return Err(Failure::TooFar),
    };
    let output = output.map_err(|error| Failure::Failed(error.to_string()))?;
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
    index: Option<u32>,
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
    dv_profile: Option<u8>,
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

/// The technical data, and whether the picture uses the brightness scale of HDR10. `None` without a video.
fn technical(output: Output) -> Option<(Technical, bool)> {
    let mut found = Technical {
        duration: output
            .format
            .duration
            .and_then(|seconds| Duration::try_from_secs_f64(seconds.parse().ok()?).ok()),
        title: output.format.tags.get("title"),
        ..Technical::default()
    };
    let mut is_pq = false;
    let mut has_video = false;
    let mut largest = 0;
    for stream in output.streams {
        match stream.codec_type.as_deref() {
            Some("video") if stream.disposition.get("attached_pic") == Some(&1) => {
                let (width, height) = (stream.width.unwrap_or(0), stream.height.unwrap_or(0));
                let size = u64::from(width) * u64::from(height);
                if width >= NARROWEST_COVER && size > largest {
                    (largest, found.cover) = (size, stream.index);
                }
            }
            Some("video") if !has_video => {
                has_video = true;
                let transfer = stream.color_transfer.as_deref();
                is_pq = transfer == Some("smpte2084");
                let is_hlg = transfer == Some("arib-std-b67");
                let mut data = stream.side_data_list.iter();
                found.light = if data.any(|data| data.dv_profile == Some(5)) {
                    Light::Dolby
                } else if is_pq {
                    Light::Pq
                } else if is_hlg {
                    Light::Hlg
                } else {
                    Light::Standard
                };
                found.hdr = if has(&stream.side_data_list, "DOVI") {
                    Some(Hdr::DolbyVision)
                } else if is_pq {
                    Some(Hdr::Hdr10)
                } else {
                    is_hlg.then_some(Hdr::Hlg)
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
    has_video.then_some((found, is_pq))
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
