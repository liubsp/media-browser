//! A part of a file as a response body.

use std::fs::{File, Metadata};
use std::io;
use std::ops::Range;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use bytes::Bytes;
use http_body::{Body, Frame, SizeHint};
use tokio::task::JoinSet;

use crate::disk::Disk;

const CHUNK: u64 = 1024 * 1024;

pub struct Source {
    pub file: File,
    /// What the client was told it gets.
    pub version: Version,
    pub path: PathBuf,
    pub disk: Disk,
}

/// Changes whenever the file's bytes do, as far as its size and time of change tell.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub len: u64,
    modified: (i64, i64),
}

impl Version {
    pub fn of(metadata: &Metadata) -> Self {
        Self {
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
        }
    }

    pub fn etag(&self) -> String {
        let (seconds, nanoseconds) = self.modified;
        format!("\"{:x}-{seconds:x}-{nanoseconds:x}\"", self.len)
    }
}

impl Source {
    /// Fails if the file is no longer the one the client was promised, so that no stream mixes the bytes of two.
    fn read(&self, start: u64, end: u64) -> io::Result<Bytes> {
        let mut chunk = vec![0; (end - start) as usize];
        let read = self.file.read_exact_at(&mut chunk, start);
        // After the read, so that a change during it counts too.
        if Version::of(&self.file.metadata()?) != self.version {
            return Err(io::Error::other("the file changed while it was streamed"));
        }
        read.map(|()| chunk.into())
    }
}

/// Reads one chunk ahead of the connection, each on a thread of the disk's. A paused player therefore holds one chunk
/// here and at most about one and a half in the connection, and no thread. Dropping the body closes the file.
pub struct FileBody {
    source: Arc<Source>,
    /// What no read has been started for yet.
    unread: Range<u64>,
    /// One at most. It begins by itself, and a read that waits for a thread ends with the body.
    reading: JoinSet<io::Result<Bytes>>,
    unsent: u64,
}

impl FileBody {
    pub fn new(source: Source, part: Range<u64>) -> Self {
        let mut body = Self {
            source: Arc::new(source),
            unsent: part.end - part.start,
            unread: part,
            reading: JoinSet::new(),
        };
        body.read_next();
        body
    }

    fn read_next(&mut self) {
        let start = self.unread.start;
        let end = self.unread.end.min(start + CHUNK);
        self.unread.start = end;
        if start < end {
            let source = Arc::clone(&self.source);
            source.disk.stream();
            self.reading.spawn(async move {
                let (disk, path) = (source.disk.clone(), source.path.clone());
                disk.run(path, move || source.read(start, end)).await?
            });
        }
    }
}

impl Body for FileBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<io::Result<Frame<Bytes>>>> {
        let Some(chunk) = ready!(self.reading.poll_join_next(context)) else {
            return Poll::Ready(None);
        };
        let chunk = chunk.unwrap_or_else(|died| Err(died.into()));
        Poll::Ready(Some(match chunk {
            Ok(chunk) => {
                self.unsent -= chunk.len() as u64;
                self.read_next();
                Ok(Frame::data(chunk))
            }
            Err(error) => {
                tracing::warn!("cannot read on in {}: {error}", self.source.path.display());
                Err(error)
            }
        }))
    }

    fn is_end_stream(&self) -> bool {
        self.unsent == 0
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.unsent)
    }
}
