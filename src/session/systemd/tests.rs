use super::*;
use crate::session::test_support::{Behaviour, FakeSystemd, PrivateBus};

fn fixture() -> FakeSystemd {
    FakeSystemd::isolated()
}
#[test]
fn fast_start_job_signal_is_observed_even_before_the_method_reply() {
    let server = fixture();
    future::block_on(async {
        let manager = Manager::at(server.address()).await.unwrap();
        let mut watch = manager.watch("lingxi.service").await.unwrap();
        let job = manager.queue_start("lingxi.service").await.unwrap();
        loop {
            if let Event::Job { path, result, .. } = watch
                .next_until(Instant::now() + Duration::from_secs(2))
                .await
                .unwrap()
            {
                if path == job {
                    assert_eq!(result, "done");
                    break;
                }
            }
        }
        let state = manager.unit("lingxi.service").await.unwrap().unwrap();
        assert_eq!(state.active_state, "active");
        assert_eq!(
            state.invocation.as_deref(),
            Some("0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a0a")
        );
        manager.stop("lingxi.service").await.unwrap();
        assert!(
            manager
                .unit("lingxi.service")
                .await
                .unwrap()
                .unwrap()
                .terminal()
        );
    });
}
#[test]
fn start_failure_is_reported_by_the_job_and_the_service() {
    let server = fixture();
    server.set_behaviour(Behaviour {
        fail_start: true,
        ..Default::default()
    });
    future::block_on(async {
        let manager = Manager::at(server.address()).await.unwrap();
        let mut watch = manager.watch("lingxi.service").await.unwrap();
        let job = manager.queue_start("lingxi.service").await.unwrap();
        loop {
            if let Event::Job { path, result, .. } = watch
                .next_until(Instant::now() + Duration::from_secs(2))
                .await
                .unwrap()
            {
                if path == job {
                    assert_eq!(result, "failed");
                    break;
                }
            }
        }
        assert!(
            !manager
                .unit("lingxi.service")
                .await
                .unwrap()
                .unwrap()
                .successful()
        );
    });
}
#[test]
fn a_wait_with_no_completion_has_a_bounded_deadline() {
    let server = fixture();
    server.set_behaviour(Behaviour {
        hang: true,
        ..Default::default()
    });
    future::block_on(async {
        let manager = Manager::at(server.address()).await.unwrap();
        let mut watch = manager.watch("lingxi.service").await.unwrap();
        manager.queue_start("lingxi.service").await.unwrap();
        let result = watch
            .next_until(Instant::now() + Duration::from_millis(30))
            .await;
        assert!(result.unwrap_err().contains("timed out"));
    });
}
#[test]
fn manager_environment_preserves_literal_values_and_removes_only_named_keys() {
    let server = fixture();
    future::block_on(async {
        let manager = Manager::at(server.address()).await.unwrap();
        let values = BTreeMap::from([
            ("WAYLAND_DISPLAY".into(), "wayland name;$literal".into()),
            ("KEEP".into(), "yes".into()),
        ]);
        manager.set_environment(&values).await.unwrap();
        assert_eq!(manager.environment().await.unwrap(), values);
        manager
            .unset_environment(&["WAYLAND_DISPLAY"])
            .await
            .unwrap();
        assert_eq!(
            manager.environment().await.unwrap(),
            BTreeMap::from([("KEEP".into(), "yes".into())])
        );
    });
}
#[test]
fn a_diagnostic_system_connection_refuses_mutations() {
    let server = fixture();
    future::block_on(async {
        let mut manager = Manager::at(server.address()).await.unwrap();
        manager.writable = false;
        assert!(manager.unit("lingxi.service").await.unwrap().is_some());
        assert!(
            manager
                .queue_start("lingxi.service")
                .await
                .unwrap_err()
                .contains("cannot modify")
        );
        assert!(
            manager
                .reload()
                .await
                .unwrap_err()
                .contains("cannot modify")
        );
    });
}
#[test]
fn queries_do_not_auto_activate_an_absent_manager() {
    let bus = PrivateBus::with_activatable("org.freedesktop.systemd1");
    future::block_on(async {
        let manager = Manager::at(&bus.address).await.unwrap();
        let error = manager.unit("lingxi.service").await.unwrap_err();
        assert!(
            error.contains("ServiceUnknown") || error.contains("NameHasNoOwner"),
            "{error}"
        );
        assert!(!bus.root.join("activated").exists());
    });
}
#[test]
fn portal_capability_queries_do_not_activate_a_service() {
    let bus = PrivateBus::with_activatable("org.freedesktop.portal.Desktop");
    let manager = future::block_on(Manager::at(&bus.address)).unwrap();
    assert!(
        manager
            .portal_property_sync("AvailableSourceTypes")
            .is_err()
    );
    assert!(!bus.root.join("activated").exists());
}
#[test]
fn a_closed_connection_wakes_the_watch_and_can_be_replaced() {
    let server = fixture();
    future::block_on(async {
        let manager = Manager::at(server.address()).await.unwrap();
        let mut watch = manager.watch("lingxi.service").await.unwrap();
        manager.connection.clone().close().await.unwrap();
        assert!(
            watch
                .next_until(Instant::now() + Duration::from_secs(1))
                .await
                .is_err()
        );
        let fresh = manager.fresh().await.unwrap();
        assert!(fresh.unit("lingxi.service").await.unwrap().is_some());
    });
}
#[test]
#[ignore = "requires a running user systemd; uses unique private units, no desktop target or environment changes"]
fn real_user_manager_keeps_a_private_unit_observable_through_exit() {
    use std::path::PathBuf;
    struct UnitFile {
        name: String,
        path: PathBuf,
    }
    impl Drop for UnitFile {
        fn drop(&mut self) {
            if let Ok(manager) = Manager::user_sync() {
                if manager
                    .unit_sync(&self.name)
                    .ok()
                    .flatten()
                    .is_some_and(|state| !state.terminal())
                {
                    let _ = manager.stop_sync(&self.name);
                }
                let _ = std::fs::remove_file(&self.path);
                let _ = manager.reload_sync();
            }
        }
    }
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!(
        "lingxi-dbus-regression-{}-{nonce}.service",
        std::process::id()
    );
    let runtime = crate::session::owner::runtime().unwrap();
    let directory = runtime.join("systemd/user");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join(&name);
    assert!(!path.exists());
    std::fs::write(&path, "[Service]\nType=exec\nExecStart=/usr/bin/sleep 0.25\nEnvironment=LINGXI_LOGIN_OWNER=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n").unwrap();
    let _file = UnitFile {
        name: name.clone(),
        path,
    };
    future::block_on(async {
        let manager = Manager::user().await.unwrap();
        let before = manager.environment().await.unwrap();
        let desktop = manager.unit("lingxi.service").await.unwrap();
        manager.reload().await.unwrap();
        // A definition on disk is not necessarily a loaded unit. This is the
        // state of the installed desktop service on its first cold-boot login.
        assert!(manager.unit(&name).await.unwrap().is_none());
        let mut watch = manager.watch(&name).await.unwrap();
        assert_eq!(
            manager.unit(&name).await.unwrap().unwrap().load_state,
            "loaded"
        );
        let job = manager.queue_start(&name).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut completed = false;
        loop {
            if completed {
                let state = manager
                    .unit(&name)
                    .await
                    .unwrap()
                    .expect("RefUnit keeps the unit loaded");
                assert_eq!(
                    state.owner.as_deref(),
                    Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
                );
                if state.terminal() {
                    assert!(state.successful());
                    break;
                }
            }
            if let Event::Job { path, result, .. } = watch.next_until(deadline).await.unwrap() {
                if path == job {
                    assert_eq!(result, "done");
                    completed = true;
                }
            }
        }
        assert_eq!(manager.environment().await.unwrap(), before);
        assert_eq!(
            manager
                .unit("lingxi.service")
                .await
                .unwrap()
                .and_then(|state| state.invocation),
            desktop.and_then(|state| state.invocation)
        );
    });
}
