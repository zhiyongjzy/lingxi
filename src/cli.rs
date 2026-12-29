//! Command-line parsing without creating a display, seat or renderer.
use std::{path::PathBuf, time::Duration};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Backend {
    Auto,
    Winit,
    Drm,
    Headless,
}
#[derive(Debug)]
pub struct Options {
    pub backend: Backend,
    pub config: Option<PathBuf>,
    pub no_autostart: bool,
    pub session: bool,
    pub check_config: bool,
    pub list_keybinds: bool,
    pub exit_after: Option<Duration>,
    pub snapshot: Option<PathBuf>,
    pub render_node: PathBuf,
    pub size: (i32, i32),
    pub greeter: Option<crate::login::Options>,
}
pub enum Command {
    Help,
    Version,
    Authenticate,
    Install(crate::install::Command),
    Session(crate::session::Command),
    Login(crate::login::appearance::Command),
    Run(Options),
    Message(crate::control::ipc::MessageOptions),
}
pub const HELP: &str = "lingxi [--winit | --drm | --headless] [--config PATH] [--no-autostart]
       lingxi install [--config PATH] [--prefix PATH] [--dry-run]
       lingxi --check-config [--config PATH]
       lingxi --list-keybinds [--config PATH]
       lingxi msg [--socket PATH] [--json] state|windows|workspaces|outputs|focused-window|config|version|reload|lock|show-desktop|screenshot|media
Media commands: volume-up | volume-down | volume-mute | microphone-mute | brightness-up | brightness-down
Screenshot options: --kind region|screen|window [--target ID] [--no-edit] [--cursor]
--drm --session exports the Wayland session to D-Bus/systemd user services.
Headless options: --size WIDTHxHEIGHT --render-node PATH --exit-after SECONDS --snapshot PATH.ppm
Headless uses a GPU render node and does not take over a monitor or TTY.
Session commands: lingxi session install --config PATH [--portal-backend PATH] [--apply]
                  lingxi session start | check [--config PATH] [--json]
                  lingxi session --help
Login settings: lingxi login background image PATH | background solid '#RRGGBB'
                lingxi login avatar set PATH | avatar reset
