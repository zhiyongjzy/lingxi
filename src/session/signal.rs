//! A signal-safe eventfd wakes the asynchronous session bridge without polling.
use async_io::Async;
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};

static FD: AtomicI32 = AtomicI32::new(-1);
static STOP: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
// The signal handler's descriptor lives until process exit, avoiding a race
// between an in-flight handler and descriptor reuse during guard destruction.
static OWNER: OnceLock<OwnedFd> = OnceLock::new();
extern "C" fn stop(_: libc::c_int) {
    let errno = unsafe { *libc::__errno_location() };
    STOP.store(true, Ordering::SeqCst);
    let fd = FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let value = 1_u64;
        unsafe {
            libc::write(fd, (&value as *const u64).cast(), size_of::<u64>());
        }
    }
    unsafe {
        *libc::__errno_location() = errno;
    }
}
pub(super) struct StopSignal {
    reader: Async<OwnedFd>,
    previous: Vec<(libc::c_int, libc::sigaction)>,
}
impl StopSignal {
    pub fn new() -> Result<Self, String> {
        if ACTIVE.swap(true, Ordering::SeqCst) {
            return Err("A session signal guard is already active".into());
        }
        let result = Self::install();
        if result.is_err() {
            ACTIVE.store(false, Ordering::SeqCst);
        }
        result
    }
    fn install() -> Result<Self, String> {
        if OWNER.get().is_none() {
            let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            if fd < 0 {
                return Err(io::Error::last_os_error().to_string());
            }
            let owned = unsafe { OwnedFd::from_raw_fd(fd) };
            OWNER
                .set(owned)
                .map_err(|_| "Cannot install session signal descriptor")?;
            FD.store(fd, Ordering::SeqCst);
        }
        let fd = unsafe { libc::fcntl(FD.load(Ordering::SeqCst), libc::F_DUPFD_CLOEXEC, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let reader =
            Async::new(unsafe { OwnedFd::from_raw_fd(fd) }).map_err(|error| error.to_string())?;
        STOP.store(false, Ordering::SeqCst);
        let mut guard = Self {
            reader,
            previous: Vec::new(),
        };
        for signal in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            let mut previous: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = stop as *const () as usize;
            unsafe {
                libc::sigemptyset(&mut action.sa_mask);
            }
            if unsafe { libc::sigaction(signal, &action, &mut previous) } < 0 {
                return Err(io::Error::last_os_error().to_string());
            }
            guard.previous.push((signal, previous));
        }
        Ok(guard)
    }
    pub async fn wait(&self) -> Result<(), String> {
        if STOP.load(Ordering::SeqCst) {
            return Ok(());
        }
        loop {
            self.reader
                .readable()
                .await
                .map_err(|error| error.to_string())?;
            let mut value = 0_u64;
            let read = unsafe {
                libc::read(
                    self.reader.get_ref().as_raw_fd(),
                    (&mut value as *mut u64).cast(),
                    size_of::<u64>(),
                )
            };
            if read >= 0 || STOP.load(Ordering::SeqCst) {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::WouldBlock {
                return Err(error.to_string());
            }
        }
    }
}
impl Drop for StopSignal {
    fn drop(&mut self) {
        for (signal, previous) in &self.previous {
            unsafe {
                libc::sigaction(*signal, previous, std::ptr::null_mut());
            }
        }
        ACTIVE.store(false, Ordering::SeqCst);
    }
}
