//! Clipboard pipes run independently of both the compositor and screenshot workers.
use super::clipboard::{ClipboardEvent, Item};
use smithay::reexports::calloop::channel::Sender;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub(super) const MAX_ITEM: usize = 64 * 1024 * 1024;
const MAX_RETAINED: usize = 128 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub(super) struct Budget(Arc<AtomicUsize>);
pub(super) struct Lease {
    budget: Budget,
    bytes: usize,
}
impl Budget {
    pub fn lease(&self) -> Lease {
        Lease {
            budget: self.clone(),
            bytes: 0,
        }
    }
}
impl Lease {
    pub fn grow(&mut self, bytes: usize) -> io::Result<()> {
        let mut used = self.budget.0.load(Ordering::Relaxed);
        loop {
            let next = used
                .checked_add(bytes)
                .filter(|next| *next <= MAX_RETAINED)
                .ok_or_else(|| io::Error::other("clipboard memory budget exhausted"))?;
            match self.budget.0.compare_exchange_weak(
                used,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(current) => used = current,
            }
        }
        self.bytes += bytes;
        Ok(())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.budget.0.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

pub(super) fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [-1; 2];
    // SAFETY: two writable integers; successful pipe2 creates two owned descriptors.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: each newly created descriptor is adopted exactly once.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

pub(super) struct ReadJob {
    pub generation: u64,
    pub pipes: Vec<(String, OwnedFd)>,
    pub sender: Sender<ClipboardEvent>,
}
struct WriteJob {
    fd: OwnedFd,
    item: Arc<Item>,
    mime: String,
    epoch: u64,
}
#[derive(Default)]
struct Pending {
    job: Option<ReadJob>,
    stopped: bool,
}

pub(super) struct Io {
    pending: Arc<(Mutex<Pending>, Condvar)>,
    writes: Option<mpsc::SyncSender<WriteJob>>,
    workers: Vec<JoinHandle<()>>,
    pub generation: Arc<AtomicU64>,
    pub epoch: Arc<AtomicU64>,
    pub budget: Budget,
}
impl Io {
    pub fn new() -> Self {
        let pending = Arc::new((Mutex::new(Pending::default()), Condvar::new()));
        let generation = Arc::new(AtomicU64::new(0));
        let epoch = Arc::new(AtomicU64::new(0));
        let budget = Budget::default();
        let reader = {
            let pending = pending.clone();
            let generation = generation.clone();
            let budget = budget.clone();
            std::thread::Builder::new()
                .name("lingxi-clipboard-read".into())
                .spawn(move || {
                    loop {
                        let job = {
                            let (lock, wake) = &*pending;
                            let mut state = lock.lock().unwrap();
                            while state.job.is_none() && !state.stopped {
                                state = wake.wait(state).unwrap();
                            }
                            if state.stopped {
                                break;
                            }
                            state.job.take().unwrap()
                        };
                        let result = read_item(&job, &generation, &budget);
                        if generation.load(Ordering::Acquire) == job.generation {
                            let _ = job.sender.send(ClipboardEvent::Ready {
                                generation: job.generation,
                                result,
                            });
                        }
                    }
                })
                .expect("clipboard reader")
        };
        let (writes, receiver) = mpsc::sync_channel::<WriteJob>(8);
        let writer = {
            let epoch = epoch.clone();
            std::thread::Builder::new()
                .name("lingxi-clipboard-write".into())
                .spawn(move || {
                    while let Ok(job) = receiver.recv() {
                        if let Some(bytes) = job.item.formats.get(&job.mime) {
                            let _ = write_bytes(job.fd, bytes, &epoch, job.epoch);
                        }
                    }
                })
                .expect("clipboard writer")
        };
        Self {
            pending,
            writes: Some(writes),
            workers: vec![reader, writer],
            generation,
            epoch,
            budget,
        }
    }
    pub fn read(&self, job: ReadJob) {
        // Coalesce pending copies: a slow source never queues a backlog ahead of the newest item.
        let (lock, wake) = &*self.pending;
        lock.lock().unwrap().job = Some(job);
        wake.notify_one();
    }
    pub fn write(&self, fd: OwnedFd, item: Arc<Item>, mime: String) {
        if let Some(sender) = &self.writes {
            if sender
                .try_send(WriteJob {
                    fd,
                    item,
                    mime,
                    epoch: self.epoch.load(Ordering::Acquire),
                })
                .is_err()
            {
                tracing::warn!("clipboard delivery queue is full");
            }
        }
    }
    pub fn cancel_reads(&self, generation: u64) {
        self.generation.store(generation, Ordering::Release);
        self.pending.0.lock().unwrap().job = None;
    }
    pub fn cancel_writes(&self) {
        self.epoch.fetch_add(1, Ordering::AcqRel);
    }
}
impl Drop for Io {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.cancel_writes();
        let (lock, wake) = &*self.pending;
        let mut state = lock.lock().unwrap();
        state.stopped = true;
        state.job = None;
        drop(state);
        wake.notify_one();
        self.writes.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn nonblocking(fd: &OwnedFd) -> io::Result<()> {
    // SAFETY: fcntl receives a live descriptor and integer arguments only.
    let flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
    if flags < 0
        || unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn wait(fd: i32, events: i16, deadline: Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "clipboard pipe timed out",
        ));
    }
    let mut pfd = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    // SAFETY: one valid pollfd; polling is capped so cancellation is observed promptly.
    if unsafe { libc::poll(&mut pfd, 1, remaining.as_millis().min(50) as i32) } < 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}
fn current(generation: &AtomicU64, expected: u64) -> io::Result<()> {
    if generation.load(Ordering::Acquire) != expected {
        return Err(io::Error::other("clipboard transfer superseded"));
    }
    Ok(())
}
fn read_item(job: &ReadJob, generation: &AtomicU64, budget: &Budget) -> Result<Arc<Item>, String> {
    let deadline = Instant::now() + TIMEOUT;
    let mut formats = BTreeMap::new();
    let mut lease = budget.lease();
    let mut total = 0;
    for (mime, fd) in &job.pipes {
        current(generation, job.generation).map_err(|e| e.to_string())?;
        nonblocking(fd).map_err(|e| e.to_string())?;
        let mut file = File::from(fd.try_clone().map_err(|e| e.to_string())?);
        let mut bytes = Vec::new();
        let mut chunk = [0; 8192];
        loop {
            current(generation, job.generation).map_err(|e| e.to_string())?;
            if Instant::now() >= deadline {
                return Err("clipboard source timed out".into());
            }
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    total += n;
                    if total > MAX_ITEM {
                        return Err("clipboard item exceeds 64 MiB".into());
                    }
                    lease.grow(n).map_err(|e| e.to_string())?;
                    bytes.try_reserve_exact(n).map_err(|e| e.to_string())?;
                    bytes.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    wait(file.as_raw_fd(), libc::POLLIN, deadline).map_err(|e| e.to_string())?
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        formats.insert(mime.clone(), Arc::new(bytes));
    }
    Ok(Arc::new(Item {
        formats,
        _lease: lease,
    }))
}
fn write_bytes(fd: OwnedFd, bytes: &[u8], epoch: &AtomicU64, expected: u64) -> io::Result<()> {
    nonblocking(&fd)?;
    let mut file = File::from(fd);
    let deadline = Instant::now() + TIMEOUT;
    let mut offset = 0;
    while offset < bytes.len() {
        current(epoch, expected)?;
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "clipboard receiver timed out",
            ));
        }
        match file.write(&bytes[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "clipboard pipe closed",
                ));
            }
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                wait(file.as_raw_fd(), libc::POLLOUT, deadline)?
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_budget_covers_items_and_releases_failed_reservations() {
        let budget = Budget::default();
        let mut first = budget.lease();
        first.grow(MAX_RETAINED).unwrap();
        let mut second = budget.lease();
        assert!(second.grow(1).is_err());
        drop(first);
        second.grow(1).unwrap();
        drop(second);
        assert_eq!(budget.0.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn clipboard_oversized_source_is_rejected_without_partial_item() {
        let (read, write) = pipe().unwrap();
        let writer = std::thread::spawn(move || {
            let mut file = File::from(write);
            let chunk = [7; 65536];
            for _ in 0..=MAX_ITEM / chunk.len() {
                if file.write_all(&chunk).is_err() {
                    break;
                }
            }
        });
        let (sender, _) = smithay::reexports::calloop::channel::channel();
        let job = ReadJob {
            generation: 0,
            pipes: vec![("application/octet-stream".into(), read)],
            sender,
        };
        let budget = Budget::default();
        assert!(
            matches!(read_item(&job,&AtomicU64::new(0),&budget),Err(error) if error.contains("64 MiB"))
        );
        drop(job);
        writer.join().unwrap();
        assert_eq!(budget.0.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn clipboard_stalled_source_has_a_deadline_and_releases_memory() {
        let (read, _write) = pipe().unwrap();
        let (sender, _) = smithay::reexports::calloop::channel::channel();
        let job = ReadJob {
            generation: 0,
            pipes: vec![("text/plain".into(), read)],
            sender,
        };
        let budget = Budget::default();
        assert!(
            matches!(read_item(&job,&AtomicU64::new(0),&budget),Err(error) if error.contains("timed out"))
        );
        assert_eq!(budget.0.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn clipboard_shutdown_cancels_a_stalled_source_promptly() {
        let io = Io::new();
        let (read, _write) = pipe().unwrap();
        let (sender, _) = smithay::reexports::calloop::channel::channel();
        io.read(ReadJob {
            generation: 0,
            pipes: vec![("text/plain".into(), read)],
            sender,
        });
        std::thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        drop(io);
        assert!(start.elapsed() < Duration::from_secs(1));
    }
    #[test]
    fn clipboard_clear_or_lock_cancels_a_stalled_receiver() {
        let (_read, write) = pipe().unwrap();
        let epoch = Arc::new(AtomicU64::new(0));
        let writer_epoch = epoch.clone();
        let worker =
            std::thread::spawn(move || write_bytes(write, &vec![1; 1024 * 1024], &writer_epoch, 0));
        std::thread::sleep(Duration::from_millis(20));
        epoch.fetch_add(1, Ordering::Release);
        assert!(worker.join().unwrap().is_err());
    }
}
