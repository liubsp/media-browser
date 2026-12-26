//! How much of a video ffmpeg and ffprobe may read. What they are asked for lies in a few MB of a film, but of a damaged
//! or half-arrived one, and of one without an index, they would read all: many GB, over the network from a share.

use std::time::Duration;

use tokio::time::sleep;

/// More than that is too much at a time. It leaves room for a sound film in thousands of fragments without an index,
/// through all of which the way leads.
pub const MOST: u64 = 400_000_000;

const LOOK_EVERY: Duration = Duration::from_millis(50);

/// Waits until the process `id` has read too much, which may never be.
pub async fn too_much(id: Option<u32>) {
    let told_in = id.map(|id| format!("/proc/{id}/io"));
    loop {
        sleep(LOOK_EVERY).await;
        // shortcut: only Linux tells it this way, and the released programs run there. Elsewhere only time is limited.
        let told = told_in
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok());
        let read = told.as_deref().and_then(read_by);
        if read.is_some_and(|read| read > MOST) {
            return;
        }
    }
}

fn read_by(told: &str) -> Option<u64> {
    let mut lines = told.lines();
    lines.find_map(|line| line.strip_prefix("rchar: ")?.parse().ok())
}
