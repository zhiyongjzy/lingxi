//! On-demand Linux backlight control, using logind's unprivileged session API.
//! Only the media worker calls this module; it never subscribes or polls idle devices.
use super::{Brightness, Failure, Job, Operation};
use async_io::Timer;
use futures_lite::future;
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant},
};
use zbus::{Connection, proxy::CacheProperties, zvariant::OwnedObjectPath};

const LOGIN: &str = "org.freedesktop.login1";
const SESSION: &str = "org.freedesktop.login1.Session";
// logind resolves this to the caller's session, or its user's graphical session
// when the compositor is a systemd user service outside the PAM session scope.
const AUTO_SESSION: &str = "/org/freedesktop/login1/session/auto";

pub(super) struct Controller {
    root: PathBuf,
    connection: Option<Connection>,
}
impl Controller {
    pub fn new() -> Self {
        Self {
            root: "/sys/class/backlight".into(),
            connection: None,
        }
    }
    pub fn adjust(
        &mut self,
        job: Job,
        stop: &AtomicBool,
        generation: &AtomicU64,
        timeout: Duration,
    ) -> Result<Brightness, Failure> {
        let cancelled =
            || stop.load(Ordering::Acquire) || generation.load(Ordering::Acquire) != job.generation;
        if cancelled() {
            return Err(Failure::Cancelled);
        }
        let Operation::Brightness { steps, percent } = job.operation else {
            return Err(Failure::Unavailable("Not a backlight operation".into()));
        };
        // An empty directory returns here: no bus connection or hardware write.
        let device = discover(&self.root)?;
        let value = adjusted(device.current, device.maximum, steps, percent)?;
        let result = async_io::block_on(future::race(
            async {
                let connection = if let Some(connection) = &self.connection {
                    connection.clone()
                } else {
                    let connection = zbus::connection::Builder::system()
                        .map_err(bus_error)?
                        .method_timeout(timeout)
                        .build()
                        .await
                        .map_err(bus_error)?;
                    self.connection = Some(connection.clone());
                    connection
                };
                let session: zbus::Proxy<'_> = zbus::proxy::Builder::new(&connection)
                    .destination(LOGIN)
                    .map_err(bus_error)?
                    .path(AUTO_SESSION)
                    .map_err(bus_error)?
                    .interface(SESSION)
                    .map_err(bus_error)?
                    .cache_properties(CacheProperties::No)
                    .build()
                    .await
                    .map_err(bus_error)?;
                let active: bool = session.get_property("Active").await.map_err(bus_error)?;
                let remote: bool = session.get_property("Remote").await.map_err(bus_error)?;
                let user: (u32, OwnedObjectPath) =
                    session.get_property("User").await.map_err(bus_error)?;
                let seat: (String, OwnedObjectPath) =
                    session.get_property("Seat").await.map_err(bus_error)?;
                // SAFETY: geteuid only reads the current process identity.
                if !active || remote || user.0 != unsafe { libc::geteuid() } || seat.0.is_empty() {
                    return Err(Failure::Unavailable(
                        "Brightness control requires an active local session owned by this user"
                            .into(),
                    ));
                }
                if cancelled() {
                    return Err(Failure::Cancelled);
                }
                let _: () = session
                    .call("SetBrightness", &("backlight", device.name.as_str(), value))
                    .await
                    .map_err(bus_error)?;
                if cancelled() {
                    return Err(Failure::Cancelled);
                }
                let actual = read_number(&device.path.join("brightness"))?;
                if actual > device.maximum {
                    return Err(Failure::Unavailable("Invalid backlight readback".into()));
                }
                Ok(Brightness {
                    percent: percentage(actual, device.maximum),
                    device: device.name,
                })
            },
            async {
                let deadline = Instant::now() + timeout;
                loop {
                    if cancelled() {
                        return Err(Failure::Cancelled);
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(Failure::Unavailable("Backlight control timed out".into()));
                    }
                    Timer::after(remaining.min(Duration::from_millis(10))).await;
                }
            },
        ));
        if result.is_err() {
            // Reconnect on a subsequent user action; there is no retry timer.
            self.connection = None;
        }
        result
    }
}

struct Device {
    name: String,
    path: PathBuf,
    maximum: u32,
    current: u32,
}
fn discover(root: &Path) -> Result<Device, Failure> {
    let entries = std::fs::read_dir(root).map_err(|error| {
        Failure::Unavailable(format!("Cannot discover backlight devices: {error}"))
    })?;
    let mut devices = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| Failure::Unavailable(error.to_string()))?;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let (Ok(maximum), Ok(current)) = (
            read_number(&path.join("max_brightness")),
            read_number(&path.join("brightness")),
        ) else {
            continue;
        };
        if maximum == 0 || current > maximum {
            continue;
        }
        let status = std::fs::read_to_string(path.join("device/status")).unwrap_or_default();
        if status.trim() == "disconnected" {
            continue;
        }
        let kind = std::fs::read_to_string(path.join("type")).unwrap_or_default();
        let rank = match kind.trim() {
            "raw" => 0,
            "platform" => 1,
            "firmware" => 2,
            _ => 3,
        };
        devices.push((
            status.trim() != "connected",
            rank,
            Device {
                name,
                path,
                maximum,
                current,
            },
        ));
    }
    // Prefer a connected panel and the native driver, with stable ordering.
    devices.sort_by(|a, b| (a.0, a.1, &a.2.name).cmp(&(b.0, b.1, &b.2.name)));
    devices
        .into_iter()
        .next()
        .map(|(_, _, device)| device)
        .ok_or_else(|| Failure::Unavailable("No usable system backlight device".into()))
}
fn read_number(path: &Path) -> Result<u32, Failure> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(65).read_to_string(&mut text))
        .map_err(|error| Failure::Unavailable(format!("Cannot read backlight state: {error}")))?;
    if text.len() > 64 {
        return Err(Failure::Unavailable("Invalid backlight attribute".into()));
    }
    text.trim()
        .parse()
        .map_err(|_| Failure::Unavailable("Invalid backlight attribute".into()))
}
fn adjusted(current: u32, maximum: u32, steps: i32, percent: u16) -> Result<u32, Failure> {
    if maximum == 0 || current > maximum || !(1..=20).contains(&percent) {
        return Err(Failure::Unavailable(
            "Invalid backlight range or step".into(),
        ));
    }
    let step = ((u64::from(maximum) * u64::from(percent) + 50) / 100).max(1) as i64;
    let minimum = u64::from(maximum).div_ceil(100).max(1) as i64;
    let current = i64::from(current).max(minimum);
    Ok((current + step * i64::from(steps)).clamp(minimum, i64::from(maximum)) as u32)
}
fn percentage(value: u32, maximum: u32) -> u16 {
    ((u64::from(value) * 100 + u64::from(maximum) / 2) / u64::from(maximum)) as u16
}
fn bus_error(error: zbus::Error) -> Failure {
    Failure::Unavailable(format!("Backlight logind request failed: {error}"))
}

#[cfg(test)]
#[path = "backlight_tests.rs"]
mod tests;
