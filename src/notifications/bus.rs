//! Standard notification transport. Only a managed Lingxi session owns the name.
use super::{
    Action, Icon, MAX_ACTIONS, Request, Signal, Urgency, bounded_text, image, plain_body,
    text::TextEngine,
};
use smithay::reexports::calloop::channel::Sender;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::Duration,
};
use zbus::{fdo, message::Header, object_server::SignalEmitter, zvariant::OwnedValue};

pub(crate) const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const MAX_PENDING: usize = 16;

pub(crate) enum Event {
    Ready,
    Unavailable(String),
    Fonts(Box<TextEngine>),
    Image {
        id: u32,
        revision: u64,
        icon: Arc<Icon>,
    },
    Request(Pending),
}
pub(crate) enum Command {
    Notify(Request),
    Close { id: u32 },
}
pub(crate) struct Pending {
    pub command: Command,
    pub reply: mpsc::SyncSender<Result<Receipt, String>>,
    pub cancelled: Arc<AtomicBool>,
    _permit: Permit,
}
struct Permit(Arc<AtomicUsize>);
#[derive(Clone, Copy)]
pub(crate) struct Receipt {
    pub id: u32,
    pub revision: u64,
}
struct ImageJob {
    id: u32,
    revision: u64,
    input: image::Input,
}
impl Drop for Permit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

enum Output {
    Signal(Signal),
    Stop,
}
#[derive(Clone)]
pub(crate) struct BusSender {
    sender: mpsc::SyncSender<Output>,
    stopped: Arc<AtomicBool>,
}
impl BusSender {
    pub fn emit(&self, signal: Signal) -> Result<(), String> {
        if self.stopped.load(Ordering::Acquire) {
            return Err("Notification transport is stopped".into());
        }
        if self.sender.try_send(Output::Signal(signal)).is_err() {
            self.stopped.store(true, Ordering::Release);
            let _ = self.sender.try_send(Output::Stop);
            return Err("Notification signal queue is unavailable".into());
        }
        Ok(())
    }
}

pub(crate) struct Server {
    output: BusSender,
    worker: Option<JoinHandle<()>>,
}
impl Server {
    pub fn start(events: Sender<Event>) -> Result<(Self, BusSender), String> {
        Self::start_at(events, None)
    }
    pub fn start_at(
        events: Sender<Event>,
        address: Option<String>,
    ) -> Result<(Self, BusSender), String> {
        let (sender, receiver) = mpsc::sync_channel(64);
        let output = BusSender {
            sender,
            stopped: Arc::new(AtomicBool::new(false)),
        };
        let stop = output.stopped.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("lingxi-notifications".into())
            .spawn(move || {
                let result = (|| -> Result<(), String> {
                    let images = image_workers(events.clone(), stop.clone())?;
                    let interface = Interface {
                        events: events.clone(),
                        pending: Arc::new(AtomicUsize::new(0)),
                        images,
                    };
                    let builder = if let Some(address) = address {
                        zbus::blocking::connection::Builder::address(address.as_str())
                    } else {
                        zbus::blocking::connection::Builder::session()
                    }
                    .map_err(|e| e.to_string())?;
                    let connection = builder
                        .method_timeout(Duration::from_secs(2))
                        .name(NAME)
                        .map_err(|e| e.to_string())?
                        .replace_existing_names(false)
                        .allow_name_replacements(false)
                        .serve_at(PATH, interface)
                        .map_err(|e| e.to_string())?
                        .build()
                        .map_err(|e| e.to_string())?;
                    if !stop.load(Ordering::Acquire) {
                        let _ = ready.try_send(Ok(()));
                        events
                            .send(Event::Ready)
                            .map_err(|_| "Notification event channel closed")?;
                        // Font discovery is outside the compositor's frame loop.
                        let fonts = TextEngine::load();
                        if !stop.load(Ordering::Acquire) {
                            let _ = events.send(Event::Fonts(Box::new(fonts)));
                        }
                    }
                    while !stop.load(Ordering::Acquire) {
                        match receiver.recv() {
                            Ok(Output::Stop) | Err(_) => break,
                            Ok(Output::Signal(signal)) => {
                                emit(&connection, signal).map_err(|e| e.to_string())?
                            }
                        }
                    }
                    connection.close().map_err(|e| e.to_string())?;
                    Ok(())
                })();
                if let Err(error) = result {
                    let _ = ready.try_send(Err(error.clone()));
                    stop.store(true, Ordering::Release);
                    let _ = events.send(Event::Unavailable(error));
                }
            })
            .map_err(|e| e.to_string())?;
        match started.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => {}
            result => {
                output.stopped.store(true, Ordering::Release);
                let _ = output.sender.try_send(Output::Stop);
                return Err(match result {
                    Ok(Err(error)) => error,
                    _ => "Notification D-Bus startup timed out".into(),
                });
            }
        }
        Ok((
            Self {
                output: output.clone(),
                worker: Some(worker),
            },
            output,
        ))
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.output.stopped.store(true, Ordering::Release);
        let _ = self.output.sender.try_send(Output::Stop);
        // Never block a frame waiting for a D-Bus callback. The worker closes
        // its connection when woken; process exit also ends all worker tasks.
        self.worker.take();
    }
}

fn emit(connection: &zbus::blocking::Connection, signal: Signal) -> zbus::Result<()> {
    match signal {
        Signal::Closed { sender, id, reason } => connection.emit_signal(
            Some(sender.as_str()),
            PATH,
            NAME,
            "NotificationClosed",
            &(id, reason as u32),
        ),
        Signal::Invoked {
            sender,
            id,
            key,
            token,
        } => {
            if let Some(token) = token {
                connection.emit_signal(
                    Some(sender.as_str()),
                    PATH,
                    NAME,
                    "ActivationToken",
                    &(id, token),
                )?;
            }
            connection.emit_signal(
                Some(sender.as_str()),
                PATH,
                NAME,
                "ActionInvoked",
                &(id, key),
            )
        }
    }
}

