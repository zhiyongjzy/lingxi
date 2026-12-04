//! Application regression in a private compositor, profile and process group.
use super::*;
use std::os::unix::{fs::DirBuilderExt, process::CommandExt};

struct FirefoxTrial {
    child: std::process::Child,
    directory: std::path::PathBuf,
}
impl Drop for FirefoxTrial {
    fn drop(&mut self) {
        // SAFETY: spawn created a private group with the owned child's PID.
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGTERM) };
        let _ = self.child.wait();
    }
}
fn settle(h: &mut Harness, millis: u64) {
    let end = Instant::now() + Duration::from_millis(millis);
    while Instant::now() < end {
        h.request(Request::Sync);
        for output in h.state.space.outputs() {
            crate::renderer::scene::send_frames(&h.state, output);
        }
        h.display.flush_clients().unwrap();
        std::thread::sleep(Duration::from_millis(10));
    }
}
fn click(h: &mut Harness, x: f64, y: f64) {
    let delta = Point::from((x, y)) - h.state.pointer_location;
    motion(h, delta.x, delta.y);
    settle(h, 150);
    button(h, 0x110, true);
    settle(h, 100);
    button(h, 0x110, false);
    settle(h, 400);
}

#[test]
#[ignore = "requires existing Firefox and offscreen EGL; set FIREFOX_TEST_BINARY"]
fn firefox_floating_menu_settings_application_trial() {
    let binary = std::env::var("FIREFOX_TEST_BINARY").expect("set FIREFOX_TEST_BINARY");
    let directory = std::env::temp_dir().join(format!(
        "lingxi-firefox-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let profile = directory.join("profile");
    std::fs::create_dir(&profile).unwrap();
    std::fs::write(
        profile.join("user.js"),
        r#"
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.tabs.warnOnClose", false);
user_pref("gfx.webrender.software", true);
user_pref("gfx.webrender.compositor", false);
user_pref("widget.wayland.fractional-scale.enabled", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.enabled", false);
user_pref("app.normandy.enabled", false);
user_pref("app.update.auto", false);
"#,
    )
    .unwrap();
    let page = directory.join("page.html");
    std::fs::write(
        &page,
        "<!doctype html><title>Lingxi offline menu trial</title><h1>Menu trial</h1>",
    )
    .unwrap();
    let mut h = Harness::new();
    let socket = directory.join("wayland-test");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    h.listener = Some(listener);
    h.state.wayland_socket = Some(socket.clone().into_os_string());
    let child = std::process::Command::new(binary)
        .args(["--no-remote", "--new-instance", "--profile"])
        .arg(&profile)
        .arg(format!("file://{}", page.display()))
        .env("WAYLAND_DISPLAY", &socket)
        .env("MOZ_ENABLE_WAYLAND", "1")
        .env("WAYLAND_DEBUG", "1")
        .env("XDG_RUNTIME_DIR", &directory)
        .env("XDG_CURRENT_DESKTOP", "Lingxi")
        .env("XDG_CONFIG_HOME", directory.join("config"))
        .env("XDG_CACHE_HOME", directory.join("cache"))
        .env("XDG_DATA_HOME", directory.join("data"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/does/not/exist")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::fs::File::create(directory.join("stderr.log")).unwrap())
        .process_group(0)
        .spawn()
        .unwrap();
    let trial = FirefoxTrial { child, directory };
    println!("FIREFOX_TRIAL_DIR={}", trial.directory.display());
    settle(&mut h, 6000);
    let window = h
        .state
        .by_surface
        .values()
        .find(|r| r.mapped)
        .expect("Firefox must map")
        .window
        .clone();
    h.state.set_window_floating(&window, true, true);
    h.state.set_floating_geo(
        &window,
        WindowGeometry {
            x: 220.0,
            y: 80.0,
            width: 800.0,
            height: 600.0,
        },
        true,
    );
    settle(&mut h, 1500);
    capture_scene(&h, &trial.directory.join("window.ppm"));
    let geo = h.state.window_screen_geometry(&window);
    println!("WINDOW={geo:?} BUFFER={:?}", window.bbox());
    click(
        &mut h,
        (geo.loc.x + geo.size.w - 24) as f64,
        (geo.loc.y + 64) as f64,
    );
    capture_scene(&h, &trial.directory.join("menu.ppm"));
    let root = window.toplevel().unwrap().wl_surface();
    for (popup, offset) in PopupManager::popups_for_surface(root) {
        println!("POPUP={:?} OFFSET={offset:?}", popup.geometry());
    }
    println!(
        "GRAB={} POINTER={:?}",
        h.state.popups.is_grabbed(),
        h.state.seat.get_pointer().unwrap().current_focus()
    );
    let coords = std::env::var("FIREFOX_TEST_SETTINGS_POINT").unwrap_or_else(|_| "800,597".into());
    let coords: Vec<f64> = coords.split(',').map(|v| v.parse().unwrap()).collect();
    println!(
        "SETTINGS_HIT={:?}",
        h.state.surface_under((coords[0], coords[1]).into())
    );
    click(&mut h, coords[0], coords[1]);
    settle(&mut h, 2000);
    capture_scene(&h, &trial.directory.join("settings.ppm"));
    let title = smithay::wayland::compositor::with_states(root, |states| {
        states
            .data_map
            .get::<smithay::wayland::shell::xdg::XdgToplevelSurfaceData>()
            .unwrap()
            .lock()
            .unwrap()
            .title
            .clone()
    });
    println!("FINAL_TITLE={title:?}");
    assert!(
        title.is_some_and(|s| s.contains("Settings") || s.contains("设置")),
        "Settings menu action did not open the page"
    );
}
