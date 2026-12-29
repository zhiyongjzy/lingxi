//! Audio processes and logind requests never wait on the compositor thread.
use super::{Event, Failure, Job, Operation, Reading, Target, Volume, backlight};
use smithay::reexports::calloop::channel::SyncSender as EventSender;
use std::{
    io::{self, Read},
    os::{fd::AsRawFd, unix::process::CommandExt},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_OUTPUT: usize = 32 * 1024;

pub(crate) enum Message {
    Run(Job),
    Stop,
}
#[derive(Clone)]
pub(crate) struct Control {
    sender: mpsc::SyncSender<Message>,
    generation: Arc<AtomicU64>,
}
impl Control {
    pub fn submit(&self, job: Job) -> Result<(), mpsc::TrySendError<Message>> {
        self.sender.try_send(Message::Run(job))
    }
    pub fn cancel(&self, generation: u64) {
        self.generation.store(generation, Ordering::Release);
    }
    #[cfg(test)]
    pub fn fixture() -> (Self, mpsc::Receiver<Message>) {
        let (sender, receiver) = mpsc::sync_channel(1);
        (
            Self {
                sender,
                generation: Arc::new(AtomicU64::new(0)),
            },
            receiver,
        )
    }
}
pub(crate) struct Worker {
    control: Control,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl Worker {
    pub fn start(events: EventSender<Event>) -> Result<(Self, Control), String> {
        Self::start_with(events, PathBuf::from("wpctl"), COMMAND_TIMEOUT)
    }
    fn start_with(
        events: EventSender<Event>,
        program: PathBuf,
        timeout: Duration,
    ) -> Result<(Self, Control), String> {
        let (control, receiver) = {
            let (sender, receiver) = mpsc::sync_channel(1);
            (
                Control {
                    sender,
                    generation: Arc::new(AtomicU64::new(0)),
                },
                receiver,
            )
        };
        let stop = Arc::new(AtomicBool::new(false));
        let runner = Runner {
            program,
            timeout,
            stop: stop.clone(),
            generation: control.generation.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("lingxi-media".into())
            .spawn(move || {
                // No device discovery, bus connection or extra thread at startup.
                let mut backlight = None;
                while let Ok(Message::Run(job)) = receiver.recv() {
                    if runner.stop.load(Ordering::Acquire) {
                        break;
                    }
                    let result = if job.target == Target::Backlight {
                        backlight
                            .get_or_insert_with(backlight::Controller::new)
                            .adjust(job, &runner.stop, &runner.generation, runner.timeout)
                            .map(Reading::Brightness)
                    } else {
                        runner.apply(job).map(Reading::Volume)
                    };
                    if runner.stop.load(Ordering::Acquire) {
                        break;
                    }
                    // At most one request is in flight, so the bounded event queue
                    // cannot fill while the compositor dispatches the next request.
                    if events.try_send(Event { job, result }).is_err() {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        Ok((
            Self {
                control: control.clone(),
                stop,
                thread: Some(thread),
            },
            control,
        ))
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.control.sender.try_send(Message::Stop);
        // The worker cancels/reaps any child. Never wait on an audio command
        // from a compositor frame or while replacing runtime services.
        self.thread.take();
    }
}

#[derive(Clone)]
struct Runner {
    program: PathBuf,
    timeout: Duration,
    stop: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
}
impl Runner {
    fn cancelled(&self, job: Job) -> bool {
        self.stop.load(Ordering::Acquire)
            || self.generation.load(Ordering::Acquire) != job.generation
    }
    fn apply(&self, job: Job) -> Result<Volume, Failure> {
        // Resolve once for this transaction. A default-device change between
        // set/get must not make the OSD describe a different device.
        let alias = job
            .target
            .alias()
            .ok_or_else(|| Failure::Unavailable("Not an audio target".into()))?;
        let info = self.run(job, &["inspect".into(), alias.into()])?;
        let node = node_id(&info)
            .ok_or_else(|| Failure::Unavailable("Default audio device is unavailable".into()))?
            .to_string();
        let args = match job.operation {
            Operation::Adjust(delta) => {
                let mut args = vec!["set-volume".into()];
                if delta > 0 {
                    args.extend([
                        "--limit".into(),
                        format!("{:.2}", f64::from(job.limit) / 100.),
                    ]);
                }
                // Lowering must remain a relative decrease even if another app
                // has set a level above our raise limit. This also keeps merged
                // decreases equivalent to individual key presses.
                args.extend([
                    node.clone(),
                    format!(
                        "{}%{}",
                        delta.unsigned_abs(),
                        if delta > 0 { "+" } else { "-" }
                    ),
                ]);
                args
            }
            Operation::ToggleMute => vec!["set-mute".into(), node.clone(), "toggle".into()],
            Operation::Brightness { .. } => {
                return Err(Failure::Unavailable("Not an audio operation".into()));
            }
        };
        self.run(job, &args)?;
        let value = self.run(job, &["get-volume".into(), node])?;
        volume(&value).ok_or_else(|| {
            Failure::Unavailable("Audio state could not be read after the operation".into())
        })
    }
    fn run(&self, job: Job, args: &[String]) -> Result<String, Failure> {
        if self.cancelled(job) {
            return Err(Failure::Cancelled);
        }
        let child = Command::new(&self.program)
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|error| Failure::Unavailable(format!("Cannot start wpctl: {error}")))?;
        let mut process = Process {
            child,
            reaped: false,
        };
        let mut stdout = process.child.stdout.take().expect("piped stdout");
        let mut stderr = process.child.stderr.take().expect("piped stderr");
        nonblocking(stdout.as_raw_fd()).map_err(unavailable)?;
        nonblocking(stderr.as_raw_fd()).map_err(unavailable)?;
        let mut output = Vec::new();
        let mut errors = Vec::new();
        let deadline = Instant::now() + self.timeout;
        loop {
            if self.cancelled(job) {
                return Err(Failure::Cancelled);
            }
            drain(&mut stdout, &mut output).map_err(unavailable)?;
            drain(&mut stderr, &mut errors).map_err(unavailable)?;
            if let Some(status) = process.child.try_wait().map_err(unavailable)? {
                process.reaped = true;
                drain(&mut stdout, &mut output).map_err(unavailable)?;
                drain(&mut stderr, &mut errors).map_err(unavailable)?;
                let errors = String::from_utf8_lossy(&errors).trim().to_owned();
                // Older wpctl releases report a missing default ID on stderr
                // with exit 0. Such a result is not a successful transaction.
                if !status.success() || !errors.is_empty() {
                    return Err(Failure::Unavailable(if errors.is_empty() {
                        format!("wpctl exited with {status}")
                    } else {
                        errors
                    }));
                }
                return String::from_utf8(output)
                    .map_err(|_| Failure::Unavailable("wpctl returned invalid text".into()));
            }
            if Instant::now() >= deadline {
                return Err(Failure::Unavailable("Audio control timed out".into()));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
fn unavailable(error: io::Error) -> Failure {
    Failure::Unavailable(error.to_string())
}
fn nonblocking(fd: i32) -> io::Result<()> {
    // SAFETY: fcntl borrows a live pipe descriptor; neither call takes ownership.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
fn drain(reader: &mut impl Read, output: &mut Vec<u8>) -> io::Result<()> {
    let mut bytes = [0; 2048];
    loop {
        match reader.read(&mut bytes) {
            Ok(0) => return Ok(()),
            Ok(size) => {
                if output.len() + size > MAX_OUTPUT {
                    return Err(io::Error::other("wpctl output exceeds 32 KiB"));
                }
                output.extend_from_slice(&bytes[..size]);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}
struct Process {
    child: Child,
    reaped: bool,
}
impl Drop for Process {
    fn drop(&mut self) {
        if !self.reaped {
            // SAFETY: the child was placed in its own process group. A negative
            // PID targets only that helper and any descendants, never Lingxi.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
fn node_id(value: &str) -> Option<u32> {
    let header = value.lines().next()?.trim().strip_prefix("id ")?;
    let (id, kind) = header.split_once(',')?;
    if kind.trim().strip_prefix("type ")?.split('/').next()? != "PipeWire:Interface:Node" {
        return None;
    }
    id.trim().parse().ok()
}
fn volume(value: &str) -> Option<Volume> {
    let mut parts = value.split_whitespace();
    if parts.next()? != "Volume:" {
        return None;
    }
    let level: f64 = parts.next()?.parse().ok()?;
    if !level.is_finite() || !(0.0..=10.).contains(&level) {
        return None;
    }
    let muted = match parts.next() {
        None => false,
        Some("[MUTED]") => true,
        _ => return None,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(Volume {
        percent: (level * 100.).round() as u16,
        muted,
    })
}

#[cfg(test)]
mod tests {
    use super::super::Target;
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    struct Trial {
        root: PathBuf,
        runner: Runner,
    }
    impl Trial {
        fn new(body: &str, timeout: Duration) -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root =
                std::env::temp_dir().join(format!("lxmedia-{}-{unique:x}", std::process::id()));
            std::fs::create_dir(&root).unwrap();
            let program = root.join("wpctl");
            let script = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}/calls'\n{body}\n",
                root.display()
            );
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
            Self {
                root,
                runner: Runner {
                    program,
                    timeout,
                    stop: Arc::new(AtomicBool::new(false)),
                    generation: Arc::new(AtomicU64::new(0)),
                },
            }
        }
        fn job(&self) -> Job {
            Job {
                id: 1,
                generation: 0,
                target: Target::Output,
                operation: Operation::Adjust(5),
                output: None,
                limit: 100,
            }
        }
    }
    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn parses_only_a_real_finite_volume_and_a_node_identifier() {
        assert_eq!(
            volume("Volume: 0.45 [MUTED]\n"),
            Some(Volume {
                percent: 45,
                muted: true
            })
        );
        assert_eq!(
            volume("Volume: 1.25\n"),
            Some(Volume {
                percent: 125,
                muted: false
            })
        );
        for value in [
            "",
            "Volume: nan",
            "Volume: inf",
            "Volume: -0.1",
            "Volume: 99",
            "Volume: 0.40 error",
            "Volume: 0.40 [MUTED] junk",
        ] {
            assert_eq!(volume(value), None, "{value}");
        }
        assert_eq!(
            node_id("id 77, type PipeWire:Interface:Node/3\n node.name=foo"),
            Some(77)
        );
        assert_eq!(node_id("id 77, type PipeWire:Interface:Device/3"), None);
    }
    #[test]
    fn sets_and_reads_the_same_resolved_device_with_a_volume_limit() {
        let trial = Trial::new(
            "case \"$1\" in\ninspect) printf 'id 77, type PipeWire:Interface:Node/3\\n';;\nget-volume) test \"$2\" = 77 || exit 1; printf 'Volume: 0.42\\n';;\nset-volume) test \"$4\" = 77 || exit 1;;\nesac",
            Duration::from_secs(1),
        );
        assert_eq!(
            trial.runner.apply(trial.job()).unwrap(),
            Volume {
                percent: 42,
                muted: false
            }
        );
        let calls = std::fs::read_to_string(trial.root.join("calls")).unwrap();
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            [
                "inspect @DEFAULT_AUDIO_SINK@",
                "set-volume --limit 1.00 77 5%+",
                "get-volume 77"
            ]
        );
    }
    #[test]
    fn decrease_preserves_external_boost_and_microphone_mute_targets_the_source() {
        let trial = Trial::new(
            "case \"$1\" in inspect) printf 'id 77, type PipeWire:Interface:Node/3\\n';; get-volume) printf 'Volume: 1.25 [MUTED]\\n';; esac",
            Duration::from_secs(1),
        );
        let mut job = trial.job();
        job.operation = Operation::Adjust(-5);
        assert_eq!(
            trial.runner.apply(job).unwrap(),
            Volume {
                percent: 125,
                muted: true
            }
        );
        job.target = Target::Microphone;
        job.operation = Operation::ToggleMute;
        assert_eq!(
            trial.runner.apply(job).unwrap(),
            Volume {
                percent: 125,
                muted: true
            }
        );
        let calls = std::fs::read_to_string(trial.root.join("calls")).unwrap();
        assert_eq!(
            calls.lines().collect::<Vec<_>>(),
            [
                "inspect @DEFAULT_AUDIO_SINK@",
                "set-volume 77 5%-",
                "get-volume 77",
                "inspect @DEFAULT_AUDIO_SOURCE@",
                "set-mute 77 toggle",
                "get-volume 77"
            ]
        );
    }
    #[test]
    fn exit_zero_with_an_error_or_empty_output_is_not_a_success() {
        for body in [
            "printf \"Translate ID error: '-1' is not a valid ID\\n\" >&2; exit 0",
            "exit 0",
        ] {
            let trial = Trial::new(body, Duration::from_secs(1));
            assert!(matches!(
                trial.runner.apply(trial.job()),
                Err(Failure::Unavailable(_))
            ));
            assert_eq!(
                std::fs::read_to_string(trial.root.join("calls"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
        }
        let trial = Trial::new(
            "case \"$1\" in inspect) printf 'id 77, type PipeWire:Interface:Node/3\\n';; get-volume) exit 0;; esac",
            Duration::from_secs(1),
        );
        assert!(matches!(
            trial.runner.apply(trial.job()),
            Err(Failure::Unavailable(_))
        ));
    }
    #[test]
    fn hung_helper_times_out_and_is_killed_and_reaped() {
        let trial = Trial::new("exec sleep 30", Duration::from_millis(60));
        let pid = trial.root.join("pid");
        std::fs::write(
            &trial.runner.program,
            format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pid.display()),
        )
        .unwrap();
        let started = Instant::now();
        assert!(matches!(
            trial.runner.apply(trial.job()),
            Err(Failure::Unavailable(_))
        ));
        assert!(started.elapsed() < Duration::from_secs(2));
        let pid: i32 = std::fs::read_to_string(pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "helper must have been reaped"
        );
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
        trial.runner.stop.store(true, Ordering::Release);
    }
    #[test]
    fn excessive_helper_output_is_bounded() {
        let trial = Trial::new(
            "while :; do printf 'abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz'; done",
            Duration::from_secs(1),
        );
        assert!(
            matches!(trial.runner.apply(trial.job()),Err(Failure::Unavailable(error)) if error.contains("32 KiB"))
        );
    }
    #[test]
    fn generation_change_cancels_an_in_flight_helper_and_reaps_it() {
        let trial = Trial::new("exec sleep 30", Duration::from_secs(5));
        let pid = trial.root.join("pid");
        std::fs::write(
            &trial.runner.program,
            format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pid.display()),
        )
        .unwrap();
        let runner = trial.runner.clone();
        let job = trial.job();
        let worker = std::thread::spawn(move || runner.apply(job));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !pid.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        trial.runner.generation.store(1, Ordering::Release);
        assert!(matches!(worker.join().unwrap(), Err(Failure::Cancelled)));
        let pid: i32 = std::fs::read_to_string(pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }
    #[test]
    fn worker_completion_wakes_an_idle_calloop_without_polling() {
        use smithay::reexports::calloop::{
            EventLoop,
            channel::{Event as ChannelEvent, sync_channel},
        };
        let trial = Trial::new(
            "case \"$1\" in inspect) printf 'id 77, type PipeWire:Interface:Node/3\\n';; get-volume) printf 'Volume: 0.60 [MUTED]\\n';; esac",
            Duration::from_secs(1),
        );
        let mut event_loop = EventLoop::<Vec<Event>>::try_new().unwrap();
        let mut result = Vec::new();
        let (sender, channel) = sync_channel(1);
        event_loop
            .handle()
            .insert_source(channel, |event, _, result| {
                if let ChannelEvent::Msg(event) = event {
                    result.push(event);
                }
            })
            .unwrap();
        let (_worker, control) =
            Worker::start_with(sender, trial.runner.program.clone(), Duration::from_secs(1))
                .unwrap();
        assert!(control.submit(trial.job()).is_ok());
        event_loop
            .dispatch(Some(Duration::from_secs(2)), &mut result)
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(
            result[0].result.as_ref().unwrap(),
            &Reading::Volume(Volume {
                percent: 60,
                muted: true
            })
        );
    }
    #[test]
    fn dropping_the_worker_cancels_and_reaps_an_active_helper() {
        use smithay::reexports::calloop::channel::sync_channel;
        let trial = Trial::new("exec sleep 30", Duration::from_secs(5));
        let pid = trial.root.join("pid");
        std::fs::write(
            &trial.runner.program,
            format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pid.display()),
        )
        .unwrap();
        let (sender, _channel) = sync_channel(1);
        let (mut worker, control) =
            Worker::start_with(sender, trial.runner.program.clone(), Duration::from_secs(5))
                .unwrap();
        let thread = worker.thread.take().unwrap();
        assert!(control.submit(trial.job()).is_ok());
        let deadline = Instant::now() + Duration::from_secs(2);
        while !pid.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(worker);
        thread.join().unwrap();
        let pid: i32 = std::fs::read_to_string(pid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        assert_eq!(io::Error::last_os_error().raw_os_error(), Some(libc::ESRCH));
    }
}
