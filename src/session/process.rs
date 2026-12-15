//! Bounded one-shot service-manager calls. No persistent polling or reader threads.
use std::{
    io::Read,
    os::{
        fd::{AsRawFd, RawFd},
        unix::process::CommandExt,
    },
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const MAX_OUTPUT: usize = 262_144;

pub(crate) fn output(program: &str, args: &[&str]) -> Result<Output, String> {
    let mut command = Command::new(program);
    command.args(args);
    capture(command, Duration::from_secs(4))
}

pub(super) fn capture(mut command: Command, timeout: Duration) -> Result<Output, String> {
    let label = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("{label}: {e}"))?;
    let result = (|| {
        let mut stdout = child.stdout.take().ok_or("Missing helper stdout")?;
        let mut stderr = child.stderr.take().ok_or("Missing helper stderr")?;
        nonblocking(stdout.as_raw_fd())?;
        nonblocking(stderr.as_raw_fd())?;
        let (mut out, mut err) = (vec![], vec![]);
        let started = Instant::now();
        loop {
            drain(&mut stdout, &mut out)?;
            drain(&mut stderr, &mut err)?;
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                drain(&mut stdout, &mut out)?;
                drain(&mut stderr, &mut err)?;
                return Ok(Output {
                    status,
                    stdout: out,
                    stderr: err,
                });
            }
            if started.elapsed() >= timeout {
                return Err(format!("{label} timed out"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    })();
    if result.is_err() {
        // This group belongs to the helper we spawned, never to another user service.
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn nonblocking(fd: RawFd) -> Result<(), String> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

fn drain(reader: &mut impl Read, data: &mut Vec<u8>) -> Result<(), String> {
    let mut buffer = [0; 8192];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                if data.len() + count > MAX_OUTPUT {
                    return Err("Service helper output exceeds 256 KiB".into());
                }
                data.extend_from_slice(&buffer[..count]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
}

pub(crate) fn require(program: &str, args: &[&str]) -> Result<String, String> {
    let result = output(program, args)?;
    if !result.status.success() {
        return Err(format!(
            "{program}: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&result.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draining_output_does_not_wait_for_a_full_pipe_to_exit() {
        let result = output("head", &["-c", "131072", "/dev/zero"]).unwrap();
        assert!(result.status.success());
        assert_eq!(result.stdout.len(), 131_072);
        assert!(
            output("head", &["-c", "1048576", "/dev/zero"])
                .unwrap_err()
                .contains("exceeds")
        );
    }
    #[test]
    fn a_timed_out_helper_is_terminated_and_reaped() {
        let path = std::env::temp_dir().join(format!("lingxi-helper-pid-{}", std::process::id()));
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf '%s' $$ > \"$1\"; exec sleep 30", "helper"]);
        command.arg(&path);
        assert!(
            capture(command, Duration::from_millis(100))
                .unwrap_err()
                .contains("timed out")
        );
        let pid = std::fs::read_to_string(&path).unwrap();
        assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        std::fs::remove_file(path).unwrap();
    }
}
