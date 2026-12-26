//! A frame out of a video.

use std::io::{self, ErrorKind};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::timeout;

use super::Trouble;
use crate::library::Light;

/// Goes up when frames are to look different from now on. Those of an earlier recipe are taken again.
pub const RECIPE: u32 = 2;

/// How far into the video it is taken: behind the opening, before anything is given away.
const AT: f64 = 0.2;

/// Where it is taken instead, in seconds, if that is out of reach: without an index the way there is read as well.
const NEAR: f64 = 10.0;

/// What makes an HDR picture fit every screen, by what this ffmpeg can do.
#[derive(Clone, Copy, Debug)]
pub enum ToneMapping {
    /// Its `scale` converts the light too, since version 8.
    Scale,
    /// Its `zscale` and `tonemap` do, if it was built with them.
    Zscale,
    /// Its colours stay as they are and look pale.
    Nothing,
}

impl ToneMapping {
    pub async fn of(ffmpeg: &Path, limit: Duration) -> io::Result<Self> {
        let knows = async |filter: &str, option: &str| {
            let asked = Command::new(ffmpeg)
                .args(["-hide_banner", "-h", &format!("filter={filter}")])
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output();
            let told = timeout(limit, asked)
                .await
                .map_err(|_| io::Error::other(format!("no help within {limit:?}")))??;
            // Also of a filter it doesn't have it tells with success. Anything else, such as being killed, tells nothing.
            if !told.status.success() {
                let ended = format!("ffmpeg tells nothing of its filters: {}", told.status);
                return Err(io::Error::other(ended));
            }
            io::Result::Ok(String::from_utf8_lossy(&told.stdout).contains(option))
        };
        // One without the filter names it in its answer too.
        if knows("scale", "out_transfer").await? {
            return Ok(Self::Scale);
        }
        if knows("zscale", "transfer").await? && knows("tonemap", "desat").await? {
            return Ok(Self::Zscale);
        }
        tracing::warn!(
            "{} can't convert HDR, so frames of such films look pale: it needs version 8 or the filter zscale",
            ffmpeg.display()
        );
        Ok(Self::Nothing)
    }

    /// For pictures whose light is stored that way.
    pub fn filters(self, light: Light) -> String {
        let transfer = if light == Light::Hlg {
            "arib-std-b67"
        } else {
            "smpte2084"
        };
        // Some files tell it only outside the pictures, where the filters don't look.
        let told =
            format!(",setparams=color_primaries=bt2020:color_trc={transfer}:colorspace=bt2020nc");
        told + match self {
            Self::Scale => {
                ",scale=out_primaries=bt709:out_transfer=bt709:out_color_matrix=bt709:intent=perceptual"
            }
            Self::Zscale => {
                ",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,\
                 zscale=t=bt709:m=bt709:r=tv,format=yuv444p"
            }
            Self::Nothing => "",
        }
    }
}

/// `tones` are the filters that make an HDR picture one for every screen.
pub async fn frame(
    ffmpeg: &Path,
    file: &Path,
    duration: Duration,
    tones: &str,
    limit: Duration,
) -> Result<Vec<u8>, Trouble> {
    // Discs keep some pictures squeezed.
    let filters = format!("scale=iw*sar:ih,scale='min(1280,iw)':-2{tones},format=rgb24");
    // Else ffmpeg keeps to an even pace: it would make all pictures from the whole one to the place, and drop them.
    let any_pace = ["-fps_mode", "passthrough"];
    let after = [&["-map", "0:V:0", "-vf", &filters], &any_pace[..]].concat();
    let at = async |seconds: f64| {
        // The nearest whole picture before that place needs no other to be read.
        let before = ["-noaccurate_seek", "-ss", &format!("{seconds:.3}")];
        super::picture(ffmpeg, &before, file, &after, limit).await
    };
    let best = duration.as_secs_f64() * AT;
    match at(best).await {
        Err(Trouble::TooFar) if best > NEAR => at(NEAR).await,
        Err(Trouble::Failed(e)) if best > NEAR && e.kind() == ErrorKind::TimedOut => at(NEAR).await,
        made => made,
    }
}
