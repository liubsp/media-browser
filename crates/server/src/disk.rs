//! Work that waits for a disk. Each root has a few threads of its own for it: when its disk hangs, as a network share
//! does whose server is gone, that holds up neither other roots nor anything else.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use tokio::sync::{Semaphore, oneshot};

/// Clones share the threads.
#[derive(Clone)]
pub struct Disk {
    free: Arc<Semaphore>,
    before: Arc<dyn Fn(&Path) + Send + Sync>,
}

impl Disk {
    /// `before` is called before any work, on its thread, with the path the work is for.
    pub fn new(threads: usize, before: Arc<dyn Fn(&Path) + Send + Sync>) -> Self {
        Self {
            free: Arc::new(Semaphore::new(threads)),
            before,
        }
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
