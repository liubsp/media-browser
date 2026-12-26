//! When a root is scanned: at the start and regularly, when something in it changes, and when someone asks.

use std::convert::Infallible;
use std::io;
use std::pin::pin;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio::time::{sleep, sleep_until, timeout};

use super::scan::Scanner;
use super::{Inner, Options};
use crate::disk::Disk;
use crate::settings::Root;

/// A root that is gone is looked for this often, if the regular scans are rarer.
const LOOK_FOR_GONE: Duration = Duration::from_secs(60);

/// The least time between two looks for videos that requests didn't find.
const BETWEEN_LOOKS: Duration = Duration::from_secs(3);

/// A disk isn't scanned again unasked before it had this many times as long a rest.
const REST: u32 = 10;

/// The same for a scan because something changed, because a video isn't where it was, or because a page is open.
const SHORT_REST: u32 = 4;

/// The scans of one root, by number.
pub struct Scans {
    /// The last one someone asked for.
    asked: watch::Sender<u64>,
    begun: Mutex<Begun>,
    done: watch::Sender<Done>,
    look: Mutex<Look>,
    /// Whether a scan waits for the disk and hears nothing.
    silent: watch::Sender<bool>,
}

/// The last scan that began.
#[derive(Default)]
struct Begun {
    number: u64,
    at: Option<Instant>,
}

