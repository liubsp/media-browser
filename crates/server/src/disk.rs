//! Work that waits for a disk. Each root has a few threads of its own for it: when its disk hangs, as a network share
//! does whose server is gone, that holds up neither other roots nor anything else.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, oneshot};

/// A player that asked for nothing in this time is paused, or has all it needs for a while.
const STREAMING: Duration = Duration::from_secs(30);

/// Clones share the threads.
#[derive(Clone)]
pub struct Disk {
    free: Arc<Semaphore>,
    /// When a stream last read from it.
    streamed: Arc<Mutex<Option<Instant>>>,
    before: Arc<dyn Fn(&Path) + Send + Sync>,
}

impl Disk {
    /// `before` is called before any work, on its thread, with the path the work is for.
    pub fn new(threads: usize, before: Arc<dyn Fn(&Path) + Send + Sync>) -> Self {
        Self {
            free: Arc::new(Semaphore::new(threads)),
            streamed: Arc::default(),
            before,
        }
    }

    /// A stream reads from it now.
    pub fn stream(&self) {
        *self.streamed.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }

    pub fn is_streaming(&self) -> bool {
        let last = *self.streamed.lock().unwrap_or_else(PoisonError::into_inner);
        last.is_some_and(|last| last.elapsed() < STREAMING)
    }

    /// Dropping this before a thread is free drops the work too. Once begun, it goes on by itself.
    pub async fn run<T: Send + 'static>(
        &self,
        path: PathBuf,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> io::Result<T> {
        let taken = Arc::clone(&self.free).acquire_owned().await;
        let taken = taken.map_err(io::Error::other)?;
        let before = Arc::clone(&self.before);
        let (done, result) = oneshot::channel();
        // Not one of the runtime's: those are shared by everything, and it waits for them when it stops.
        thread::Builder::new()
            .name("disk".to_owned())
            .spawn(move || {
                before(&path);
                let result = work();
                drop(taken);
                let _ = done.send(result);
            })?;
        result
            .await
            .map_err(|_| io::Error::other("the work on the disk died"))
    }
}
