//! Deploy a built pair of executables and the existing managed-session assets.
use crate::session::{
    self, Profile,
    install::{Binaries, Plan},
};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

pub const HELP: &str = "lingxi install [--config PATH] [--prefix PATH] [--dry-run]
               [--portal-backend PATH] [--backend-library-dir PATH]
Install the already-built lingxi and lingxi-screenshot beside this executable.
The default prefix is ~/.local; an existing session configuration is reused.
End Lingxi before applying. --dry-run previews files without writing them.
Installation registers user services; start them with lingxi session start.";

#[derive(Debug, Default, PartialEq)]
pub struct Options {
    config: Option<PathBuf>,
    prefix: Option<PathBuf>,
    backend: Option<PathBuf>,
    library_dir: Option<PathBuf>,
    dry_run: bool,
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Help,
    Install(Options),
}

pub(crate) fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut args = args.into_iter().peekable();
    if args
        .peek()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        args.next();
        return if args.next().is_none() {
            Ok(Command::Help)
        } else {
            Err(HELP.into())
        };
    }
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" | "--prefix" | "--portal-backend" | "--backend-library-dir" => {
                let value = args
                    .next()
                    .ok_or_else(|| format!("{arg} requires a path"))?;
                let slot = match arg.as_str() {
                    "--config" => &mut options.config,
                    "--prefix" => &mut options.prefix,
                    "--portal-backend" => &mut options.backend,
                    _ => &mut options.library_dir,
                };
                if slot.replace(PathBuf::from(value)).is_some() {
                    return Err(format!("Duplicate option: {arg}"));
                }
            }
            "--dry-run" if !options.dry_run => options.dry_run = true,
            _ => return Err(format!("Unknown install option: {arg}")),
        }
    }
    Ok(Command::Install(options))
}

pub(crate) fn run(command: Command) -> Result<(), String> {
    let Command::Install(options) = command else {
        println!("{HELP}");
        return Ok(());
    };
    if unsafe { libc::geteuid() } == 0 {
        return Err("Install Lingxi as your desktop user, without sudo".into());
    }
    let source = std::env::current_exe().map_err(|e| e.to_string())?;
    let source_dir = source.parent().ok_or("No executable directory")?;
    let source_editor = source_dir.join("lingxi-screenshot");
    let prefix = match options.prefix {
        Some(prefix) => prefix,
        None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is required")?).join(".local"),
    };
    session::valid_path(&prefix)?;
    let bin = prefix.join("bin");
    if !options.dry_run {
        ensure_stopped(source_dir, &bin)?;
    }
    let previous = previous_profile()?;
    let config = options
        .config
        .or_else(|| previous.as_ref().map(|p| p.config.clone()))
        .unwrap_or(session::directory("XDG_CONFIG_HOME", ".config")?.join("lingxi/lingxi.toml"));
    let config = fs::canonicalize(&config).map_err(|error| {
        format!(
            "Cannot read configuration {}: {error}; use --config PATH on the first install",
            config.display()
        )
    })?;
    let backend = session::install::resolve_backend(
        options
            .backend
            .or_else(|| previous.as_ref().map(|p| p.backend.clone())),
    )?;
    let library_dir = options
        .library_dir
        .or_else(|| previous.as_ref().and_then(|p| p.library_dir.clone()))
        .map(fs::canonicalize)
        .transpose()
        .map_err(|e| e.to_string())?;
    let profile = Profile {
        version: 1,
        config,
        compositor: bin.join("lingxi"),
        editor: bin.join("lingxi-screenshot"),
        backend,
        library_dir,
    };
    let binaries = Binaries {
        compositor: read_binary(&source)?,
        editor: read_binary(&source_editor)?,
    };
    let plan = Plan::prepare(&profile, Some(binaries))?;
    println!(
        "{} Lingxi installation",
        if options.dry_run {
            "Previewing"
        } else {
            "Applying"
        }
    );
    plan.describe(false);
    if options.dry_run {
        println!("Preview only. End Lingxi and run the same command without --dry-run to install.");
        return Ok(());
    }
    // Recheck after preparing the files; preparation itself performs no writes.
    ensure_stopped(source_dir, &bin)?;
    let backup = plan.apply_and_reload()?;
    println!("Installed. Configuration: {}", profile.config.display());
    println!("Backups: {}", backup.display());
    println!(
        "From a local TTY: {} session start",
        profile.compositor.display()
    );
    Ok(())
}

fn read_binary(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(path).map_err(|error| format!(
        "Cannot read {}: {error}; build both programs with cargo build --workspace --release --locked", path.display()
    ))?;
    if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
        return Err(format!(
            "{} is not an executable regular file",
            path.display()
        ));
    }
    fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn previous_profile() -> Result<Option<Profile>, String> {
    let path = session::profile_path()?;
    match fs::symlink_metadata(path) {
        Ok(_) => session::read_profile().map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn ensure_stopped(source_dir: &Path, bin: &Path) -> Result<(), String> {
    let state = session::require(
        "systemctl",
        &[
            "--user",
            "show",
            "lingxi.service",
            "--property=ActiveState",
            "--value",
        ],
    )?;
    if !matches!(state.trim(), "inactive" | "failed") {
        return Err("Lingxi's managed session is still active. End it before installing; use --dry-run to preview.".into());
    }
    let bin = fs::canonicalize(bin).unwrap_or_else(|_| bin.to_path_buf());
    // A compositor launched directly, or an editor left open outside the service,
    // must not lose the executable path it may need for its own child processes.
    for entry in fs::read_dir("/proc").map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == std::process::id()
            || !entry
                .metadata()
                .is_ok_and(|m| m.uid() == unsafe { libc::geteuid() })
        {
            continue;
        }
        let Ok(exe) = fs::read_link(entry.path().join("exe")) else {
            continue;
        };
        if exe
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.contains("lingxi"))
            && exe
                .parent()
                .is_some_and(|parent| parent == source_dir || parent == bin.as_path())
        {
            return Err(format!(
                "Lingxi process {pid} is still using {}. End it before installing.",
                exe.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_options_do_not_enter_the_graphical_backend() {
        assert_eq!(
            parse(Vec::<String>::new()).unwrap(),
            Command::Install(Options::default())
        );
        let args = [
            "--prefix",
            "/tmp/prefix",
            "--config",
            "/tmp/lingxi.toml",
            "--dry-run",
        ];
        let Command::Install(options) = parse(args.map(str::to_owned)).unwrap() else {
            panic!()
        };
        assert!(options.dry_run);
        assert_eq!(options.prefix, Some("/tmp/prefix".into()));
        assert_eq!(options.config, Some("/tmp/lingxi.toml".into()));
        assert_eq!(parse(["--help".to_owned()]).unwrap(), Command::Help);
    }

    #[test]
    fn install_rejects_ambiguous_or_incomplete_options() {
        for args in [
            vec!["--config"],
            vec!["--prefix", "/tmp/one", "--prefix", "/tmp/two"],
            vec!["--dry-run", "--dry-run"],
            vec!["--apply"],
            vec!["--help", "--dry-run"],
        ] {
            assert!(parse(args.into_iter().map(str::to_owned)).is_err());
        }
    }
}
