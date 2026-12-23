//! Keep the PAM lifetime coupled to the owned user service. systemd owns the
//! compositor process; this unprivileged bridge watches its D-Bus lifecycle.
use super::{
    owner,
    signal::StopSignal,
    systemd::{self, Event, Manager, UnitState, Watch},
};
use async_io::Timer;
use futures_lite::future;
use lingxi_login_protocol::{SessionEvent, channel::Channel};
use std::{
    fs,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::net::UnixStream,
    },
    time::{Duration, Instant},
};

const UNIT: &str = "lingxi.service";
const START_TIMEOUT: Duration = Duration::from_secs(70);
const RECONNECT_TIMEOUT: Duration = Duration::from_secs(10);

fn owns(state: &UnitState, owner: Option<&str>, invocation: Option<&str>) -> bool {
    state.invocation.as_deref().is_some_and(systemd::token)
        && state.owner.as_deref() == owner
        && invocation.is_none_or(|id| state.invocation.as_deref() == Some(id))
}

pub fn stop_owned(owner: &str, invocation: Option<&str>) -> Result<(), String> {
    if !systemd::token(owner) || invocation.is_some_and(|value| !systemd::token(value)) {
        return Err("Invalid login ownership token".into());
    }
    future::block_on(async {
        let manager = Manager::user().await?;
        let state = manager.unit(UNIT).await?;
        if let Some(state) = &state {
            if !state.terminal() && !state.owned(owner, invocation) {
                return Ok(());
            }
            if !state.terminal() {
                manager.stop(UNIT).await?;
            }
        }
        // A new login may have started after the stop job. Never remove its
        // owner marker or environment, even when it reuses this service name.
        if manager
            .unit(UNIT)
            .await?
            .is_some_and(|state| !state.terminal())
        {
            return Ok(());
        }
        if owner::remove(&owner::runtime()?, owner)? {
            manager.reload().await?;
        }
        if manager
            .environment()
            .await?
            .get(owner::ENV)
            .is_some_and(|value| value == owner)
        {
            manager.unset_environment(&[owner::ENV]).await?;
        }
        Ok(())
    })
}

struct Lease {
    owner: Option<String>,
    invocation: Option<String>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let result =
            if let Some(owner) = &self.owner {
                stop_owned(owner, self.invocation.as_deref())
            } else if let Some(invocation) = &self.invocation {
                future::block_on(async {
                    let manager = Manager::user().await?;
                    if manager.unit(UNIT).await?.is_some_and(|state| {
                        !state.terminal() && owns(&state, None, Some(invocation))
                    }) {
                        manager.stop(UNIT).await?;
                    }
                    Ok(())
                })
            } else {
                Ok(())
            };
        if let Err(error) = result {
            tracing::warn!(%error, "Owned session cleanup could not finish");
        }
    }
}

enum Wake {
    Event(Event),
    Lost(String),
    Cancel,
    Deadline,
}
async fn next(watch: &mut Watch, signal: &StopSignal, deadline: Option<Instant>) -> Wake {
    future::race(
        async {
            match watch.next().await {
                Ok(event) => Wake::Event(event),
                Err(error) => Wake::Lost(error),
            }
        },
        future::race(
            async {
                match signal.wait().await {
                    Ok(()) => Wake::Cancel,
                    Err(error) => Wake::Lost(error),
                }
            },
            async {
                if let Some(deadline) = deadline {
                    Timer::at(deadline).await;
                } else {
                    future::pending::<()>().await;
                }
                Wake::Deadline
            },
        ),
    )
    .await
}

async fn reconnect(
    manager: &mut Manager,
    watch: &mut Watch,
    signal: &StopSignal,
    lease: &Lease,
    job_done: &mut bool,
) -> Result<Option<UnitState>, String> {
    let deadline = Instant::now() + RECONNECT_TIMEOUT;
    let mut last_error = "D-Bus disconnected".to_owned();
    while Instant::now() < deadline {
        let result = future::race(
            systemd::bounded(
                "Reconnect user manager",
                deadline.saturating_duration_since(Instant::now()),
                async {
                    let manager = manager.fresh().await?;
                    // Subscribe before the new snapshot so a completion cannot fall
                    // between reading an activating unit and installing its watches.
                    let watch = manager.watch(UNIT).await?;
                    let state = manager.unit(UNIT).await?;
                    Ok((manager, watch, state))
                },
            ),
            async {
                signal.wait().await?;
                Err("Login session launcher stopped".into())
            },
        )
        .await;
        match result {
            Ok((restored_manager, restored_watch, state)) => {
                if state.as_ref().is_some_and(|state| {
                    !state.terminal()
                        && !owns(state, lease.owner.as_deref(), lease.invocation.as_deref())
                }) {
                    return Err("Service ownership changed while reconnecting".into());
                }
                // The old connection may have lost JobRemoved. An active or
                // completed invocation supplies the missing startup outcome.
                if !*job_done
                    && state.as_ref().is_some_and(|state| {
                        state.active_state == "active"
                            || (state.terminal() && state.invocation.is_some())
                    })
                {
                    *job_done = true;
                }
                *manager = restored_manager;
                *watch = restored_watch;
                return Ok(state);
            }
            Err(error) if error == "Login session launcher stopped" => return Err(error),
            Err(error) => last_error = error,
        }
        future::race(
            async {
                Timer::after(Duration::from_millis(250)).await;
                Ok(())
            },
            async {
                signal.wait().await?;
                Err::<(), String>("Login session launcher stopped".into())
            },
        )
        .await?;
    }
    Err(format!("User manager did not recover: {last_error}"))
}