fn image_workers(
    events: Sender<Event>,
    stop: Arc<AtomicBool>,
) -> Result<mpsc::SyncSender<ImageJob>, String> {
    let (sender, receiver) = mpsc::sync_channel::<ImageJob>(8);
    let receiver = Arc::new(std::sync::Mutex::new(receiver));
    for index in 0..2 {
        let receiver = receiver.clone();
        let events = events.clone();
        let stop = stop.clone();
        std::thread::Builder::new()
            .name(format!("lingxi-notify-image-{index}"))
            .spawn(move || {
                loop {
                    let job = receiver.lock().unwrap().recv();
                    let Ok(job) = job else {
                        break;
                    };
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if let Some(icon) = job.input.load() {
                        if !stop.load(Ordering::Acquire) {
                            let _ = events.send(Event::Image {
                                id: job.id,
                                revision: job.revision,
                                icon,
                            });
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(sender)
}

struct Interface {
    events: Sender<Event>,
    pending: Arc<AtomicUsize>,
    images: mpsc::SyncSender<ImageJob>,
}
impl Interface {
    fn request(&self, command: Command) -> fdo::Result<Receipt> {
        if self.pending.fetch_add(1, Ordering::AcqRel) >= MAX_PENDING {
            self.pending.fetch_sub(1, Ordering::AcqRel);
            return Err(fdo::Error::LimitsExceeded(
                "Too many pending notifications".into(),
            ));
        }
        let (reply, receiver) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let pending = Pending {
            command,
            reply,
            cancelled: cancelled.clone(),
            _permit: Permit(self.pending.clone()),
        };
        self.events
            .send(Event::Request(pending))
            .map_err(|_| fdo::Error::Failed("Compositor is unavailable".into()))?;
        match receiver.recv_timeout(Duration::from_secs(2)) {
            Ok(result) => result.map_err(fdo::Error::Failed),
            Err(_) => {
                cancelled.store(true, Ordering::Release);
                Err(fdo::Error::Timeout("Notification request timed out".into()))
            }
        }
    }
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Interface {
    fn get_capabilities(&self) -> Vec<&str> {
        vec!["body", "actions", "icon-static"]
    }
    fn get_server_information(&self) -> (&str, &str, &str, &str) {
        ("Lingxi", "Lingxi", env!("CARGO_PKG_VERSION"), "1.2")
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<u32> {
        if expire_timeout < -1 || actions.len() % 2 != 0 || actions.len() > MAX_ACTIONS * 2 {
            return Err(fdo::Error::InvalidArgs(
                "Invalid timeout or action pairs".into(),
            ));
        }
        let sender = header
            .sender()
            .ok_or_else(|| fdo::Error::Failed("Missing D-Bus sender".into()))?
            .to_string();
        let desktop_entry = hints
            .get("desktop-entry")
            .and_then(|v| <&str>::try_from(v).ok())
            .map(|s| bounded_text(s, 256));
        let urgency = hints
            .get("urgency")
            .and_then(|v| {
                u8::try_from(v)
                    .ok()
                    .map(u32::from)
                    .or_else(|| u32::try_from(v).ok())
                    .or_else(|| i32::try_from(v).ok().and_then(|n| u32::try_from(n).ok()))
            })
            .map(|n| match n {
                0 => Urgency::Low,
                2 => Urgency::Critical,
                _ => Urgency::Normal,
            })
            .unwrap_or(Urgency::Normal);
        let mut keys = HashSet::new();
        let actions = actions
            .chunks_exact(2)
            .filter_map(|pair| {
                let key = bounded_text(&pair[0], 256);
                (!key.is_empty() && keys.insert(key.clone())).then(|| Action {
                    key,
                    label: bounded_text(&pair[1], 128),
                })
            })
            .collect();
        let receipt = self.request(Command::Notify(Request {
            sender,
            replaces_id,
            app: bounded_text(app_name, 128),
            desktop_entry: desktop_entry.clone(),
            summary: bounded_text(summary, 512),
            body: plain_body(body),
            actions,
            icon: None,
            urgency,
            expire_timeout,
            resident: hints
                .get("resident")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false),
            transient: hints
                .get("transient")
                .and_then(|v| bool::try_from(v).ok())
                .unwrap_or(false),
        }))?;
        let input = image::Input::new(app_icon, desktop_entry, hints);
        let _ = self.images.try_send(ImageJob {
            id: receipt.id,
            revision: receipt.revision,
            input,
        });
        Ok(receipt.id)
    }
    fn close_notification(&self, id: u32) -> fdo::Result<()> {
        self.request(Command::Close { id }).map(|_| ())
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn activation_token(
        emitter: &SignalEmitter<'_>,
        id: u32,
        activation_token: &str,
    ) -> zbus::Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn output_backpressure_stops_transport_instead_of_silently_losing_signals() {
        let (sender, _receiver) = mpsc::sync_channel(1);
        let sender = BusSender {
            sender,
            stopped: Arc::new(AtomicBool::new(false)),
        };
        let signal = || Signal::Closed {
            sender: ":1.1".into(),
            id: 1,
            reason: super::super::CloseReason::Dismissed,
        };
        assert!(sender.emit(signal()).is_ok());
        assert!(sender.emit(signal()).is_err());
        assert!(sender.stopped.load(Ordering::Acquire));
    }
}
