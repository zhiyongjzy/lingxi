//! Typed, bounded systemd operations. The user manager owns desktop services;
//! the system connection is read-only and is used solely by diagnostics.
use async_io::Timer;
use futures_lite::{StreamExt, future};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashMap},
    future::Future,
    time::{Duration, Instant},
};
use zbus::{
    Connection, Proxy,
    proxy::{MethodFlags, SignalStream},
    zvariant::{DynamicDeserialize, DynamicType, OwnedObjectPath, OwnedValue},
};

const DESTINATION: &str = "org.freedesktop.systemd1";
const PATH: &str = "/org/freedesktop/systemd1";
const MANAGER: &str = "org.freedesktop.systemd1.Manager";
const UNIT: &str = "org.freedesktop.systemd1.Unit";
const SERVICE: &str = "org.freedesktop.systemd1.Service";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub(crate) struct Manager {
    connection: Connection,
    writable: bool,
    address: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct UnitState {
    pub name: String,
    pub load_state: String,
    pub active_state: String,
    pub sub_state: String,
    pub unit_file_state: String,
    pub invocation: Option<String>,
    pub main_pid: u32,
    pub result: Option<String>,
    pub owner: Option<String>,
}
impl UnitState {
    pub fn terminal(&self) -> bool {
        matches!(self.active_state.as_str(), "inactive" | "failed")
    }
    pub fn owned(&self, owner: &str, invocation: Option<&str>) -> bool {
        self.owner.as_deref() == Some(owner)
            && self.invocation.as_deref().is_some_and(token)
            && invocation.is_none_or(|id| self.invocation.as_deref() == Some(id))
    }
    pub fn successful(&self) -> bool {
        self.active_state != "failed"
            && self
                .result
                .as_deref()
                .is_none_or(|value| value == "success")
    }
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct LoginSession {
    pub id: String,
    pub uid: u32,
    pub name: String,
    pub seat: String,
    pub vt: u32,
    pub kind: String,
    pub class: String,
    pub active: bool,
    pub leader: u32,
}

pub(crate) fn token(value: &str) -> bool {
    value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
fn missing(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::MethodError(name, _, _) if matches!(name.as_str(),
        "org.freedesktop.systemd1.NoSuchUnit" | "org.freedesktop.DBus.Error.UnknownObject"))
}
pub(crate) async fn bounded<T>(
    description: &str,
    timeout: Duration,
    operation: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    future::race(operation, async {
        Timer::after(timeout).await;
        Err(format!("{description} timed out"))
    })
    .await
}
fn text(values: &mut HashMap<String, OwnedValue>, name: &str) -> Option<String> {
    values
        .remove(name)
        .and_then(|value| String::try_from(value).ok())
}
fn number(values: &mut HashMap<String, OwnedValue>, name: &str) -> Option<u32> {
    values
        .remove(name)
        .and_then(|value| u32::try_from(value).ok())
}
fn invocation(values: &mut HashMap<String, OwnedValue>) -> Option<String> {
    let bytes = Vec::<u8>::try_from(values.remove("InvocationID")?).ok()?;
    (bytes.len() == 16 && bytes.iter().any(|byte| *byte != 0))
        .then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
fn decode_environment(values: Vec<String>) -> BTreeMap<String, String> {
    values
        .into_iter()
        .filter_map(|value| {
            value
                .split_once('=')
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
        })
        .collect()
}

impl Manager {
    pub async fn user() -> Result<Self, String> {
        Self::connect(true).await
    }
    pub async fn system() -> Result<Self, String> {
        Self::connect(false).await
    }
    async fn connect(writable: bool) -> Result<Self, String> {
        bounded("D-Bus connection", CALL_TIMEOUT, async {
            let builder = if writable {
                zbus::connection::Builder::session()
            } else {
                zbus::connection::Builder::system()
            }
            .map_err(|error| error.to_string())?;
            let connection = builder
                .method_timeout(CALL_TIMEOUT)
                .build()
                .await
                .map_err(|error| error.to_string())?;
            Ok(Self {
                connection,
                writable,
                address: None,
            })
        })
        .await
    }
    #[cfg(test)]
    pub async fn at(address: &str) -> Result<Self, String> {
        let connection = zbus::connection::Builder::address(address)
            .map_err(|error| error.to_string())?
            .method_timeout(CALL_TIMEOUT)
            .build()
            .await
            .map_err(|error| error.to_string())?;
        Ok(Self {
            connection,
            writable: true,
            address: Some(address.into()),
        })
    }
    pub fn user_sync() -> Result<Self, String> {
        future::block_on(Self::user())
    }
    pub fn system_sync() -> Result<Self, String> {
        future::block_on(Self::system())
    }
    pub async fn fresh(&self) -> Result<Self, String> {
        let _ = self.connection.clone().close().await;
        if let Some(address) = &self.address {
            let connection = zbus::connection::Builder::address(address.as_str())
                .map_err(|error| error.to_string())?
                .method_timeout(CALL_TIMEOUT)
                .build()
                .await
                .map_err(|error| error.to_string())?;
            Ok(Self {
                connection,
                writable: self.writable,
                address: self.address.clone(),
            })
        } else {
            Self::connect(self.writable).await
        }
    }
    fn mutation(&self) -> Result<(), String> {
        if self.writable {
            Ok(())
        } else {
            Err("System-manager diagnostics cannot modify services".into())
        }
    }
    async fn proxy(&self, path: &str, interface: &str) -> Result<Proxy<'static>, zbus::Error> {
        Proxy::new_owned(
            self.connection.clone(),
            DESTINATION.to_owned(),
            path.to_owned(),
            interface.to_owned(),
        )
        .await
    }
    async fn call<B, R>(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        body: &B,
    ) -> Result<R, zbus::Error>
    where
        B: serde::Serialize + DynamicType,
        R: for<'de> DynamicDeserialize<'de>,
    {
        self.proxy(path, interface)
            .await?
            .call_with_flags(method, MethodFlags::NoAutoStart.into(), body)
            .await?
            .ok_or_else(|| zbus::Error::Failure("D-Bus call returned no reply".into()))
    }
    async fn properties(
        &self,
        path: &str,
        interface: &str,
    ) -> Result<HashMap<String, OwnedValue>, zbus::Error> {
        self.call(path, PROPERTIES, "GetAll", &(interface,)).await
    }
    async fn property_at<T>(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Result<T, String>
    where
        T: TryFrom<OwnedValue>,
        T::Error: std::fmt::Display,
    {
        let proxy = Proxy::new_owned(
            self.connection.clone(),
            destination.to_owned(),
            path.to_owned(),
            PROPERTIES.to_owned(),
        )
        .await
        .map_err(|error| error.to_string())?;
        let value: OwnedValue = proxy
            .call_with_flags("Get", MethodFlags::NoAutoStart.into(), &(interface, name))
            .await
            .map_err(|error| error.to_string())?
            .ok_or("D-Bus property returned no reply")?;
        value
            .try_into()
            .map_err(|error| format!("Invalid {interface}.{name}: {error}"))
    }
    pub async fn unit(&self, name: &str) -> Result<Option<UnitState>, String> {
        bounded("Read systemd unit", CALL_TIMEOUT, async {
            let path: OwnedObjectPath = match self.call(PATH, MANAGER, "GetUnit", &(name,)).await {
                Ok(path) => path,
                Err(error) if missing(&error) => return Ok(None),
                Err(error) => return Err(format!("GetUnit({name}): {error}")),
            };
            // GetAll is per interface. Recheck identity after reading Service so
            // rapid restarts cannot combine one invocation with another's owner.
            for _ in 0..3 {
                let mut unit = self
                    .properties(path.as_str(), UNIT)
                    .await
                    .map_err(|error| format!("Unit({name}): {error}"))?;
                let active_state =
                    text(&mut unit, "ActiveState").ok_or("Missing unit ActiveState")?;
                let id = invocation(&mut unit);
                let mut service = if name.ends_with(".service") {
                    self.properties(path.as_str(), SERVICE)
                        .await
                        .map_err(|error| format!("Service({name}): {error}"))?
                } else {
                    HashMap::new()
                };
                let mut confirm = self
                    .properties(path.as_str(), UNIT)
                    .await
                    .map_err(|error| error.to_string())?;
                if invocation(&mut confirm) != id
                    || text(&mut confirm, "ActiveState").as_deref() != Some(&active_state)
                {
                    continue;
                }
                let environment = service
                    .remove("Environment")
                    .and_then(|value| Vec::<String>::try_from(value).ok())
                    .unwrap_or_default();
                return Ok(Some(UnitState {
                    name: name.into(),
                    active_state,
                    load_state: text(&mut unit, "LoadState").unwrap_or_default(),
                    sub_state: text(&mut unit, "SubState").unwrap_or_default(),
                    unit_file_state: text(&mut unit, "UnitFileState").unwrap_or_default(),
                    invocation: id,
                    main_pid: number(&mut service, "MainPID").unwrap_or(0),
                    result: text(&mut service, "Result"),
                    owner: decode_environment(environment).remove(super::owner::ENV),
                }));
            }
            Err(format!(
                "Unit {name} changed repeatedly while reading its identity"
            ))
        })
        .await
    }
    pub fn unit_sync(&self, name: &str) -> Result<Option<UnitState>, String> {
        future::block_on(self.unit(name))
    }
    pub async fn environment(&self) -> Result<BTreeMap<String, String>, String> {
        bounded("Read user-manager environment", CALL_TIMEOUT, async {
            let values: Vec<String> = self
                .property_at(DESTINATION, PATH, MANAGER, "Environment")
                .await?;
            Ok(decode_environment(values))
        })
        .await
    }
    pub fn environment_sync(&self) -> Result<BTreeMap<String, String>, String> {
        future::block_on(self.environment())
    }
    pub async fn set_environment(&self, values: &BTreeMap<String, String>) -> Result<(), String> {
        self.mutation()?;
        let values = values
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>();
        self.call(PATH, MANAGER, "SetEnvironment", &(values,))
            .await
            .map_err(|error| error.to_string())
    }
    pub fn set_environment_sync(&self, values: &BTreeMap<String, String>) -> Result<(), String> {
        future::block_on(self.set_environment(values))
    }
    pub async fn unset_environment(&self, names: &[&str]) -> Result<(), String> {
        self.mutation()?;
        self.call(PATH, MANAGER, "UnsetEnvironment", &(names,))
            .await
            .map_err(|error| error.to_string())
    }
    pub fn unset_environment_sync(&self, names: &[&str]) -> Result<(), String> {
        future::block_on(self.unset_environment(names))
    }
    pub async fn update_activation_environment(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        self.mutation()?;
        let proxy = Proxy::new_owned(
            self.connection.clone(),
            "org.freedesktop.DBus".to_owned(),
            "/org/freedesktop/DBus".to_owned(),
            "org.freedesktop.DBus".to_owned(),
        )
        .await
        .map_err(|error| error.to_string())?;
        proxy
            .call_with_flags::<_, _, ()>(
                "UpdateActivationEnvironment",
                MethodFlags::NoAutoStart.into(),
                &(values,),
            )
            .await
            .map_err(|error| error.to_string())?;
        Ok(())
    }
    pub fn update_activation_environment_sync(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        future::block_on(self.update_activation_environment(values))
    }
    pub async fn reload(&self) -> Result<(), String> {
        self.mutation()?;
        self.call(PATH, MANAGER, "Reload", &())
            .await
            .map_err(|error| error.to_string())
    }
    pub fn reload_sync(&self) -> Result<(), String> {
        future::block_on(self.reload())
    }
    pub async fn reset_failed(&self, name: &str) -> Result<(), String> {
        self.mutation()?;
        self.call(PATH, MANAGER, "ResetFailedUnit", &(name,))
            .await
            .map_err(|error| error.to_string())
    }
    pub fn reset_failed_sync(&self, name: &str) -> Result<(), String> {
        future::block_on(self.reset_failed(name))
    }
    pub async fn queue_start(&self, name: &str) -> Result<OwnedObjectPath, String> {
        self.mutation()?;
        self.call(PATH, MANAGER, "StartUnit", &(name, "replace"))
            .await
            .map_err(|error| format!("StartUnit({name}): {error}"))
    }
    pub async fn queue_stop(&self, name: &str) -> Result<OwnedObjectPath, String> {
        self.mutation()?;
        self.call(PATH, MANAGER, "StopUnit", &(name, "replace"))
            .await
            .map_err(|error| format!("StopUnit({name}): {error}"))
    }
    pub fn queue_stop_sync(&self, name: &str) -> Result<(), String> {
        future::block_on(self.queue_stop(name)).map(|_| ())
    }
    pub async fn stop(&self, name: &str) -> Result<(), String> {
        let mut watch = self.watch(name).await?;
        let job = self.queue_stop(name).await?;
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            match watch.next_until(deadline).await? {
                Event::Job { path, result, .. } if path == job => {
                    return if result == "done" {
                        Ok(())
                    } else {
                        Err(format!("Stop job for {name}: {result}"))
                    };
                }
                _ => {}
            }
        }
    }
    pub fn stop_sync(&self, name: &str) -> Result<(), String> {
        future::block_on(self.stop(name))
    }
    pub async fn watch(&self, name: &str) -> Result<Watch, String> {
        self.mutation()?;
        let path: OwnedObjectPath = self
            .call(PATH, MANAGER, "LoadUnit", &(name,))
            .await
            .map_err(|error| error.to_string())?;
        let manager = self
            .proxy(PATH, MANAGER)
            .await
            .map_err(|error| error.to_string())?;
        let properties = self
            .proxy(path.as_str(), PROPERTIES)
            .await
            .map_err(|error| error.to_string())?;
        // Register both streams before StartUnit/StopUnit. Fast jobs can emit
        // JobRemoved before the method reply reaches this connection.
        let canonical: String = self
            .property_at(DESTINATION, path.as_str(), UNIT, "Id")
            .await?;
        let jobs = manager
            .receive_signal_with_args("JobRemoved", &[(2, canonical.as_str())])
            .await
            .map_err(|error| error.to_string())?;
        let changes = properties
            .receive_signal("PropertiesChanged")
            .await
            .map_err(|error| error.to_string())?;
        let broker = Proxy::new_owned(
            self.connection.clone(),
            "org.freedesktop.DBus".to_owned(),
            "/org/freedesktop/DBus".to_owned(),
            "org.freedesktop.DBus".to_owned(),
        )
        .await
        .map_err(|error| error.to_string())?;
        let owners = broker
            .receive_signal_with_args("NameOwnerChanged", &[(0, DESTINATION)])
            .await
            .map_err(|error| error.to_string())?;
        let _: () = self
            .call(PATH, MANAGER, "Subscribe", &())
            .await
            .map_err(|error| error.to_string())?;
        // Keep terminal state/result readable even for a service that quits
        // immediately after READY. systemd otherwise may collect the unit.
        let _: () = self
            .call(PATH, MANAGER, "RefUnit", &(name,))
            .await
            .map_err(|error| error.to_string())?;
        Ok(Watch {
            jobs,
            changes,
            owners,
            connection: self.connection.clone(),
            manager,
            name: name.into(),
        })
    }
    pub fn watch_sync(&self, name: &str) -> Result<Watch, String> {
        future::block_on(self.watch(name))
    }
    pub async fn login_session(&self, id: &str) -> Result<LoginSession, String> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return Err("Invalid logind session ID".into());
        }
        bounded("Read logind session", CALL_TIMEOUT, async {
            let proxy = Proxy::new_owned(
                self.connection.clone(),
                "org.freedesktop.login1".to_owned(),
                "/org/freedesktop/login1".to_owned(),
                "org.freedesktop.login1.Manager".to_owned(),
            )
            .await
            .map_err(|error| error.to_string())?;
            let path: OwnedObjectPath = proxy
                .call_with_flags("GetSession", MethodFlags::NoAutoStart.into(), &(id,))
                .await
                .map_err(|error| error.to_string())?
                .ok_or("Missing logind reply")?;
            let interface = "org.freedesktop.login1.Session";
            let user: (u32, OwnedObjectPath) = self
                .property_at("org.freedesktop.login1", path.as_str(), interface, "User")
                .await?;
            let seat: (String, OwnedObjectPath) = self
                .property_at("org.freedesktop.login1", path.as_str(), interface, "Seat")
                .await?;
            Ok(LoginSession {
                id: id.into(),
                uid: user.0,
                seat: seat.0,
                name: self
                    .property_at("org.freedesktop.login1", path.as_str(), interface, "Name")
                    .await?,
                vt: self
                    .property_at("org.freedesktop.login1", path.as_str(), interface, "VTNr")
                    .await?,
                kind: self
                    .property_at("org.freedesktop.login1", path.as_str(), interface, "Type")
                    .await?,
                class: self
                    .property_at("org.freedesktop.login1", path.as_str(), interface, "Class")
                    .await?,
                active: self
                    .property_at("org.freedesktop.login1", path.as_str(), interface, "Active")
                    .await?,
                leader: self
                    .property_at("org.freedesktop.login1", path.as_str(), interface, "Leader")
                    .await?,
            })
        })
        .await
    }
    pub fn login_session_sync(&self, id: &str) -> Result<LoginSession, String> {
        future::block_on(self.login_session(id))
    }
    pub fn portal_property_sync(&self, name: &str) -> Result<u32, String> {
        future::block_on(self.property_at(
            "org.freedesktop.portal.Desktop",
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.ScreenCast",
            name,
        ))
    }
    pub fn notification_owner_sync(&self) -> Result<u32, String> {
        future::block_on(async {
            let proxy = Proxy::new_owned(
                self.connection.clone(),
                "org.freedesktop.DBus".to_owned(),
                "/org/freedesktop/DBus".to_owned(),
                "org.freedesktop.DBus".to_owned(),
            )
            .await
            .map_err(|error| error.to_string())?;
            proxy
                .call_with_flags(
                    "GetConnectionUnixProcessID",
                    MethodFlags::NoAutoStart.into(),
                    &(crate::notifications::bus::NAME,),
                )
                .await
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "Missing notification owner reply".into())
        })
    }
}

