mod config;
mod identity;
mod install;
mod manager;
mod pam;
mod process;
mod worker;

const HELP: &str = "lingxi-login [--config /etc/lingxi/login.toml] [--check]
lingxi-login install --user USER [--apply]
Install previews system files by default. --apply requires root and does not enable boot login.
After independent TTY acceptance: systemctl enable lingxi-login.service
Keep other getty/TTY and SSH access available.";

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--session-worker") if args.next().is_none() => worker::run(),
        Some("--power-helper") => {
            let action = match args.next().as_deref() {
                Some("shutdown") => lingxi_login_protocol::Power::Shutdown,
                Some("reboot") => lingxi_login_protocol::Power::Reboot,
                _ => return Err("Invalid power action".into()),
            };
            if args.next().is_some() || unsafe { libc::geteuid() } == 0 {
                return Err("Power helper requires an ordinary session user".into());
            }
            manager::power(action)
        }
        Some("install") => install::run(args),
        Some("--help" | "-h") | None if std::env::args().len() > 1 => {
            println!("{HELP}");
            Ok(())
        }
        first => {
            let mut path = std::path::PathBuf::from("/etc/lingxi/login.toml");
            let mut check = false;
            let mut args = first.map(str::to_owned).into_iter().chain(args);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--config" => path = args.next().ok_or("--config requires PATH")?.into(),
                    "--check" if !check => check = true,
                    _ => return Err(HELP.into()),
                }
            }
            let config = config::Config::load(&path)?;
            if check {
                println!("Login configuration, accounts and root-owned executables are valid");
                return Ok(());
            }
            manager::run(config)
        }
    }
}
fn main() {
    if let Err(error) = run() {
        eprintln!("lingxi-login: {error}");
        std::process::exit(1);
    }
}
