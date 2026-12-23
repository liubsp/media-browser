//! When a root is scanned: at the start and regularly, when something in it changes, and when someone asks.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::{sleep_until, timeout};

use super::scan::Scanner;

/// A root that is gone is looked for this often, if the regular scans are rarer.
const LOOK_FOR_GONE: Duration = Duration::from_secs(60);

/// The least time between two looks for films that requests didn't find.
const BETWEEN_LOOKS: Duration = Duration::from_secs(3);

/// The scans of one root, by number.
pub struct Scans {
    /// The last one someone asked for.
    asked: watch::Sender<u64>,
    begun: AtomicU64,
    /// The last one that is done, and how long it took.
    done: watch::Sender<(u64, Duration)>,
    look: Mutex<Look>,
}

/// The last scan that was made for a request.
#[derive(Default)]
struct Look {
    number: u64,
    asked: Option<Instant>,
}

impl Default for Scans {
    fn default() -> Self {
        Self {
            asked: watch::channel(0).0,
            begun: AtomicU64::new(0),
            done: watch::channel((0, Duration::ZERO)).0,
            look: Mutex::default(),
        }
    }
}

impl Scans {
    /// Asks for a scan that begins from now on, and returns its number.
    pub fn ask(&self) -> u64 {
        let next = self.begun.load(Ordering::SeqCst) + 1;
        self.asked.send_if_modified(|asked| {
            let is_later = next > *asked;
            *asked = next.max(*asked);
            is_later
        });
        next
    }

    pub fn asked(&self) -> u64 {
        *self.asked.borrow()
    }

    pub fn is_done(&self, number: u64) -> bool {
        self.done.borrow().0 >= number
    }

    pub async fn wait_for(&self, number: u64) {
        let mut done = self.done.subscribe();
        let _ = done.wait_for(|(last, _)| *last >= number).await;
    }

    /// Waits for a scan that serves everyone who looks for a film now.
    pub async fn look(&self) {
        loop {
            let pause = {
                let mut look = self.look.lock().unwrap_or_else(PoisonError::into_inner);
                let took = self.done.borrow().1;
                let next = look.asked.map(|asked| asked + BETWEEN_LOOKS.max(4 * took));
                let next = next.filter(|next| *next > Instant::now());
                if !self.is_done(look.number) {
                    Err(look.number)
                } else if let Some(next) = next {
                    Ok(next)
                } else {
                    *look = Look {
                        number: self.ask(),
                        asked: Some(Instant::now()),
                    };
                    Err(look.number)
                }
            };
            match pause {
                Ok(next) => sleep_until(next.into()).await,
                Err(number) => return self.wait_for(number).await,
            }
        }
    }
}

/// Lets go whoever waits, when a root isn't scanned any more.
struct End(Arc<super::Inner>, usize);

impl Drop for End {
    fn drop(&mut self) {
        self.0.scans[self.1]
            .done
            .send_replace((u64::MAX, Duration::ZERO));
    }
}

pub async fn keep_scanning(mut scanner: Scanner, interval: Duration) {
    let end = End(Arc::clone(&scanner.inner), scanner.index);
    let scans = &end.0.scans[end.1];
    let mut asked = scans.asked.subscribe();
    loop {
        let number = scans.begun.fetch_add(1, Ordering::SeqCst) + 1;
        let started = Instant::now();
        let Some(back) = on_disk(scanner, Scanner::scan).await else {
            return;
        };
        scanner = back;
        let took = started.elapsed();
        scans.done.send_replace((number, took));

        let is_available = scanner.inner.read().roots[scanner.index].available;
        let pause = if is_available {
            interval
        } else {
            interval.min(LOOK_FOR_GONE)
        };
        let mut next_scan = Instant::now() + pause;
        // A slow disk that changes all the time isn't scanned all the time.
        let gather = scanner.options.gather.max(4 * took);
        while Instant::now() < next_scan {
            let next_look = scanner.next_look().unwrap_or(next_scan);
            tokio::select! {
                () = sleep_until(next_scan.into()) => {}
                () = sleep_until(next_look.into()), if next_look < next_scan => {
                    let Some(back) = on_disk(scanner, Scanner::look_again).await else {
                        return;
                    };
                    scanner = back;
                    if !scanner.inner.read().roots[scanner.index].available {
                        // The disk hung, and answers again.
                        break;
                    }
                }
                () = scanner.changed.notified() => {
                    next_scan = next_scan.min(Instant::now() + gather);
                }
                () = async { drop(asked.wait_for(|asked| *asked > number).await) } => break,
            }
        }
    }
}

/// Does what waits for the disk on a thread where it holds up nobody. If the disk stops answering, the root counts as
/// gone until it goes on.
async fn on_disk(mut scanner: Scanner, work: fn(&mut Scanner)) -> Option<Scanner> {
    let (inner, index) = (Arc::clone(&scanner.inner), scanner.index);
    let (stall, progress) = (scanner.options.stall, Arc::clone(&scanner.progress));
    let mut last = progress.load(Ordering::Relaxed);
    let mut running = spawn_blocking(move || {
        work(&mut scanner);
        scanner
    });
    loop {
        match timeout(stall, &mut running).await {
            Ok(Ok(scanner)) => return Some(scanner),
            Ok(Err(died)) => {
                tracing::error!("a root isn't scanned any more until the next start: {died}");
                return None;
            }
            Err(_) => {
                let now = progress.load(Ordering::Relaxed);
                if now == last {
                    inner.root_gone(index, "it doesn't answer");
                }
                last = now;
            }
        }
    }
}
