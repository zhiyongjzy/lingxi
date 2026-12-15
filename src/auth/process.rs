//! One password attempt in a freshly executed process. No desktop state crosses this channel.
use std::{
    io::{self, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

const REQUEST: &[u8; 8] = b"LXIAUT01";
const RESPONSE: &[u8; 8] = b"LXIAUR01";
const REPLY_SIZE: usize = 25;
pub(crate) const MAX_PASSWORD: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Authenticated,
    Rejected,
    Unavailable,
    AccountDenied,
}
impl Outcome {
    fn code(self) -> u8 {
        match self {
            Self::Authenticated => 0,
            Self::Rejected => 1,
            Self::Unavailable => 2,
            Self::AccountDenied => 3,
        }
    }
    fn from_code(code: u8) -> io::Result<Self> {
        match code {
            0 => Ok(Self::Authenticated),
            1 => Ok(Self::Rejected),
            2 => Ok(Self::Unavailable),
            3 => Ok(Self::AccountDenied),
            _ => Err(io::Error::other("invalid authentication response")),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Attempt {
    pub epoch: u64,
    pub serial: u64,
}

/// Secret buffers are not Debug/Clone and are erased on every exit path.
pub(crate) struct Password(pub(super) String);
impl Default for Password {
    fn default() -> Self {
        // Keep one allocation while typing: growing a String could leave secret
        // prefixes in freed allocations that its final Drop cannot erase.
        Self(String::with_capacity(MAX_PASSWORD))
    }
}
impl Password {
    #[cfg(test)]
    pub(crate) fn test_value(&self) -> &str {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.chars().count()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn push(&mut self, ch: char) {
        if !ch.is_control() && self.0.len() + ch.len_utf8() <= MAX_PASSWORD {
            self.0.push(ch);
        }
    }
    pub fn pop(&mut self) {
        if let Some((offset, _)) = self.0.char_indices().last() {
            // SAFETY: the exclusively owned initialized suffix is overwritten before truncation.
            unsafe {
                for byte in &mut self.0.as_mut_vec()[offset..] {
                    std::ptr::write_volatile(byte, 0);
                }
            }
            self.0.truncate(offset);
        }
    }
    pub fn clear(&mut self) {
        super::erase_password(&mut self.0);
    }
}
impl Drop for Password {
    fn drop(&mut self) {
        self.clear();
    }
}
struct Packet(Vec<u8>);
impl Drop for Packet {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            unsafe {
                std::ptr::write_volatile(byte, 0);
            }
        }
    }
}
fn valid_service(service: &str) -> bool {
    !service.is_empty()
        && service.len() <= 64
        && service
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn request(attempt: Attempt, service: &str, password: &Password) -> io::Result<Packet> {
    if !valid_service(service) || password.0.len() > MAX_PASSWORD || password.0.contains('\0') {
        return Err(io::Error::other("invalid authentication request"));
    }
    let mut bytes = Vec::with_capacity(28 + service.len() + password.0.len());
    bytes.extend_from_slice(REQUEST);
    bytes.extend_from_slice(&attempt.epoch.to_le_bytes());
    bytes.extend_from_slice(&attempt.serial.to_le_bytes());
    bytes.extend_from_slice(&(service.len() as u16).to_le_bytes());
    bytes.extend_from_slice(&(password.0.len() as u16).to_le_bytes());
    bytes.extend_from_slice(service.as_bytes());
    bytes.extend_from_slice(password.0.as_bytes());
    Ok(Packet(bytes))
}
fn receive(mut input: impl Read) -> io::Result<(Attempt, String, Password)> {
    let mut header = [0; 28];
    input.read_exact(&mut header)?;
    let service_len = u16::from_le_bytes(header[24..26].try_into().unwrap()) as usize;
    let password_len = u16::from_le_bytes(header[26..28].try_into().unwrap()) as usize;
    if &header[..8] != REQUEST || !(1..=64).contains(&service_len) || password_len > MAX_PASSWORD {
        return Err(io::Error::other("invalid authentication header"));
    }
    let mut service = vec![0; service_len];
    input.read_exact(&mut service)?;
    let service =
        String::from_utf8(service).map_err(|_| io::Error::other("invalid service encoding"))?;
    if !valid_service(&service) {
        return Err(io::Error::other("invalid service name"));
    }
    let mut secret = Packet(vec![0; password_len]);
    input.read_exact(&mut secret.0)?;
    let value = std::str::from_utf8(&secret.0)
        .map_err(|_| io::Error::other("invalid password encoding"))?;
    if value.contains('\0') {
        return Err(io::Error::other("invalid password encoding"));
    }
    let password = Password(value.to_owned());
    let mut tail = [0];
    if input.read(&mut tail)? != 0 {
        return Err(io::Error::other("unexpected authentication data"));
    }
    Ok((
        Attempt {
            epoch: u64::from_le_bytes(header[8..16].try_into().unwrap()),
            serial: u64::from_le_bytes(header[16..24].try_into().unwrap()),
        },
        service,
        password,
    ))
}
fn reply(attempt: Attempt, outcome: Outcome) -> [u8; REPLY_SIZE] {
    let mut bytes = [0; REPLY_SIZE];
    bytes[..8].copy_from_slice(RESPONSE);
    bytes[8..16].copy_from_slice(&attempt.epoch.to_le_bytes());
    bytes[16..24].copy_from_slice(&attempt.serial.to_le_bytes());
    bytes[24] = outcome.code();
    bytes
}
fn decode(bytes: &[u8], attempt: Attempt) -> io::Result<Outcome> {
    if bytes.len() != REPLY_SIZE
        || bytes[..8] != RESPONSE[..]
        || bytes[8..16] != attempt.epoch.to_le_bytes()
        || bytes[16..24] != attempt.serial.to_le_bytes()
    {
        return Err(io::Error::other(
            "authentication response belongs to another attempt",
        ));
    }
    Outcome::from_code(bytes[24])
}
pub(crate) fn run_worker() -> io::Result<()> {
    run_worker_with(
        std::io::stdin().lock(),
        std::io::stdout().lock(),
        super::authenticate,
    )
}
fn run_worker_with(
    input: impl Read,
    mut output: impl Write,
    authenticate: impl FnOnce(&str, &str) -> Outcome,
) -> io::Result<()> {
    let (attempt, service, mut password) = receive(input)?;
    let outcome = authenticate(&password.0, &service);
    password.clear();
    output.write_all(&reply(attempt, outcome))?;
    output.flush()
}

pub(crate) struct Process {
    pub attempt: Attempt,
    child: Option<Child>,
    socket: UnixStream,
    bytes: Vec<u8>,
    eof: bool,
    status: Option<ExitStatus>,
    pub deadline: Instant,
    pub fallback_poll: bool,
    failure: Option<&'static str>,
}
impl Process {
    pub fn spawn(
        attempt: Attempt,
        service: &str,
        password: Password,
        timeout: Duration,
    ) -> io::Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg("--auth-worker");
        for name in [
            "WAYLAND_DISPLAY",
            "WAYLAND_SOCKET",
            "DISPLAY",
            "LINGXI_SOCKET",
        ] {
            command.env_remove(name);
        }
        Self::spawn_command(command, attempt, service, password, timeout)
    }
    pub(crate) fn spawn_command(
        command: Command,
        attempt: Attempt,
        service: &str,
        password: Password,
        timeout: Duration,
    ) -> io::Result<Self> {
        Self::spawn_with_io(command, attempt, service, password, timeout, false)
    }
    fn spawn_with_io(
        mut command: Command,
        attempt: Attempt,
        service: &str,
        password: Password,
        timeout: Duration,
        reply_on_stderr: bool,
    ) -> io::Result<Self> {
        let packet = request(attempt, service, &password)?;
        let (socket, worker) = UnixStream::pair()?;
        socket.set_nonblocking(true)?;
        command.stdin(Stdio::from(OwnedFd::from(worker.try_clone()?)));
        if reply_on_stderr {
            command
                .stderr(Stdio::from(OwnedFd::from(worker)))
                .stdout(Stdio::null());
        } else {
            command
                .stdout(Stdio::from(OwnedFd::from(worker)))
                .stderr(Stdio::null());
        }
        // Standard stdio file actions allow spawn/exec without a Rust pre_exec callback.
        let child = command.spawn()?;
        let mut process = Self {
            attempt,
            child: Some(child),
            socket,
            bytes: Vec::with_capacity(REPLY_SIZE + 1),
            eof: false,
            status: None,
            deadline: Instant::now() + timeout,
            fallback_poll: false,
            failure: None,
        };
        // One bounded < 4.2 KiB packet on a newly created local socket; never wait on the event thread.
        if process
            .socket
            .write_all(&packet.0)
            .and_then(|()| process.socket.shutdown(std::net::Shutdown::Write))
            .is_err()
        {
            process.failure = Some("Cannot deliver authentication request");
        }
        drop(password);
        Ok(process)
    }
    pub fn socket(&self) -> &UnixStream {
        &self.socket
    }
    pub fn pid(&self) -> u32 {
        self.child
            .as_ref()
            .expect("owned authentication child")
            .id()
    }
    pub fn eof(&self) -> bool {
        self.eof
    }
    pub fn poll(&mut self) -> Option<Result<Outcome, String>> {
        if Instant::now() >= self.deadline {
            return Some(Err("Authentication timed out; please retry".into()));
        }
        if let Some(error) = self.failure {
            return Some(Err(error.into()));
        }
        let mut chunk = [0; 64];
        while !self.eof {
            match self.socket.read(&mut chunk) {
                Ok(0) => self.eof = true,
                Ok(n) => {
                    self.bytes.extend_from_slice(&chunk[..n]);
                    if self.bytes.len() > REPLY_SIZE {
                        return Some(Err("Invalid authentication response".into()));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => return Some(Err("Authentication connection failed".into())),
            }
        }
        if self.status.is_none() {
            match self.child.as_mut().unwrap().try_wait() {
                Ok(status) => self.status = status,
                Err(error) => {
                    if error.raw_os_error() == Some(libc::ECHILD) {
                        self.child = None;
                    }
                    return Some(Err("Authentication process unavailable".into()));
                }
            }
            // The child can write and exit between the first read and try_wait.
            // Once its exit is observed, drain again before validating the reply.
            if self.status.is_some() {
                return self.poll();
            }
        }
        if let Some(status) = self.status {
            if !status.success() {
                return Some(Err("Authentication process failed".into()));
            }
            // A reserved child PID and a clean process exit are required, not just response bytes.
            return Some(
                decode(&self.bytes, self.attempt)
                    .map_err(|_| "Invalid authentication response".into()),
            );
        }
        if Instant::now() >= self.deadline {
            return Some(Err("Authentication timed out; please retry".into()));
        }
        None
    }
    pub fn stop(mut self) -> Option<Child> {
        let mut child = self.child.take()?;
        if self.status.is_some() {
            return None;
        }
        match child.try_wait() {
            Ok(Some(_)) => return None,
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => return None,
            _ => (),
        }
        let _ = child.kill();
        if matches!(child.try_wait(), Ok(Some(_))) {
            None
        } else {
            Some(child)
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture_process(attempt: Attempt, behavior: &str, timeout: Duration) -> Process {
    fixture_command(attempt, behavior, timeout, None)
}
#[cfg(test)]
pub(crate) fn fixture_pam_process(
    attempt: Attempt,
    timeout: Duration,
    directory: &std::path::Path,
) -> Process {
    fixture_command(attempt, "pam", timeout, Some(directory))
}
#[cfg(test)]
pub(crate) fn fixture_pam_directory(auth: &str, account: &str) -> std::path::PathBuf {
    tests::pam_directory(auth, account)
}
#[cfg(test)]
fn fixture_command(
    attempt: Attempt,
    behavior: &str,
    timeout: Duration,
    pam: Option<&std::path::Path>,
) -> Process {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", "auth::process::tests::worker_entry", "--ignored"])
        .env("LINGXI_TEST_AUTH_CASE", behavior);
    if let Some(pam) = pam {
        command.env("LINGXI_TEST_PAM_DIR", pam);
    }
    Process::spawn_with_io(
        command,
        attempt,
        "lingxi-test",
        Password("test-only-password".into()),
        timeout,
        true,
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::fs::PermissionsExt, path::PathBuf};
    #[test]
    #[ignore = "private authentication process fixture; spawned only by its tests"]
    fn worker_entry() {
        let Ok(behavior) = std::env::var("LINGXI_TEST_AUTH_CASE") else {
            return;
        };
        let (attempt, service, mut password) = receive(std::io::stdin().lock()).unwrap();
        let mut output = std::io::stderr().lock();
        match behavior.as_str() {
            "stall" => {
                std::thread::sleep(Duration::from_secs(60));
            }
            "crash" => std::process::exit(19),
            "earlyreply" => {
                output
                    .write_all(&reply(attempt, Outcome::Authenticated))
                    .unwrap();
                output.flush().unwrap();
                std::thread::sleep(Duration::from_secs(60));
            }
            "partial" => {
                let bytes = reply(attempt, Outcome::Authenticated);
                output.write_all(&bytes[..5]).unwrap();
                output.flush().unwrap();
                std::thread::sleep(Duration::from_millis(20));
                output.write_all(&bytes[5..]).unwrap();
            }
            "wrongepoch" => {
                output
                    .write_all(&reply(
                        Attempt {
                            epoch: attempt.epoch + 1,
                            ..attempt
                        },
                        Outcome::Authenticated,
                    ))
                    .unwrap();
            }
            _ => {
                let outcome = if behavior == "pam" {
                    super::super::authenticate_fixture(
                        &password.0,
                        &service,
                        &PathBuf::from(std::env::var("LINGXI_TEST_PAM_DIR").unwrap()),
                    )
                } else if behavior == "reject" {
                    Outcome::Rejected
                } else {
                    Outcome::Authenticated
                };
                password.clear();
                output.write_all(&reply(attempt, outcome)).unwrap();
            }
        }
    }
    fn complete(process: &mut Process) -> Result<Outcome, String> {
        let stop = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(result) = process.poll() {
                return result;
            }
            assert!(Instant::now() < stop);
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn reap(process: Process) {
        if let Some(mut child) = process.stop() {
            let _ = child.wait();
        }
    }
    #[test]
    fn auth_process_success_rejection_and_partial_response_are_bounded() {
        for (case, expected) in [
            ("success", Outcome::Authenticated),
            ("reject", Outcome::Rejected),
            ("partial", Outcome::Authenticated),
        ] {
            let mut process = fixture_process(
                Attempt {
                    epoch: 4,
                    serial: 7,
                },
                case,
                Duration::from_secs(2),
            );
            assert_eq!(complete(&mut process).unwrap(), expected);
            reap(process);
        }
    }
    #[test]
    fn auth_process_fast_exit_response_is_not_lost() {
        for serial in 0..24 {
            let mut process = fixture_process(
                Attempt { epoch: 3, serial },
                "success",
                Duration::from_secs(2),
            );
            assert_eq!(complete(&mut process).unwrap(), Outcome::Authenticated);
            reap(process);
        }
    }
    #[test]
    fn auth_process_timeout_crash_and_stale_response_never_succeed() {
        for case in ["stall", "crash", "wrongepoch", "earlyreply"] {
            let mut process = fixture_process(
                Attempt {
                    epoch: 4,
                    serial: 7,
                },
                case,
                Duration::from_millis(150),
            );
            assert!(complete(&mut process).is_err(), "{case}");
            reap(process);
        }
    }
    #[test]
    fn auth_wire_rejects_invalid_service_and_truncated_secret() {
        let attempt = Attempt {
            epoch: 1,
            serial: 2,
        };
        assert!(request(attempt, "../login", &Password("x".into())).is_err());
        let packet = request(attempt, "login", &Password("test-only".into())).unwrap();
        assert!(receive(&packet.0[..packet.0.len() - 1]).is_err());
        let (_, service, password) = receive(&packet.0[..]).unwrap();
        assert_eq!(service, "login");
        assert_eq!(password.0, "test-only");
    }
    #[test]
    fn password_editing_preserves_utf8_and_erases_removed_suffix() {
        let mut password = Password::default();
        let allocation = password.0.as_ptr();
        password.push('a');
        password.push('中');
        password.pop();
        assert_eq!(password.0, "a");
        password.clear();
        assert!(password.is_empty());
        for _ in 0..MAX_PASSWORD {
            password.push('a');
        }
        password.push('b');
        assert_eq!(password.0.len(), MAX_PASSWORD);
        assert_eq!(password.0.as_ptr(), allocation);
    }
    struct PamDirectory(PathBuf);
    impl Drop for PamDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    pub(crate) fn pam_directory(auth: &str, account: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "lingxi-private-pam-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(
            root.join("lingxi-test"),
            format!("auth required {auth}\naccount required {account}\n"),
        )
        .unwrap();
        root
    }
    use std::time::SystemTime;
    #[test]
    fn private_pam_authentication_and_account_policy_are_both_required() {
        for (auth, account, expected) in [
            ("pam_permit.so", "pam_permit.so", Outcome::Authenticated),
            ("pam_deny.so", "pam_permit.so", Outcome::Rejected),
            ("pam_permit.so", "pam_deny.so", Outcome::AccountDenied),
        ] {
            let directory = PamDirectory(pam_directory(auth, account));
            let mut process = fixture_command(
                Attempt {
                    epoch: 9,
                    serial: 2,
                },
                "pam",
                Duration::from_secs(2),
                Some(&directory.0),
            );
            assert_eq!(complete(&mut process).unwrap(), expected);
            reap(process);
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        if self.status.is_none()
            && let Some(child) = &mut self.child
        {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.try_wait();
            }
        }
    }
}
