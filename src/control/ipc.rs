//! A bounded I/O worker bridges Unix sockets/inotify into the existing Calloop.
use super::{Query, VERSION};
use crate::config::LingxiConfig;
use serde::Deserialize;
use serde_json::{Value, json};
use smithay::reexports::calloop::channel::Sender;
use std::{
    collections::{HashMap, HashSet},
    ffi::CString,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const MAX_CLIENTS: usize = 16;
const MAX_REQUEST: usize = 4096;
const MAX_REPLY: usize = 1_048_576;
const CLIENT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum PendingCommand {
    ShowDesktop,
    Query(Query),
    Lock,
    DismissNotifications,
    ToggleNotificationDnd,
    Media(crate::media::Action),
    Screenshot {
        kind: String,
        target: Option<u64>,
        edit: bool,
        cursor: bool,
    },
    Reload(Result<LingxiConfig, String>),
}
pub(crate) struct Pending {
    pub command: PendingCommand,
    pub reply: Reply,
}
pub(crate) struct Reply {
    id: u64,
    completed: mpsc::Sender<(u64, Result<Value, String>)>,
    wake: Arc<EventFd>,
}
impl Reply {
    pub fn send(self, value: Result<Value, String>) {
        if self.completed.send((self.id, value)).is_ok() {
            self.wake.notify();
        }
    }
}
pub(crate) struct EventFd(OwnedFd);
impl EventFd {
    fn new() -> io::Result<Self> {
        // SAFETY: eventfd returns a new owned descriptor, or -1 on failure.
        let raw = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(unsafe { OwnedFd::from_raw_fd(raw) }))
    }
    fn notify(&self) {
        let value = 1u64.to_ne_bytes();
        loop {
            // SAFETY: the 8-byte event counter and live descriptor are borrowed.
            let written =
                unsafe { libc::write(self.0.as_raw_fd(), value.as_ptr().cast(), value.len()) };
            if written == 8 {
                return;
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            // A full counter already guarantees a pending wakeup.
            if error.kind() != io::ErrorKind::WouldBlock {
                tracing::error!(%error,"Control eventfd notification failed");
            }
            return;
        }
    }
    fn drain(&self) {
        let mut value = [0u8; 8];
        loop {
            // SAFETY: the writable buffer and descriptor are borrowed for this call.
            let read =
                unsafe { libc::read(self.0.as_raw_fd(), value.as_mut_ptr().cast(), value.len()) };
            if read == 8 {
                return;
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if error.kind() != io::ErrorKind::WouldBlock {
                tracing::error!(%error,"Control eventfd drain failed");
            }
            return;
        }
    }
}
#[derive(Clone)]
pub(crate) struct ReloadTrigger(Arc<EventFd>);
impl ReloadTrigger {
    pub fn notify(&self) {
        self.0.notify();
    }
}

pub(crate) struct Server {
    path: PathBuf,
    stop: Arc<EventFd>,
    worker: Option<JoinHandle<()>>,
}
impl Server {
    pub fn start(
        directory: &Path,
        source: Option<PathBuf>,
        sender: Sender<Pending>,
    ) -> io::Result<(Self, ReloadTrigger)> {
        use std::os::unix::fs::MetadataExt;
        let metadata = directory.metadata()?;
        // SAFETY: geteuid has no arguments and does not mutate process state.
        if !metadata.is_dir()
            || metadata.uid() != unsafe { libc::geteuid() }
            || metadata.mode() & 0o077 != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "IPC runtime directory must be private and owned by this UID",
            ));
        }
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = directory.join(format!("lingxi-{}-{unique:x}.sock", std::process::id()));
        let listener = UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(EventFd::new()?);
        let wake = Arc::new(EventFd::new()?);
        let trigger = Arc::new(EventFd::new()?);
        let (completed, receiver) = mpsc::channel();
        let worker_stop = stop.clone();
        let worker_trigger = trigger.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("lingxi-control-io".into())
            .spawn(move || {
                Worker {
                    listener,
                    clients: HashMap::new(),
                    next_id: 1,
                    source,
                    watcher: None,
                    sender,
                    completed,
                    receiver,
                    wake,
                    stop: worker_stop,
                    trigger: worker_trigger,
                    watching_reload: false,
                    reload_again: false,
                    outstanding: HashSet::new(),
                    started: Some(ready),
                }
                .run();
            })?;
        let server = Self {
            path,
            stop,
            worker: Some(worker),
        };
        if started.recv_timeout(Duration::from_secs(2)).is_err() {
            return Err(io::Error::other("Control worker did not become ready"));
        }
        Ok((server, ReloadTrigger(trigger)))
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.notify();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // This path was exclusively created by this Server instance.
        let _ = std::fs::remove_file(&self.path);
    }
}
struct Client {
    stream: UnixStream,
    input: Vec<u8>,
    output: Vec<u8>,
    written: usize,
    submitted: bool,
    deadline: Instant,
}
impl Client {
    fn respond(&mut self, response: Result<Value, String>) {
        let envelope = match response {
            Ok(data) => json!({"version":VERSION,"ok":true,"data":data}),
            Err(error) => json!({"version":VERSION,"ok":false,"error":error}),
        };
        let mut bytes = serde_json::to_vec(&envelope).unwrap();
        if bytes.len() >= MAX_REPLY {
            bytes =
                format!("{{\"version\":{VERSION},\"ok\":false,\"error\":\"Reply exceeds 1 MiB\"}}")
                    .into_bytes();
        }
        bytes.push(b'\n');
        self.output = bytes;
        self.submitted = true;
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u32,
    command: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    target: Option<u64>,
    #[serde(default)]
    edit: Option<bool>,
    #[serde(default)]
    cursor: Option<bool>,
}

struct Worker {
    listener: UnixListener,
    clients: HashMap<u64, Client>,
    next_id: u64,
    source: Option<PathBuf>,
    watcher: Option<Watcher>,
    sender: Sender<Pending>,
    completed: mpsc::Sender<(u64, Result<Value, String>)>,
    receiver: mpsc::Receiver<(u64, Result<Value, String>)>,
    wake: Arc<EventFd>,
    stop: Arc<EventFd>,
    trigger: Arc<EventFd>,
    watching_reload: bool,
    reload_again: bool,
    /// Includes commands from clients that disconnected or timed out. Only
    /// completing the command releases capacity in the main-thread channel.
    outstanding: HashSet<u64>,
    started: Option<mpsc::SyncSender<()>>,
}
impl Worker {
    fn reply(&self, id: u64) -> Reply {
        Reply {
            id,
            completed: self.completed.clone(),
            wake: self.wake.clone(),
        }
    }
    fn load(&self) -> Result<LingxiConfig, String> {
        self.source
            .as_ref()
            .ok_or_else(|| "No configuration file was selected".to_owned())
            .and_then(|path| LingxiConfig::load_path(path))
    }
    fn request_watch_reload(&mut self) {
        if self.watching_reload || self.outstanding.len() >= MAX_CLIENTS {
            self.reload_again = true;
            return;
        }
        self.watching_reload = true;
        self.outstanding.insert(0);
        let command = PendingCommand::Reload(self.load());
        if self
            .sender
            .send(Pending {
                command,
                reply: self.reply(0),
            })
            .is_err()
        {
            self.watching_reload = false;
            self.outstanding.remove(&0);
        }
    }
    fn run(mut self) {
        if let Some(path) = &self.source {
            match Watcher::new(path.clone()) {
                Ok(watcher) => self.watcher = Some(watcher),
                Err(error) => {
                    tracing::warn!(%error,"Configuration watch unavailable; explicit IPC reload remains available")
                }
            }
        }
        if let Some(started) = self.started.take() {
            let _ = started.send(());
        }
        loop {
            let mut descriptors = vec![
                pollfd(self.listener.as_raw_fd(), libc::POLLIN),
                pollfd(self.wake.0.as_raw_fd(), libc::POLLIN),
                pollfd(self.stop.0.as_raw_fd(), libc::POLLIN),
                pollfd(self.trigger.0.as_raw_fd(), libc::POLLIN),
            ];
            let watch_index = self.watcher.as_ref().map(|watcher| {
                let index = descriptors.len();
                descriptors.push(pollfd(watcher.fd.as_raw_fd(), libc::POLLIN));
                index
            });
            let ids: Vec<_> = self.clients.keys().copied().collect();
            let client_index = descriptors.len();
            for id in &ids {
                let client = &self.clients[id];
                let interest = if !client.output.is_empty() {
                    libc::POLLOUT
                } else if !client.submitted {
                    libc::POLLIN
                } else {
                    0
                };
                descriptors.push(pollfd(client.stream.as_raw_fd(), interest));
            }
            let timeout = self
                .clients
                .values()
                .map(|c| {
                    c.deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .saturating_add(1)
                        .min(i32::MAX as u128) as i32
                })
                .min()
                .unwrap_or(-1);
            // SAFETY: poll borrows a valid initialized descriptor array.
            if unsafe {
                libc::poll(
                    descriptors.as_mut_ptr(),
                    descriptors.len() as libc::nfds_t,
                    timeout,
                )
            } < 0
            {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                break;
            }
            if descriptors[2].revents != 0 {
                break;
            }
            if descriptors[0].revents & libc::POLLIN != 0 {
                for _ in 0..MAX_CLIENTS {
                    let Ok((stream, _)) = self.listener.accept() else {
                        break;
                    };
                    if self.clients.len() >= MAX_CLIENTS {
                        continue;
                    }
                    if stream.set_nonblocking(true).is_err() {
                        continue;
                    }
                    let id = self.next_id;
                    self.next_id = self.next_id.saturating_add(1);
                    self.clients.insert(
                        id,
                        Client {
                            stream,
                            input: Vec::new(),
                            output: Vec::new(),
                            written: 0,
                            submitted: false,
                            deadline: Instant::now() + CLIENT_TIMEOUT,
                        },
                    );
                }
            }
            if descriptors[1].revents & libc::POLLIN != 0 {
                self.wake.drain();
                while let Ok((id, response)) = self.receiver.try_recv() {
                    self.outstanding.remove(&id);
                    if id == 0 {
                        self.watching_reload = false;
                    } else if let Some(client) = self.clients.get_mut(&id) {
                        client.respond(response);
                    }
                }
                if self.reload_again
                    && !self.watching_reload
                    && self.outstanding.len() < MAX_CLIENTS
                {
                    self.reload_again = false;
                    self.request_watch_reload();
                }
            }
            if descriptors[3].revents & libc::POLLIN != 0 {
                self.trigger.drain();
                self.request_watch_reload();
            }
            if watch_index.is_some_and(|index| descriptors[index].revents & libc::POLLIN != 0)
                && self
                    .watcher
                    .as_mut()
                    .is_some_and(|watcher| watcher.events().unwrap_or(true))
            {
                self.request_watch_reload();
            }
            for (offset, id) in ids.into_iter().enumerate() {
                let flags = descriptors[client_index + offset].revents;
                let mut remove = false;
                let mut request = None;
                if let Some(client) = self.clients.get_mut(&id) {
                    if Instant::now() >= client.deadline
                        || flags & (libc::POLLERR | libc::POLLNVAL) != 0
                    {
                        remove = true;
                    }
                    if flags & libc::POLLHUP != 0 && client.submitted && client.output.is_empty() {
                        remove = true;
                    }
                    if flags & (libc::POLLIN | libc::POLLHUP) != 0 && !client.submitted && !remove {
                        let mut bytes = [0u8; 1024];
                        loop {
                            match client.stream.read(&mut bytes) {
                                Ok(0) => {
                                    if client.input.is_empty() {
                                        remove = true;
                                    } else {
                                        request = Some(client.input.clone());
                                    }
                                    break;
                                }
                                Ok(n) => {
                                    client.input.extend_from_slice(&bytes[..n]);
                                    if client.input.len() > MAX_REQUEST {
                                        client.respond(Err("Request exceeds 4 KiB".into()));
                                        break;
                                    }
                                    if let Some(end) = client.input.iter().position(|v| *v == b'\n')
                                    {
                                        request = Some(client.input[..end].to_vec());
                                        break;
                                    }
                                }
                                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                                Err(_) => {
                                    remove = true;
                                    break;
                                }
                            }
                        }
                    }
                    if flags & libc::POLLOUT != 0 && !client.output.is_empty() && !remove {
                        match client.stream.write(&client.output[client.written..]) {
                            Ok(0) => remove = true,
                            Ok(n) => {
                                client.written += n;
                                if client.written == client.output.len() {
                                    remove = true;
                                }
                            }
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                            Err(_) => remove = true,
                        }
                    }
                }
                if let Some(bytes) = request {
                    let parsed = serde_json::from_slice::<Request>(&bytes)
                        .map_err(|e| format!("Invalid request: {e}"));
                    let command = parsed.and_then(|request| {
                        if request.version != VERSION {
                            return Err(format!(
                                "Unsupported IPC version {}; expected {VERSION}",
                                request.version
                            ));
                        }
                        if request.command == "screenshot" {
                            Ok(PendingCommand::Screenshot {
                                kind: request.kind.unwrap_or_else(|| "region".into()),
                                target: request.target,
                                edit: request.edit.unwrap_or(true),
                                cursor: request.cursor.unwrap_or(false),
                            })
                        } else if request.kind.is_some()
                            || request.target.is_some()
                            || request.edit.is_some()
                            || request.cursor.is_some()
                        {
                            Err("Screenshot options require the screenshot command".into())
                        } else if request.command == "lock" {
                            Ok(PendingCommand::Lock)
                        } else if request.command == "show-desktop" {
                            Ok(PendingCommand::ShowDesktop)
                        } else if request.command == "dismiss-notifications" {
                            Ok(PendingCommand::DismissNotifications)
                        } else if request.command == "toggle-do-not-disturb" {
                            Ok(PendingCommand::ToggleNotificationDnd)
                        } else if request.command == "reload" {
                            Ok(PendingCommand::Reload(self.load()))
                        } else if let Some(action) = crate::media::Action::ipc(&request.command) {
                            Ok(PendingCommand::Media(action))
                        } else {
                            serde_json::from_value::<Query>(json!(request.command))
                                .map(PendingCommand::Query)
                                .map_err(|_| "Unknown IPC command".to_owned())
                        }
                    });
                    match command {
                        Ok(command) => {
                            self.clients.get_mut(&id).unwrap().submitted = true;
                            if self.outstanding.len() >= MAX_CLIENTS {
                                self.clients.get_mut(&id).unwrap().respond(Err("Control queue is full; retry after outstanding commands complete".into()));
                            } else {
                                self.outstanding.insert(id);
                                if self
                                    .sender
                                    .send(Pending {
                                        command,
                                        reply: self.reply(id),
                                    })
                                    .is_err()
                                {
                                    self.outstanding.remove(&id);
                                    self.clients
                                        .get_mut(&id)
                                        .unwrap()
                                        .respond(Err("Compositor control channel closed".into()));
                                }
                            }
                        }
                        Err(error) => self.clients.get_mut(&id).unwrap().respond(Err(error)),
                    }
                }
                if remove {
                    self.clients.remove(&id);
                }
            }
        }
    }
}
fn pollfd(fd: i32, events: i16) -> libc::pollfd {
    libc::pollfd {
        fd,
        events,
        revents: 0,
    }
}

struct Watcher {
    fd: OwnedFd,
    wd: i32,
    path: PathBuf,
    directory: PathBuf,
}
impl Watcher {
    fn new(path: PathBuf) -> io::Result<Self> {
        // SAFETY: returns a newly owned nonblocking inotify descriptor.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut watcher = Self {
            fd: unsafe { OwnedFd::from_raw_fd(raw) },
            wd: -1,
            path,
            directory: PathBuf::new(),
        };
        watcher.arm()?;
        Ok(watcher)
    }
    fn arm(&mut self) -> io::Result<()> {
        let mut directory = self
            .path
            .parent()
            .ok_or_else(|| io::Error::other("Configuration has no parent directory"))?
            .to_path_buf();
        while !directory.is_dir() {
            directory = directory
                .parent()
                .ok_or_else(|| io::Error::other("No configuration ancestor directory"))?
                .to_path_buf();
        }
        if directory == self.directory && self.wd >= 0 {
            return Ok(());
        }
        let name = CString::new(directory.as_os_str().as_bytes())
            .map_err(|_| io::Error::other("Invalid configuration path"))?;
        // SAFETY: the pathname is a live NUL-terminated CString.
        let wd = unsafe {
            libc::inotify_add_watch(
                self.fd.as_raw_fd(),
                name.as_ptr(),
                libc::IN_CLOSE_WRITE
                    | libc::IN_MOVED_TO
                    | libc::IN_CREATE
                    | libc::IN_DELETE
                    | libc::IN_DELETE_SELF
                    | libc::IN_MOVE_SELF,
            )
        };
        if wd < 0 {
            return Err(io::Error::last_os_error());
        }
        if self.wd >= 0 && self.wd != wd {
            unsafe {
                libc::inotify_rm_watch(self.fd.as_raw_fd(), self.wd);
            }
        }
        self.wd = wd;
        self.directory = directory;
        Ok(())
    }
    fn events(&mut self) -> io::Result<bool> {
        let mut bytes = [0u8; 8192];
        let mut relevant = false;
        loop {
            // SAFETY: read borrows the initialized writable event buffer.
            let n =
                unsafe { libc::read(self.fd.as_raw_fd(), bytes.as_mut_ptr().cast(), bytes.len()) };
            if n < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::WouldBlock {
                    break;
                }
                return Err(error);
            }
            if n == 0 {
                break;
            }
            let mut offset = 0usize;
            while offset + std::mem::size_of::<libc::inotify_event>() <= n as usize {
                // SAFETY: the header fits the bytes read; its alignment is not assumed.
                let event = unsafe {
                    bytes
                        .as_ptr()
                        .add(offset)
                        .cast::<libc::inotify_event>()
                        .read_unaligned()
                };
                let start = offset + std::mem::size_of::<libc::inotify_event>();
                let end = start.saturating_add(event.len as usize).min(n as usize);
                let name = &bytes[start..end];
                let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                let expected = self
                    .path
                    .strip_prefix(&self.directory)
                    .ok()
                    .and_then(|p| p.components().next())
                    .map(|c| c.as_os_str().as_bytes());
                if event.mask & (libc::IN_DELETE_SELF | libc::IN_MOVE_SELF | libc::IN_IGNORED) != 0
                {
                    self.wd = -1;
                    relevant = true;
                }
                if event.mask & libc::IN_Q_OVERFLOW != 0 || expected == Some(name) {
                    relevant = true;
                }
                offset = end;
            }
        }
        self.arm()?;
        Ok(relevant)
    }
}