pub fn start_service(mut manager: Manager) -> Result<(), String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let runtime = owner::runtime()?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(runtime.join("lingxi-session-start.lock"))
        .map_err(|error| error.to_string())?;
    if !lock.metadata().is_ok_and(|metadata| {
        metadata.is_file()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0
    }) || unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0
    {
        return Err("Another Lingxi session launcher is active".into());
    }
    if manager
        .unit_sync(UNIT)?
        .is_some_and(|state| !state.terminal())
    {
        return Err("The Lingxi service is already active".into());
    }
    let owner = std::env::var(owner::ENV).ok();
    if owner.is_none() && owner::existing(&runtime)?.is_some() {
        return Err("The login manager is still cleaning its previous instance".into());
    }
    let mut channel = match &owner {
        Some(owner) => {
            if !systemd::token(owner) || std::env::var("LINGXI_LOGIN_FD").as_deref() != Ok("3") {
                return Err("Invalid private login session context".into());
            }
            if unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err("Missing private login session channel".into());
            }
            let stream = unsafe { UnixStream::from_raw_fd(3) };
            let mut bus =
                Channel::<SessionEvent, ()>::new(stream).map_err(|error| error.to_string())?;
            bus.send(SessionEvent::Prepared {
                owner: owner.clone(),
                session: std::env::var("XDG_SESSION_ID")
                    .map_err(|_| "Missing PAM login identity")?,
                uid: unsafe { libc::geteuid() },
            })
            .map_err(|error| error.to_string())?;
            Some(bus)
        }
        None => None,
    };
    let mut lease = Lease {
        owner,
        invocation: None,
    };
    let signal = StopSignal::new()?;
    let result = future::block_on(async {
        if let Some(owner) = &lease.owner {
            owner::install(&runtime, owner)?;
            manager.reload().await?;
        }
        let mut watch = manager.watch(UNIT).await?;
        let job = manager.queue_start(UNIT).await?;
        let deadline = Instant::now() + START_TIMEOUT;
        let mut job_done = false;
        let mut announced = false;
        loop {
            let state = match manager.unit(UNIT).await {
                Ok(state) => state,
                Err(error) => {
                    tracing::warn!(%error, "User-manager snapshot interrupted");
                    reconnect(&mut manager, &mut watch, &signal, &lease, &mut job_done).await?
                }
            };
            if let Some(state) = &state {
                if !state.terminal()
                    && !owns(state, lease.owner.as_deref(), lease.invocation.as_deref())
                {
                    return Err("The Lingxi service no longer belongs to this login".into());
                }
                if state.invocation.as_deref().is_some_and(systemd::token)
                    && state.owner.as_deref() == lease.owner.as_deref()
                {
                    if let Some(invocation) = &lease.invocation {
                        if state.invocation.as_deref() != Some(invocation) && !state.terminal() {
                            return Err(
                                "A different Lingxi invocation replaced this desktop".into()
                            );
                        }
                    } else {
                        lease.invocation = state.invocation.clone();
                    }
                }
                if job_done && state.terminal() {
                    return if state.successful() {
                        Ok(())
                    } else {
                        Err(format!(
                            "Lingxi desktop failed: {}",
                            state.result.as_deref().unwrap_or("unknown")
                        ))
                    };
                }
                if job_done && !announced && state.active_state == "active" {
                    let invocation = lease
                        .invocation
                        .clone()
                        .ok_or("Ready service has no invocation identity")?;
                    if let Some(channel) = &mut channel {
                        channel
                            .send(SessionEvent::Started { invocation })
                            .map_err(|_| "Login worker disconnected")?;
                        channel.flush().map_err(|_| "Login worker disconnected")?;
                    }
                    announced = true;
                }
            } else if job_done && lease.invocation.is_some() {
                return Ok(());
            }
            let wake = match next(&mut watch, &signal, (!announced).then_some(deadline)).await {
                Wake::Lost(error) => {
                    tracing::warn!(%error, "User-manager connection interrupted");
                    Wake::Event(Event::ManagerChanged)
                }
                other => other,
            };
            match wake {
                Wake::Event(Event::Job { path, unit, result }) if path == job && unit == UNIT => {
                    if result != "done" {
                        return Err(format!("Lingxi start job failed: {result}"));
                    }
                    job_done = true;
                }
                Wake::Event(Event::ManagerChanged) => {
                    reconnect(&mut manager, &mut watch, &signal, &lease, &mut job_done).await?;
                }
                Wake::Event(_) => {}
                Wake::Lost(error) => return Err(error),
                Wake::Cancel => return Err("Login session launcher stopped".into()),
                Wake::Deadline => return Err("Managed login service did not start".into()),
            }
        }
    });
    drop(lease);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cleanup_accepts_only_the_exact_owner_and_invocation() {
        let state = UnitState {
            owner: Some("b".repeat(32)),
            invocation: Some("a".repeat(32)),
            ..Default::default()
        };
        assert!(owns(&state, Some(&"b".repeat(32)), Some(&"a".repeat(32))));
        assert!(!owns(&state, Some(&"b".repeat(32)), Some(&"c".repeat(32))));
        assert!(!owns(&state, Some(&"c".repeat(32)), None));
        assert!(!owns(&state, None, None));
        assert!(stop_owned("all", None).is_err());
    }
    #[test]
    fn starting_service_with_no_pid_has_a_scoped_owner() {
        let state = UnitState {
            owner: Some("b".repeat(32)),
            invocation: Some("a".repeat(32)),
            main_pid: 0,
            active_state: "activating".into(),
            ..Default::default()
        };
        assert!(owns(&state, Some(&"b".repeat(32)), None));
        assert!(!owns(&state, Some(&"c".repeat(32)), None));
    }
}