#[derive(Debug)]
pub(crate) enum Event {
    Job {
        path: OwnedObjectPath,
        unit: String,
        result: String,
    },
    Changed,
    ManagerChanged,
}
pub(crate) struct Watch {
    jobs: SignalStream<'static>,
    changes: SignalStream<'static>,
    owners: SignalStream<'static>,
    connection: Connection,
    manager: Proxy<'static>,
    name: String,
}
impl Drop for Watch {
    fn drop(&mut self) {
        let manager = self.manager.clone();
        let name = self.name.clone();
        // Disconnect also releases references. A detached unref avoids holding
        // already stopped Portal units for the remaining desktop lifetime.
        self.connection
            .executor()
            .spawn(
                async move {
                    let _ = manager
                        .call_with_flags::<_, _, ()>(
                            "UnrefUnit",
                            MethodFlags::NoAutoStart.into(),
                            &(name,),
                        )
                        .await;
                },
                "lingxi-systemd-unref",
            )
            .detach();
    }
}
impl Watch {
    pub async fn next(&mut self) -> Result<Event, String> {
        let jobs = &mut self.jobs;
        let changes = &mut self.changes;
        let owners = &mut self.owners;
        future::race(
            async {
                let message = jobs.next().await.ok_or("Systemd job stream closed")?;
                let (_, path, unit, result): (u32, OwnedObjectPath, String, String) = message
                    .body()
                    .deserialize()
                    .map_err(|error| error.to_string())?;
                Ok(Event::Job { path, unit, result })
            },
            future::race(
                async {
                    changes
                        .next()
                        .await
                        .ok_or("Systemd property stream closed")?;
                    Ok(Event::Changed)
                },
                future::race(
                    async {
                        owners.next().await.ok_or("Systemd owner stream closed")?;
                        Ok(Event::ManagerChanged)
                    },
                    async {
                        self.connection.closed().await;
                        Err("D-Bus connection closed".into())
                    },
                ),
            ),
        )
        .await
    }
    pub async fn next_until(&mut self, deadline: Instant) -> Result<Event, String> {
        bounded(
            "Wait for systemd job",
            deadline.saturating_duration_since(Instant::now()),
            self.next(),
        )
        .await
    }
}

#[cfg(test)]
mod tests;