#[derive(Debug)]
pub struct MessageOptions {
    pub socket: PathBuf,
    pub command: String,
    pub json: bool,
    pub capture: Option<CaptureOptions>,
}
#[derive(Debug, serde::Serialize)]
pub struct CaptureOptions {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<u64>,
    pub edit: bool,
    pub cursor: bool,
}
pub(crate) fn message(options: &MessageOptions) -> Result<(), String> {
    let data = request(options)?;
    if options.json {
        println!("{data}");
    } else {
        println!("{}", serde_json::to_string_pretty(&data).unwrap());
    }
    Ok(())
}
pub(crate) fn request(options: &MessageOptions) -> Result<Value, String> {
    let mut stream = UnixStream::connect(&options.socket)
        .map_err(|e| format!("{}: {e}", options.socket.display()))?;
    stream
        .set_read_timeout(Some(CLIENT_TIMEOUT))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(CLIENT_TIMEOUT))
        .map_err(|e| e.to_string())?;
    let mut payload = json!({"version":VERSION,"command":options.command});
    if let Some(options) = &options.capture {
        if let Value::Object(fields) = serde_json::to_value(options).map_err(|e| e.to_string())? {
            payload.as_object_mut().unwrap().extend(fields);
        }
    }
    let mut request = serde_json::to_vec(&payload).unwrap();
    request.push(b'\n');
    stream.write_all(&request).map_err(|e| e.to_string())?;
    let mut reply = String::new();
    stream
        .take((MAX_REPLY + 1) as u64)
        .read_to_string(&mut reply)
        .map_err(|e| e.to_string())?;
    if reply.len() > MAX_REPLY {
        return Err("IPC response exceeds limit".into());
    }
    let response: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
    if response["version"] != VERSION {
        return Err("IPC response version mismatch".into());
    }
    if response["ok"] != true {
        return Err(response["error"]
            .as_str()
            .unwrap_or("IPC request failed")
            .to_owned());
    }
    Ok(response["data"].clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::calloop::{
        EventLoop,
        channel::{Event, channel},
    };
    use std::os::unix::fs::DirBuilderExt;
    struct Trial {
        directory: PathBuf,
        server: Option<Server>,
        event_loop: EventLoop<'static, Vec<Pending>>,
        pending: Vec<Pending>,
    }
    impl Trial {
        fn new(source: Option<&str>) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory =
                std::env::temp_dir().join(format!("lxipc-{}-{unique:x}", std::process::id()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&directory)
                .unwrap();
            let path = source.map(|source| {
                let path = directory.join("config.toml");
                std::fs::write(&path, source).unwrap();
                path
            });
            let event_loop = EventLoop::try_new().unwrap();
            let (sender, channel) = channel();
            event_loop
                .handle()
                .insert_source(channel, |event, _, pending: &mut Vec<Pending>| {
                    if let Event::Msg(command) = event {
                        pending.push(command)
                    }
                })
                .unwrap();
            let (server, _) = Server::start(&directory, path, sender).unwrap();
            Self {
                directory,
                server: Some(server),
                event_loop,
                pending: Vec::new(),
            }
        }
        fn path(&self) -> PathBuf {
            self.server.as_ref().unwrap().path().to_path_buf()
        }
        fn pump_until(&mut self, predicate: impl Fn(&Self) -> bool) {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !predicate(self) {
                self.event_loop
                    .dispatch(Some(Duration::from_millis(10)), &mut self.pending)
                    .unwrap();
                assert!(Instant::now() < deadline, "IPC test timeout");
            }
        }
        fn connect(&self, request: &[u8]) -> UnixStream {
            let mut stream = UnixStream::connect(self.path()).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream.write_all(request).unwrap();
            stream
        }
    }
    impl Drop for Trial {
        fn drop(&mut self) {
            self.server.take();
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }
    fn response(mut stream: UnixStream) -> Value {
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        serde_json::from_str(&response).unwrap()
    }
    #[test]
    fn media_transport_carries_only_builtin_actions_and_a_status_query() {
        let mut trial = Trial::new(None);
        for name in [
            "volume-up",
            "volume-down",
            "volume-mute",
            "microphone-mute",
            "brightness-up",
            "brightness-down",
            "media",
        ] {
            let bytes = format!("{{\"version\":1,\"command\":\"{name}\"}}\n");
            let client = trial.connect(bytes.as_bytes());
            trial.pump_until(|trial| trial.pending.len() == 1);
            let pending = trial.pending.pop().unwrap();
            if name == "media" {
                assert!(matches!(
                    pending.command,
                    PendingCommand::Query(Query::Media)
                ));
            } else {
                assert!(
                    matches!(pending.command,PendingCommand::Media(action) if Some(action)==crate::media::Action::ipc(name))
                );
            }
            pending.reply.send(Ok(json!({"queued":name!="media"})));
            assert_eq!(response(client)["ok"], true);
        }
    }
    #[test]
    fn malformed_partial_and_versioned_socket_requests_are_independent() {
        let mut trial = Trial::new(None);
        let _slow = trial.connect(b"{\"version\":1,");
        let malformed = trial.connect(b"not json\n");
        assert_eq!(response(malformed)["ok"], false);
        let wrong = trial.connect(b"{\"version\":99,\"command\":\"state\"}\n");
        assert_eq!(response(wrong)["ok"], false);
        let valid = trial.connect(b"{\"version\":1,\"command\":\"windows\"}\n");
        trial.pump_until(|trial| trial.pending.len() == 1);
        assert!(matches!(
            trial.pending[0].command,
            PendingCommand::Query(Query::Windows)
        ));
        trial
            .pending
            .pop()
            .unwrap()
            .reply
            .send(Ok(json!([{"id":7}])));
        assert_eq!(response(valid)["data"][0]["id"], 7);
        let path = trial.path();
        let started = Instant::now();
        trial.server.take();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!path.exists());
    }
    #[test]
    fn disconnected_and_expired_clients_do_not_release_outstanding_command_budget() {
        let mut trial = Trial::new(None);
        let mut clients = Vec::new();
        for _ in 0..MAX_CLIENTS {
            clients.push(trial.connect(b"{\"version\":1,\"command\":\"state\"}\n"));
        }
        trial.pump_until(|trial| trial.pending.len() == MAX_CLIENTS);
        drop(clients);
        // Let all disconnected slots close; commands remain held by this main loop.
        std::thread::sleep(Duration::from_millis(100));
        for _ in 0..8 {
            let stream = trial.connect(b"{\"version\":1,\"command\":\"state\"}\n");
            assert!(
                response(stream)["error"]
                    .as_str()
                    .unwrap()
                    .contains("queue is full")
            );
        }
        trial
            .event_loop
            .dispatch(Some(Duration::from_millis(20)), &mut trial.pending)
            .unwrap();
        assert_eq!(trial.pending.len(), MAX_CLIENTS);
        // Completing a disconnected client's request releases one actual slot.
        trial.pending.pop().unwrap().reply.send(Ok(Value::Null));
        std::thread::sleep(Duration::from_millis(20));
        let _fresh = trial.connect(b"{\"version\":1,\"command\":\"outputs\"}\n");
        trial.pump_until(|trial| trial.pending.len() == MAX_CLIENTS);
        assert!(matches!(
            trial.pending.last().unwrap().command,
            PendingCommand::Query(Query::Outputs)
        ));
    }
    #[test]
    fn timed_out_clients_leave_the_main_thread_queue_bounded_until_reply() {
        let mut trial = Trial::new(None);
        let mut clients = Vec::new();
        for _ in 0..MAX_CLIENTS {
            clients.push(trial.connect(b"{\"version\":1,\"command\":\"state\"}\n"));
        }
        trial.pump_until(|trial| trial.pending.len() == MAX_CLIENTS);
        std::thread::sleep(CLIENT_TIMEOUT + Duration::from_millis(100));
        let stream = trial.connect(b"{\"version\":1,\"command\":\"state\"}\n");
        assert!(
            response(stream)["error"]
                .as_str()
                .unwrap()
                .contains("queue is full")
        );
        trial
            .event_loop
            .dispatch(Some(Duration::from_millis(20)), &mut trial.pending)
            .unwrap();
        assert_eq!(trial.pending.len(), MAX_CLIENTS);
    }
    #[test]
    fn atomic_config_replacement_and_invalid_file_use_the_selected_source() {
        let mut trial = Trial::new(Some("[general]\ngaps_inner=5\n"));
        let replacement = trial.directory.join("replacement.toml");
        std::fs::write(&replacement, "[general]\ngaps_inner=21\n").unwrap();
        std::fs::rename(replacement, trial.directory.join("config.toml")).unwrap();
        trial.pump_until(|trial| !trial.pending.is_empty());
        let command = trial.pending.pop().unwrap();
        assert!(
            matches!(command.command,PendingCommand::Reload(Ok(config)) if config.general.gaps_inner==21)
        );
        command.reply.send(Ok(Value::Null));
        std::fs::write(
            trial.directory.join("config.toml"),
            "invalid incomplete config = [",
        )
        .unwrap();
        trial.pump_until(|trial| {
            trial
                .pending
                .iter()
                .any(|p| matches!(p.command, PendingCommand::Reload(Err(_))))
        });
        let _reload = trial.connect(b"{\"version\":1,\"command\":\"reload\"}\n");
        trial.pump_until(|trial| trial.pending.len() >= 2);
    }
    #[test]
    fn eventfd_coalesces_notifications_and_regular_file_guard_rejects_fifo() {
        let event = EventFd::new().unwrap();
        event.notify();
        event.notify();
        event.drain();
        let mut poll = pollfd(event.0.as_raw_fd(), libc::POLLIN);
        assert_eq!(unsafe { libc::poll(&mut poll, 1, 0) }, 0);
        let trial = Trial::new(None);
        let fifo = trial.directory.join("fifo");
        let name = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let started = Instant::now();
        assert!(LingxiConfig::load_path(&fifo).is_err());
        assert!(started.elapsed() < Duration::from_millis(100));
    }
}