Preview: lingxi --greeter-preview --winit [--appearance-dir PATH]
The real --greeter mode requires its private system login-manager channel.";

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let collected: Vec<_> = args.into_iter().collect();
    if collected == ["--auth-worker"] {
        return Ok(Command::Authenticate);
    }
    if collected.first().is_some_and(|arg| arg == "install") {
        return crate::install::parse(collected.into_iter().skip(1)).map(Command::Install);
    }
    if collected.first().is_some_and(|arg| arg == "session") {
        return crate::session::parse(collected.into_iter().skip(1)).map(Command::Session);
    }
    if collected.first().is_some_and(|arg| arg == "login") {
        return crate::login::appearance::parse(collected.into_iter().skip(1)).map(Command::Login);
    }
    if collected.first().is_some_and(|arg| arg == "msg") {
        return parse_message(collected.into_iter().skip(1));
    }
    let mut options = Options {
        backend: Backend::Auto,
        config: None,
        no_autostart: false,
        session: false,
        check_config: false,
        list_keybinds: false,
        exit_after: None,
        snapshot: None,
        render_node: "/dev/dri/renderD128".into(),
        size: (1280, 720),
        greeter: None,
    };
    let mut args = collected.into_iter();
    let mut headless_option = false;
    let mut appearance = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--greeter" | "--greeter-preview" if options.greeter.is_none() => {
                options.greeter = Some(crate::login::Options {
                    preview: arg == "--greeter-preview",
                    directory: None,
                });
            }
            "--appearance-dir" if appearance.is_none() => {
                appearance = Some(take_value(&mut args, &arg)?.into())
            }
            "--help" | "-h" => return Ok(Command::Help),
            "--version" | "-V" => return Ok(Command::Version),
            "--winit" | "--drm" | "--headless" => {
                if options.backend != Backend::Auto {
                    return Err("Choose exactly one backend".into());
                }
                options.backend = match arg.as_str() {
                    "--winit" => Backend::Winit,
                    "--drm" => Backend::Drm,
                    _ => Backend::Headless,
                };
            }
            "--config" => options.config = Some(take_value(&mut args, &arg)?.into()),
            "--no-autostart" => options.no_autostart = true,
            "--session" => options.session = true,
            "--list-keybinds" => options.list_keybinds = true,
            "--check-config" => options.check_config = true,
            "--snapshot" => {
                options.snapshot = Some(take_value(&mut args, &arg)?.into());
                headless_option = true;
            }
            "--render-node" => {
                options.render_node = take_value(&mut args, &arg)?.into();
                headless_option = true;
            }
            "--exit-after" => {
                let seconds: f64 = take_value(&mut args, &arg)?
                    .parse()
                    .map_err(|_| "Invalid duration")?;
                if !seconds.is_finite() || !(0.01..=604800.0).contains(&seconds) {
                    return Err(
                        "Duration must be finite and between 0.01 and 604800 seconds".into(),
                    );
                }
                options.exit_after = Some(Duration::from_secs_f64(seconds));
                headless_option = true;
            }
            "--size" => {
                let size = take_value(&mut args, &arg)?;
                let (w, h) = size.split_once('x').ok_or("Expected WIDTHxHEIGHT")?;
                let (w, h) = (
                    w.parse::<i32>().map_err(|_| "Invalid width")?,
                    h.parse::<i32>().map_err(|_| "Invalid height")?,
                );
                if !(64..=8192).contains(&w) || !(64..=8192).contains(&h) {
                    return Err("Output dimensions must be between 64 and 8192".into());
                }
                options.size = (w, h);
                headless_option = true;
            }
            _ => return Err(format!("Unknown option: {arg}")),
        }
    }
    if options.session && options.backend != Backend::Drm {
        return Err("--session requires --drm".into());
    }
    if headless_option && options.backend != Backend::Headless {
        return Err("GPU capture/timeout options require --headless".into());
    }
    if options.backend == Backend::Headless {
        options.no_autostart = true;
    }
    if let Some(greeter) = &mut options.greeter {
        if options.config.is_some()
            || options.session
            || options.check_config
            || options.list_keybinds
        {
            return Err("Greeter role uses its own login configuration and services".into());
        }
        if appearance.is_some() && !greeter.preview {
            return Err("--appearance-dir is only available in greeter previews".into());
        }
        if options.backend == Backend::Headless && !greeter.preview {
            return Err("Headless greeter previews cannot authenticate".into());
        }
        greeter.directory = appearance;
        options.no_autostart = true;
    } else if appearance.is_some() {
        return Err("--appearance-dir requires --greeter-preview".into());
    }
    Ok(Command::Run(options))
}

fn parse_message(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut socket = std::env::var_os("LINGXI_SOCKET").map(PathBuf::from);
    let mut json = false;
    let mut command = None;
    let mut capture = crate::control::ipc::CaptureOptions {
        kind: "region".into(),
        target: None,
        edit: true,
        cursor: false,
    };
    let mut capture_option = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = Some(take_value(&mut args, &arg)?.into()),
            "--json" => json = true,
            "--kind" => {
                capture.kind = take_value(&mut args, &arg)?;
                capture_option = true;
            }
            "--target" => {
                capture.target = Some(
                    take_value(&mut args, &arg)?
                        .parse()
                        .map_err(|_| "--target requires an unsigned ID")?,
                );
                capture_option = true;
            }
            "--no-edit" => {
                capture.edit = false;
                capture_option = true;
            }
            "--cursor" => {
                capture.cursor = true;
                capture_option = true;
            }
            "--help" | "-h" => return Ok(Command::Help),
            "state"
            | "windows"
            | "workspaces"
            | "outputs"
            | "focused-window"
            | "config"
            | "version"
            | "reload"
            | "lock"
            | "show-desktop"
            | "screenshot"
            | "notifications"
            | "media"
            | "volume-up"
            | "volume-down"
            | "volume-mute"
            | "microphone-mute"
            | "brightness-up"
            | "brightness-down"
            | "dismiss-notifications"
            | "toggle-do-not-disturb" => {
                if command.replace(arg).is_some() {
                    return Err("Choose one IPC command".into());
                }
            }
            _ => return Err(format!("Unknown IPC option: {arg}")),
        }
    }
    let command = command.ok_or("Expected an IPC command")?;
    if capture_option && command != "screenshot" {
        return Err("Screenshot options require the screenshot command".into());
    }
    if !matches!(capture.kind.as_str(), "region" | "screen" | "window") {
        return Err("--kind must be region, screen or window".into());
    }
    let capture = (command == "screenshot").then_some(capture);
    Ok(Command::Message(crate::control::ipc::MessageOptions {
        socket: socket.ok_or("Set LINGXI_SOCKET or provide --socket PATH")?,
        command,
        json,
        capture,
    }))
}