#[derive(Clone, Copy, Default)]
struct Done {
    /// The last scan that is done.
    number: u64,
    at: Option<Instant>,
    /// Without the time in which the disk was silent.
    took: Duration,
    /// The last one whose new files were all looked at a second time. Those that changed again don't count.
    settled: u64,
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
            begun: Mutex::default(),
            done: watch::channel(Done::default()).0,
            look: Mutex::default(),
            silent: watch::channel(false).0,
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Scans {
    /// Asks for a scan that begins from now on, and returns its number. All who ask before it begins share it.
    pub fn ask(&self) -> u64 {
        let next = lock(&self.begun).number + 1;
        self.asked.send_if_modified(|asked| {
            let is_later = next > *asked;
            *asked = next.max(*asked);
            is_later
        });
        next
    }

    /// Asks for a scan unless one runs, began less than `rest` ago, or ended so lately that a slow disk had no rest yet.
    pub fn ask_if_rested(&self, rest: Duration) {
        let is_rested = {
            let begun = lock(&self.begun);
            let done = *self.done.borrow();
            let is_past = |at: Option<Instant>, rest| at.is_none_or(|at| at.elapsed() >= rest);
            done.number >= begun.number
                && is_past(begun.at, rest)
                && is_past(done.at, SHORT_REST * done.took)
        };
        if is_rested {
            self.ask();
        }
    }

    pub fn asked(&self) -> u64 {
        *self.asked.borrow()
    }

    pub fn is_done(&self, number: u64) -> bool {
        self.done.borrow().number >= number
    }

    pub async fn wait_for(&self, number: u64) {
        let mut done = self.done.subscribe();
        let _ = done.wait_for(|done| done.number >= number).await;
    }

    /// As `wait_for`, but `false` once the disk is silent.
    pub async fn answers(&self, number: u64) -> bool {
        self.reaches(|done| done.number >= number).await
    }

    /// Waits until the scan is done and its new files were looked at a second time; `false` once the disk is silent.
    pub async fn settles(&self, number: u64) -> bool {
        self.reaches(|done| done.settled >= number).await
    }

    async fn reaches(&self, is_reached: impl Fn(&Done) -> bool) -> bool {
        let (mut done, mut silent) = (self.done.subscribe(), self.silent.subscribe());
        tokio::select! {
            biased;
            _ = done.wait_for(is_reached) => true,
            _ = silent.wait_for(|silent| *silent) => false,
        }
    }

    /// Waits for a scan that serves everyone who looks for a video now.
    pub async fn look(&self) {
        loop {
            let pause = {
                let mut look = lock(&self.look);
                let took = self.done.borrow().took;
                let next = look
                    .asked
                    .map(|asked| asked + BETWEEN_LOOKS.max(SHORT_REST * took));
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
struct End(Arc<Inner>, usize);

impl Drop for End {
    fn drop(&mut self) {
        self.0.scans[self.1].done.send_replace(Done {
            number: u64::MAX,
            at: None,
            took: Duration::ZERO,
            settled: u64::MAX,
        });
    }
}

/// Scans whose new files have to be looked at again, and when the last of them will have been.
#[derive(Default)]
struct Open(Vec<(u64, Option<Instant>)>);

impl Open {
    fn next(&self) -> Option<Instant> {
        self.0.iter().filter_map(|(_, due)| *due).min()
    }

    /// The last scan that is settled once the disk was looked at from `began` on. Later scans saw what earlier ones
    /// did.
    fn settled(&mut self, began: Instant) -> Option<u64> {
        let over = self.0.iter();
        let over = over.filter(|(_, due)| due.is_none_or(|due| due <= began));
        let last = over.map(|(number, _)| *number).max()?;
        self.0.retain(|(number, _)| *number > last);
        Some(last)
    }
}

/// Scans a root until the library is closed. A scan that dies, or for which the system has no thread, takes its scanner
/// along: another one begins anew after a while, and until then the disk counts as silent. Once the catalogue is broken,
/// no root is scanned any more.
pub async fn keep_scanning(
    inner: Arc<Inner>,
    options: Arc<Options>,
    index: usize,
    root: Root,
    interval: Duration,
) {
    let _end = End(Arc::clone(&inner), index);
    let silent = &inner.scans[index].silent;
    loop {
        let pause = options.minute;
        let scanner = Scanner::new(
            Arc::clone(&inner),
            Arc::clone(&options),
            index,
            root.clone(),
        );
        let Err(died) = scan_on(scanner, interval).await;
        if inner.is_broken() {
            return;
        }
        tracing::error!(
            "the root {:?} can't be scanned, which is tried again in {pause:?}: {died}",
            root.name
        );
        silent.send_replace(true);
        sleep(pause).await;
        silent.send_replace(false);
    }
}

async fn scan_on(mut scanner: Scanner, interval: Duration) -> io::Result<Infallible> {
    let inner = Arc::clone(&scanner.inner);
    let scans = &inner.scans[scanner.index];
    let mut asked = scans.asked.subscribe();
    let mut open = Open::default();
    // Of its own, so that no stream holds up a scan.
    let disk = Disk::new(1, Arc::new(|_| {}));
    loop {
        let started = Instant::now();
        let number = {
            let mut begun = lock(&scans.begun);
            *begun = Begun {
                number: begun.number + 1,
                at: Some(started),
            };
            begun.number
        };
        let took;
        (scanner, took) = on_disk(&disk, scanner, Scanner::scan).await?;
        open.0.push((number, scanner.last_look()));
        let settled = open.settled(started);
        scans.done.send_modify(|done| {
            (done.number, done.at, done.took) = (number, Some(Instant::now()), took);
            done.settled = settled.unwrap_or(done.settled);
        });

        let is_available = scanner.inner.read().roots[scanner.index].available;
        let pause = if is_available {
            interval.max(REST * took)
        } else {
            interval.min(LOOK_FOR_GONE)
        };
        let mut next_scan = Instant::now() + pause;
        // A slow disk that changes all the time isn't scanned all the time.
        let gather = scanner.options.gather.max(SHORT_REST * took);
        while Instant::now() < next_scan {
            let next_look = open.next().unwrap_or(next_scan).min(scanner.next_look());
            tokio::select! {
                () = sleep_until(next_scan.into()) => {}
                () = sleep_until(next_look.into()), if next_look < next_scan => {
                    let began = Instant::now();
                    let is_available = |scanner: &Scanner| {
                        scanner.inner.read().roots[scanner.index].available
                    };
                    let was_available = is_available(&scanner);
                    (scanner, _) = on_disk(&disk, scanner, Scanner::look_again).await?;
                    if let Some(settled) = open.settled(began) {
                        scans.done.send_modify(|done| done.settled = settled);
                    }
                    if was_available && !is_available(&scanner) {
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

/// Does what waits for the disk where it holds up nobody. If the disk stops answering, the root counts as gone until it
/// goes on. Returns for how long it answered, too: a disk that was off for a night isn't a slow one.
async fn on_disk(
    disk: &Disk,
    mut scanner: Scanner,
    work: fn(&mut Scanner),
) -> io::Result<(Scanner, Duration)> {
    let (inner, index) = (Arc::clone(&scanner.inner), scanner.index);
    let silent = &inner.scans[index].silent;
    let (stall, progress) = (scanner.options.stall, Arc::clone(&scanner.progress));
    let mut last = progress.load(Ordering::Relaxed);
    let mut heard = Instant::now();
    let (mut checked, mut answered) = (heard, Duration::ZERO);
    let root = scanner.root.path.clone();
    let mut running = pin!(disk.run(root, move || {
        work(&mut scanner);
        scanner
    }));
    let done = loop {
        // Who waits for an answer is told of a silent disk long before it counts as gone.
        match timeout(stall / 10, &mut running).await {
            Ok(done) => break done,
            Err(_) => {
                let now = progress.load(Ordering::Relaxed);
                let is_silent = now == last;
                if !is_silent {
                    answered += checked.elapsed();
                    (last, heard) = (now, Instant::now());
                }
                checked = Instant::now();
                silent.send_if_modified(|was| std::mem::replace(was, is_silent) != is_silent);
                if heard.elapsed() >= stall {
                    inner.root_gone(index, "it doesn't answer");
                }
            }
        }
    };
    answered += checked.elapsed();
    silent.send_if_modified(|was| std::mem::replace(was, false));
    if inner.is_broken() {
        return Err(io::Error::other("nothing it saw could be noted"));
    }
    Ok((done?, answered))
}
