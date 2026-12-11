//! Bounded image encoding and pipe delivery, independent of the EGL/event loop thread.
use super::capture::CaptureEvent;
use lingxi_image::Image;
use smithay::reexports::calloop::channel::Sender;
use std::{
    fs::File,
    io::{self, Write},
    os::fd::{AsRawFd, OwnedFd},
    sync::{Arc, Mutex, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};
pub(crate) enum Job {
    Encode {
        image: Arc<Image>,
        generation: u64,
        sender: Sender<CaptureEvent>,
    },
    Image {
        fd: OwnedFd,
        image: Arc<Image>,
        sender: Sender<CaptureEvent>,
    },
    Bytes {
        fd: OwnedFd,
        bytes: Arc<Vec<u8>>,
    },
    Reply {
        socket: Arc<std::os::unix::net::UnixStream>,
        bytes: Arc<Vec<u8>>,
    },
}
pub(crate) struct Pool {
    sender: Option<mpsc::SyncSender<Job>>,
    workers: Vec<JoinHandle<()>>,
}
impl Pool {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::sync_channel::<Job>(8);
        let receiver = Arc::new(Mutex::new(receiver));
        let mut workers = Vec::new();
        for index in 0..2 {
            let receiver = receiver.clone();
            workers.push(
                std::thread::Builder::new()
                    .name(format!("lingxi-capture-io-{index}"))
                    .spawn(move || {
                        loop {
                            let job = {
                                let guard = receiver.lock().unwrap();
                                guard.recv()
                            };
                            let Ok(job) = job else {
                                break;
                            };
                            match job {
                                Job::Encode {
                                    image,
                                    generation,
                                    sender,
                                } => match image.png() {
                                    Ok(bytes) => {
                                        let _ = sender.send(CaptureEvent::Clipboard {
                                            generation,
                                            bytes: Arc::new(bytes),
                                        });
                                    }
                                    Err(e) => {
                                        let _ = sender.send(CaptureEvent::EncodeFailed {
                                            generation,
                                            error: e.to_string(),
                                        });
                                    }
                                },
                                Job::Image { fd, image, sender } => {
                                    let result = DeadlineWriter::new(fd)
                                        .and_then(|mut writer| image.write(&mut writer));
                                    if let Err(e) = result {
                                        let _ = sender.send(CaptureEvent::Notice(format!(
                                            "图片传递失败：{e}"
                                        )));
                                    }
                                }
                                Job::Bytes { fd, bytes } => {
                                    if let Ok(mut writer) = DeadlineWriter::new(fd) {
                                        let _ = writer.write_all(&bytes);
                                    }
                                }
                                Job::Reply { socket, bytes } => {
                                    if socket
                                        .set_write_timeout(Some(Duration::from_secs(5)))
                                        .is_ok()
                                    {
                                        let _ = (&*socket).write_all(&bytes);
                                    }
                                }
                            }
                        }
                    })
                    .expect("capture IO worker"),
            );
        }
        Self {
            sender: Some(sender),
            workers,
        }
    }
    pub fn submit(&self, job: Job) -> Result<(), String> {
        self.sender
            .as_ref()
            .ok_or("Capture IO is stopped")?
            .try_send(job)
            .map_err(|_| "Capture IO queue is busy".into())
    }
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.sender.take();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}
struct DeadlineWriter {
    file: File,
    deadline: Instant,
}
impl DeadlineWriter {
    fn new(fd: OwnedFd) -> io::Result<Self> {
        let file = File::from(fd);
        // SAFETY: live owned descriptor; F_GETFL has no pointer arguments.
        let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: valid flags on a live owned descriptor.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            file,
            deadline: Instant::now() + Duration::from_secs(5),
        })
    }
}
impl Write for DeadlineWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        loop {
            match self.file.write(bytes) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    let now = Instant::now();
                    if now >= self.deadline {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "clipboard receiver timed out",
                        ));
                    }
                    let mut pfd = libc::pollfd {
                        fd: self.file.as_raw_fd(),
                        events: libc::POLLOUT,
                        revents: 0,
                    };
                    let timeout = self
                        .deadline
                        .saturating_duration_since(now)
                        .as_millis()
                        .min(100) as i32;
                    // SAFETY: one live descriptor and one correctly sized pollfd.
                    let result = unsafe { libc::poll(&mut pfd, 1, timeout) };
                    if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
                    {
                        return Err(io::Error::last_os_error());
                    }
                    if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                        return Err(io::Error::new(
                            io::ErrorKind::BrokenPipe,
                            "clipboard receiver closed",
                        ));
                    }
                }
                result => return result,
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