fn take_value(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{flag} requires a value"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_ipc_commands_use_the_existing_socket_and_reject_extra_commands() {
        for name in [
            "media",
            "volume-up",
            "volume-down",
            "volume-mute",
            "microphone-mute",
            "brightness-up",
            "brightness-down",
        ] {
            let Command::Message(options) =
                parse(args(&format!("msg --socket /tmp/lingxi-test.sock {name}"))).unwrap()
            else {
                panic!("expected IPC command")
            };
            assert_eq!(options.command, name);
            assert_eq!(options.socket, PathBuf::from("/tmp/lingxi-test.sock"));
            assert!(options.capture.is_none());
        }
        assert!(
            parse(args(
                "msg --socket /tmp/lingxi-test.sock volume-up volume-down"
            ))
            .is_err()
        );
    }
    fn args(s: &str) -> impl Iterator<Item = String> + '_ {
        s.split_whitespace().map(str::to_owned)
    }
    #[test]
    fn malformed_options_fail_before_display_setup() {
        for s in [
            "--config",
            "--drm --winit",
            "--size 10x20",
            "--headless --exit-after nan",
            "--headless --size 30000x100",
            "--wat",
        ] {
            assert!(parse(args(s)).is_err(), "{s}");
        }
        assert!(matches!(parse(args("--help")).unwrap(), Command::Help));
    }
    #[test]
    fn session_export_is_explicit_and_native_only() {
        for line in ["--session", "--winit --session", "--headless --session"] {
            assert!(parse(args(line)).is_err());
        }
        let Command::Run(options) = parse(args("--drm --session --no-autostart")).unwrap() else {
            panic!()
        };
        assert!(options.session && options.no_autostart);
        let Command::Run(options) = parse(args("--drm")).unwrap() else {
            panic!()
        };
        assert!(!options.session);
    }
    #[test]
    fn headless_is_isolated_and_parses_capture_options() {
        let Command::Run(o) = parse(args(
            "--headless --size 1920x1080 --exit-after 2 --snapshot test.ppm",
        ))
        .unwrap() else {
            panic!()
        };
        assert!(o.no_autostart);
        assert_eq!(o.size, (1920, 1080));
        assert_eq!(o.exit_after, Some(Duration::from_secs(2)));
    }
    #[test]
    fn greeter_cannot_export_a_desktop_or_authenticate_in_headless_previews() {
        for invalid in [
            "--greeter --drm --session",
            "--greeter --config /tmp/lingxi.toml",
            "--greeter --headless",
            "--appearance-dir /tmp/test",
            "--greeter --appearance-dir /tmp/test",
        ] {
            assert!(parse(args(invalid)).is_err(), "{invalid}");
        }
        let Command::Run(options) = parse(args(
            "--greeter-preview --headless --size 1920x1080 --exit-after 1",
        ))
        .unwrap() else {
            panic!("expected preview");
        };
        assert!(options.no_autostart);
        assert!(options.greeter.unwrap().preview);
    }
}
