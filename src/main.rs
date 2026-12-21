//! 灵犀 (lingxi) — Rust Wayland 合成器
//!
//! 目标: Hyprland 级别的动画体验 + Rust 的安全性和性能
//!
//! 架构:
//!   Smithay (协议/DRM/输入) → lingxi 核心 (布局/动画/特效) → 屏幕
//!
//! 用法:
//!   lingxi              — DRM 模式 (直接 TTY)
//!   lingxi --winit      — Winit 模式 (嵌套开发)

pub mod animation;
pub mod auth;
pub mod backend;
pub mod cli;
pub mod compositor;
pub mod config;
pub(crate) mod control;
pub mod input;
pub(crate) mod install;
pub mod layout;
pub(crate) mod login;
pub mod media;
pub(crate) mod notifications;
pub(crate) mod osd;
pub mod renderer;
pub(crate) mod security;
pub(crate) mod session;
pub(crate) mod ui;

use tracing::info;

fn main() {
    let options = match cli::parse(std::env::args().skip(1)) {
        Ok(cli::Command::Help) => {
            println!("{}", cli::HELP);
            return;
        }
        Ok(cli::Command::Version) => {
            println!("lingxi {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(cli::Command::Authenticate) => {
            if auth::process::run_worker().is_err() {
                std::process::exit(2);
            }
            return;
        }
        Ok(cli::Command::Run(options)) => options,
        Ok(cli::Command::Message(options)) => {
            if let Err(error) = control::ipc::message(&options) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        Ok(cli::Command::Session(command)) => {
            if let Err(error) = session::run(command) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        Ok(cli::Command::Install(command)) => {
            if let Err(error) = install::run(command) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        Ok(cli::Command::Login(command)) => {
            if let Err(error) = login::appearance::run(command) {
                eprintln!("{error}");
                std::process::exit(2);
            }
            return;
        }
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(2);
        }
    };
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "lingxi=info,smithay=warn".parse().unwrap()),
        )
        .init();
    let mut config = if options.greeter.is_some() {
        config::LingxiConfig::default()
    } else if let Some(path) = &options.config {
        config::LingxiConfig::load_path(path).unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(2);
        })
    } else {
        config::LingxiConfig::load().unwrap_or_else(|error| {
            eprintln!("{error}");
            std::process::exit(2);
        })
    };
    if let Err(error) = compositor::input_method::InputMethodPolicy::from_paths(
        &config.input_method.trusted_executables,
    ) {
        eprintln!("{error}");
        std::process::exit(2);
    }
    config.no_autostart = options.no_autostart;
    if options.list_keybinds {
        for b in &config.binds {
            println!(
                "{:<30} {:<20} {}",
                b.keys,
                b.action,
                b.arg.as_deref().unwrap_or("")
            );
        }
        println!(
            "\nResize mode: H/L or Left/Right = width; K/J or Up/Down = height; Shift = 5x; Enter/Esc = finish"
        );
        return;
    }
    if options.check_config {
        if let Err(error) = config.validate() {
            eprintln!("{error}");
            std::process::exit(2);
        }
        println!("Configuration is valid");
        return;
    }
    info!("Lingxi v{}", env!("CARGO_PKG_VERSION"));
    let backend = match options.backend {
        cli::Backend::Auto
            if std::env::var_os("WAYLAND_DISPLAY").is_some()
                || std::env::var_os("DISPLAY").is_some() =>
        {
            cli::Backend::Winit
        }
        cli::Backend::Auto => cli::Backend::Drm,
        backend => backend,
    };
    match backend {
        cli::Backend::Headless => {
            if let Err(error) = backend::headless_backend::run(config, &options) {
                eprintln!("Headless backend failed: {error}");
                std::process::exit(1);
            }
        }
        cli::Backend::Winit => {
            backend::winit_backend::run_with_role(config, options.greeter.as_ref())
        }
        cli::Backend::Drm => {
            backend::drm_backend::run_with_role(config, options.session, options.greeter.as_ref())
        }
        cli::Backend::Auto => unreachable!(),
    }
}
