//! Independent login controller. It cannot launch applications or unlock an
//! existing desktop; only the supervisor can establish a new login session.
use lingxi_login_protocol::{
    Failure, Power, PromptKind, Secret, UiEvent, UiRequest,
    appearance::{Appearance, Kind, Mode},
    channel::Channel,
};
use smithay::reexports::calloop::LoopSignal;
use std::{
    io,
    os::{fd::FromRawFd, unix::net::UnixStream},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub preview: bool,
    pub directory: Option<PathBuf>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Password,
    Submit,
    Shutdown,
    Reboot,
    Cancel,
    Confirm,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Busy {
        generation: u64,
        prompt: Option<(u64, PromptKind)>,
    },
    Handoff,
    Power,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl Rect {
    pub fn contains(self, x: f64, y: f64) -> bool {
        x >= self.x as f64
            && y >= self.y as f64
            && x < (self.x + self.w) as f64
            && y < (self.y + self.h) as f64
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub card: Rect,
    pub password: Rect,
    pub submit: Rect,
    pub shutdown: Rect,
    pub reboot: Rect,
    pub cancel: Rect,
    pub confirm: Rect,
    pub factor: f32,
}
impl Layout {
    #[cfg(test)]
    pub fn new(width: i32, height: i32) -> Self {
        Self::scaled(width, height, 1.)
    }
    pub fn scaled(width: i32, height: i32, ui_scale: f32) -> Self {
        let (w, h) = (width.max(64) as f32, height.max(64) as f32);
        let factor = ((w - 32.) / 384.)
            .min((h - 160.) / 400.)
            .clamp(0.12, ui_scale);
        let card = Rect {
            x: (w - 384. * factor) / 2.,
            y: (h / 2. - 204. * factor).max(12.),
            w: 384. * factor,
            h: 400. * factor,
        };
        let local = |x: f32, y: f32, w: f32, h: f32| Rect {
            x: card.x + x * factor,
            y: card.y + y * factor,
            w: w * factor,
            h: h * factor,
        };
        let power_width = (w - 24.).min(212. * factor);
        let power_y = (h - 64. * factor).max(8.);
        Self {
            card,
            password: local(24., 182., 336., 46.),
            submit: local(24., 244., 336., 44.),
            cancel: local(24., 244., 158., 44.),
            confirm: local(202., 244., 158., 44.),
            shutdown: Rect {
                x: (w - power_width - 24.).max(8.),
                y: power_y,
                w: (power_width - 12.) / 2.,
                h: 44. * factor,
            },
            reboot: Rect {
                x: (w - power_width / 2. - 18.).max(8.),
                y: power_y,
                w: (power_width - 12.) / 2.,
                h: 44. * factor,
            },
            factor,
        }
    }
    pub fn target(self, x: f64, y: f64, confirming: bool) -> Option<Focus> {
        let entries = if confirming {
            vec![(self.cancel, Focus::Cancel), (self.confirm, Focus::Confirm)]
        } else {
            vec![
                (self.password, Focus::Password),
                (self.submit, Focus::Submit),
                (self.shutdown, Focus::Shutdown),
                (self.reboot, Focus::Reboot),
            ]
        };
        entries
            .into_iter()
            .find_map(|(rect, focus)| rect.contains(x, y).then_some(focus))
    }
}
struct AvatarJob {
    directory: PathBuf,
    path: String,
    generation: u64,
}
#[derive(Default)]
struct AvatarQueue {
    job: Option<AvatarJob>,
    ready: Option<(u64, Option<Arc<image::RgbaImage>>)>,
    stop: bool,
}
struct AvatarWorker {
    queue: Arc<(Mutex<AvatarQueue>, Condvar)>,
}
impl AvatarWorker {
    fn new(wake: LoopSignal) -> Result<Self, String> {
        let queue = Arc::new((Mutex::new(AvatarQueue::default()), Condvar::new()));
        let worker = queue.clone();
        std::thread::Builder::new()
            .name("lingxi-avatar".into())
            .spawn(move || {
                loop {
                    let job = {
                        let (mut q, changed) = (worker.0.lock().unwrap(), &worker.1);
                        while q.job.is_none() && !q.stop {
                            q = changed.wait(q).unwrap();
                        }
                        if q.stop {
                            return;
                        }
                        q.job.take().unwrap()
                    };
                    let image = super::appearance::load_asset(&job.directory, &job.path)
                        .ok()
                        .map(|image| Arc::new(image::imageops::thumbnail(&image, 512, 512)));
                    let mut q = worker.0.lock().unwrap();
                    if q.stop {
                        return;
                    }
                    q.ready = Some((job.generation, image));
                    wake.wakeup();
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { queue })
    }
    fn request(&self, job: AvatarJob) {
        let mut q = self.queue.0.lock().unwrap();
        q.job = Some(job);
        self.queue.1.notify_one();
    }
    fn ready(&self) -> Option<(u64, Option<Arc<image::RgbaImage>>)> {
        self.queue.0.lock().unwrap().ready.take()
    }
}
impl Drop for AvatarWorker {
    fn drop(&mut self) {
        let mut q = self.queue.0.lock().unwrap();
        q.stop = true;
        q.job = None;
        q.ready = None;
        self.queue.1.notify_one();
    }
}

pub struct Greeter {
    pub username: String,
    pub uid: u32,
    pub password: Secret,
    pub phase: Phase,
    pub focus: Focus,
    pub confirmation: Option<Power>,
    pub feedback: String,
    pub layout: String,
    pub caps_lock: bool,
    pub clock: String,
    pub date: String,
    pub appearance: Appearance,
    pub avatar: Option<Arc<image::RgbaImage>>,
    pub revision: u64,
    pub directory: Option<PathBuf>,
    pub primary: Option<crate::compositor::outputs::OutputId>,
    bus: Option<Channel<UiRequest, UiEvent>>,
    preview: bool,
    serial: u64,
    appearance_deadline: Option<Instant>,
    clock_deadline: Instant,
    avatar_generation: u64,
    avatar_worker: Option<AvatarWorker>,
    fatal: bool,
    pressed: Option<Focus>,
    handshake_sent: bool,
    welcomed: bool,
}
impl Greeter {
    pub fn new(options: &Options) -> Result<Self, String> {
        if unsafe { libc::geteuid() } == 0 {
            return Err("The greeter must run as an ordinary service account".into());
        }
        if !options.preview {
            let limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            unsafe {
                libc::setrlimit(libc::RLIMIT_CORE, &limit);
                libc::prctl(libc::PR_SET_DUMPABLE, 0);
            }
        }
        let bus = if options.preview {
            None
        } else {
            if options.directory.is_some()
                || std::env::var("LINGXI_GREETER_FD").as_deref() != Ok("3")
            {
                return Err("Real greeter requires its private login-supervisor channel".into());
            }
            let mut credential = std::mem::MaybeUninit::<libc::ucred>::uninit();
            let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
            if unsafe {
                libc::getsockopt(
                    3,
                    libc::SOL_SOCKET,
                    libc::SO_PEERCRED,
                    credential.as_mut_ptr().cast(),
                    &mut length,
                )
            } < 0
                || unsafe { credential.assume_init() }.uid != 0
            {
                return Err("The private greeter peer must be the root supervisor".into());
            }
            if unsafe { libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
                return Err(io::Error::last_os_error().to_string());
            }
            Some(Channel::new(unsafe { UnixStream::from_raw_fd(3) }).map_err(|e| e.to_string())?)
        };
        let view = Self {
            username: if options.preview {
                std::env::var("USER").unwrap_or_else(|_| "用户".into())
            } else {
                String::new()
            },
            uid: unsafe { libc::geteuid() },
            password: Secret::default(),
            phase: Phase::Idle,
            focus: Focus::Password,
            confirmation: None,
            feedback: String::new(),
            layout: "US".into(),
            caps_lock: false,
            clock: String::new(),
            date: String::new(),
            appearance: Appearance::default(),
            avatar: None,
            revision: 1,
            directory: options.directory.clone(),
            primary: None,
            bus,
            preview: options.preview,
            serial: 0,
            appearance_deadline: Some(Instant::now()),
            clock_deadline: Instant::now(),
            avatar_generation: 0,
            avatar_worker: None,
            fatal: false,
            pressed: None,
            handshake_sent: options.preview,
            welcomed: options.preview,
        };
        Ok(view)
    }
    pub fn event_fd(&self) -> Option<i32> {
        self.bus.as_ref().map(|bus| bus.fd())
    }
    fn send(&mut self, message: UiRequest) {
        if let Some(bus) = &mut self.bus {
            if bus.send(message).is_err() {
                self.fatal = true;
            }
        }
    }
    pub fn editable(&self) -> bool {
        self.phase == Phase::Idle
            || matches!(
                self.phase,
                Phase::Busy {
                    prompt: Some(_),
                    ..
                }
            )
    }
    pub fn visible(&self) -> bool {
        matches!(
            self.phase,
            Phase::Busy {
                prompt: Some((_, PromptKind::Visible)),
                ..
            }
        )
    }
    pub fn displayed_input(&self) -> String {
        if self.visible() {
            self.password.text().to_owned()
        } else {
            "●".repeat(self.password.len().min(32))
        }
    }
    pub fn hint(&self) -> &str {
        match self.phase {
            Phase::Idle => "输入密码，按 Enter 登录",
            Phase::Busy {
                prompt: Some(_), ..
            } => "请回答系统认证提示",
            Phase::Busy { .. } => "正在验证…",
            Phase::Handoff => "正在进入桌面…",
            Phase::Power => "正在请求系统电源操作…",
        }
    }
    fn submit(&mut self) {
        if self.confirmation.is_some() || !self.welcomed {
            return;
        }
        let answer = std::mem::take(&mut self.password);
        if self.preview {
            self.feedback = "这是界面预览，不会进行密码认证".into();
            return;
        }
        match self.phase {
            Phase::Idle => {
                self.serial = self.serial.wrapping_add(1);
                let generation = self.serial;
                self.phase = Phase::Busy {
                    generation,
                    prompt: None,
                };
                self.feedback.clear();
                self.send(UiRequest::Begin { generation, answer });
            }
            Phase::Busy {
                generation,
                prompt: Some((prompt, _)),
            } => {
                self.phase = Phase::Busy {
                    generation,
                    prompt: None,
                };
                self.feedback.clear();
                self.send(UiRequest::Answer {
                    generation,
                    prompt,
                    answer,
                });
            }
            _ => (),
        }
    }
    pub fn cancel(&mut self) {
        if matches!(self.phase, Phase::Handoff | Phase::Power) {
            return;
        }
        if let Phase::Busy { generation, .. } = self.phase {
            self.send(UiRequest::Cancel { generation });
        }
        self.phase = Phase::Idle;
        self.password.clear();
        self.feedback.clear();
        self.confirmation = None;
        self.pressed = None;
        self.focus = Focus::Password;
        self.revision = self.revision.wrapping_add(1);
    }
    fn activate(&mut self, focus: Focus) {
        match focus {
            Focus::Password | Focus::Submit => self.submit(),
            Focus::Shutdown | Focus::Reboot
                if self.welcomed && !matches!(self.phase, Phase::Handoff | Phase::Power) =>
            {
                self.cancel();
                self.confirmation = Some(if focus == Focus::Shutdown {
                    Power::Shutdown
                } else {
                    Power::Reboot
                });
                self.focus = Focus::Cancel;
            }
            Focus::Cancel => {
                self.confirmation = None;
                self.focus = Focus::Password;
            }
            Focus::Confirm => {
                if let Some(action) = self.confirmation.take() {
                    self.password.clear();
                    self.phase = Phase::Power;
                    self.send(UiRequest::Power { action });
                    if self.preview {
                        self.phase = Phase::Idle;
                        self.feedback = "预览模式不会关机或重启".into();
                    }
                }
            }
            _ => (),
        }
    }
    pub fn key(&mut self, symbol: u32, character: Option<char>, ctrl: bool, shift: bool) {
        match symbol {
            0xff1b => self.cancel(),
            0x75 | 0x55 if ctrl => self.cancel(),
            0xff09 | 0xfe20 => {
                let order = if self.confirmation.is_some() {
                    vec![Focus::Cancel, Focus::Confirm]
                } else {
                    vec![
                        Focus::Password,
                        Focus::Submit,
                        Focus::Shutdown,
                        Focus::Reboot,
                    ]
                };
                let current = order.iter().position(|f| *f == self.focus).unwrap_or(0);
                self.focus = order[(current
                    + if shift || symbol == 0xfe20 {
                        order.len() - 1
                    } else {
                        1
                    })
                    % order.len()];
            }
            0xff0d | 0xff8d => self.activate(self.focus),
            0xff08 if self.editable() && self.confirmation.is_none() => {
                if ctrl {
                    self.password.clear();
                } else {
                    self.password.pop();
                }
                self.feedback.clear();
            }
            _ if !ctrl
                && self.focus == Focus::Password
                && self.editable()
                && self.confirmation.is_none() =>
            {
                if let Some(ch) = character.filter(|c| !c.is_control()) {
                    self.password.push(ch);
                    self.feedback.clear();
                }
            }
            _ => (),
        }
        self.revision = self.revision.wrapping_add(1);
    }
    pub fn button(&mut self, layout: Layout, x: f64, y: f64, pressed: bool) {
        let target = layout.target(x, y, self.confirmation.is_some());
        if pressed {
            self.pressed = target;
            if let Some(target) = target {
                self.focus = target;
                self.revision = self.revision.wrapping_add(1);
            }
            return;
        }
        let previous = self.pressed.take();
        if let Some(target) = target.filter(|target| Some(*target) == previous) {
            self.focus = target;
            if target != Focus::Password {
                self.activate(target);
            }
            self.revision = self.revision.wrapping_add(1);
        }
    }
    fn event(&mut self, event: UiEvent) {
        match event {
            UiEvent::Status { text } => self.feedback = text,
            UiEvent::Welcome {
                username,
                uid,
                appearance,
            } => {
                if username.len() > 64
                    || !lingxi_login_protocol::appearance::validate_directory(&appearance)
                {
                    self.fatal = true;
                    return;
                }
                self.username = username;
                self.welcomed = true;
                self.uid = uid;
                self.directory = Some(appearance);
                self.appearance_deadline = Some(Instant::now());
            }
            UiEvent::Prompt {
                generation,
                prompt,
                kind,
                text,
            } if matches!(self.phase,Phase::Busy{generation:current,..} if current==generation) => {
                self.password.clear();
                self.phase = Phase::Busy {
                    generation,
                    prompt: Some((prompt, kind)),
                };
                self.focus = Focus::Password;
                self.feedback = text;
            }
            UiEvent::Notice {
                generation, text, ..
            } if matches!(self.phase,Phase::Busy{generation:current,..} if current==generation) => {
                self.feedback = text
            }
            UiEvent::Failed { generation, reason } if matches!(self.phase,Phase::Busy{generation:current,..} if current==generation) =>
            {
                self.password.clear();
                self.phase = Phase::Idle;
                self.focus = Focus::Password;
                self.feedback = match reason {
                    Failure::Rejected => "认证未通过，请检查密码或系统账户限制",
                    Failure::AccountDenied => "系统账户策略拒绝登录，请从 TTY 检查",
                    Failure::Timeout => "认证超时，请重试",
                    Failure::SessionFailed => "无法建立登录会话，请从 TTY 检查",
                    Failure::Unavailable => "系统认证暂不可用，请重试",
                }
                .into();
            }
            UiEvent::Accepted { generation } if matches!(self.phase,Phase::Busy{generation:current,..} if current==generation) =>
            {
                self.password.clear();
                self.phase = Phase::Handoff;
                self.feedback.clear();
            }
            UiEvent::PowerFailed {} => {
                self.phase = Phase::Idle;
                self.focus = Focus::Password;
                self.feedback = "系统策略或其他会话阻止了此电源操作".into();
            }
            UiEvent::Exit {} if self.phase == Phase::Handoff => self.fatal = true,
            _ => (), // generation checks discard cancelled or late replies
        }
        self.revision = self.revision.wrapping_add(1);
    }
    pub fn poll(&mut self) {
        if let Some(bus) = &mut self.bus {
            match bus.receive() {
                Ok(events) => {
                    for event in events {
                        self.event(event);
                    }
                }
                Err(_) => self.fatal = true,
            }
        }
    }
    fn clock(&mut self, now: Instant) {
        if now < self.clock_deadline {
            return;
        }
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let seconds = elapsed.as_secs() as libc::time_t;
        let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
        if !unsafe { libc::localtime_r(&seconds, local.as_mut_ptr()) }.is_null() {
            let local = unsafe { local.assume_init() };
            self.clock = format!("{:02}:{:02}", local.tm_hour, local.tm_min);
            self.date = format!(
                "{}月{}日  星期{}",
                local.tm_mon + 1,
                local.tm_mday,
                ["日", "一", "二", "三", "四", "五", "六"][(local.tm_wday as usize).min(6)]
            );
            self.revision = self.revision.wrapping_add(1);
        }
        self.clock_deadline =
            now + Duration::from_millis(60000 - (elapsed.as_millis() % 60000) as u64);
    }
    fn tick(&mut self, wake: &LoopSignal) -> bool {
        let now = Instant::now();
        self.clock(now);
        let mut background = false;
        if self.appearance_deadline.is_some_and(|d| now >= d) {
            self.appearance_deadline = self
                .directory
                .as_ref()
                .map(|_| now + Duration::from_secs(1));
            if let Some(directory) = &self.directory {
                if let Ok(value) = Appearance::load(directory) {
                    if value != self.appearance {
                        background = value.background != self.appearance.background;
                        if value.avatar != self.appearance.avatar {
                            self.avatar = None;
                            self.avatar_generation += 1;
                            if let Some(path) = &value.avatar.path {
                                if self.avatar_worker.is_none() {
                                    self.avatar_worker = AvatarWorker::new(wake.clone()).ok();
                                }
                                if let Some(worker) = &self.avatar_worker {
                                    worker.request(AvatarJob {
                                        directory: directory.clone(),
                                        path: path.clone(),
                                        generation: self.avatar_generation,
                                    });
                                }
                            }
                        }
                        self.appearance = value;
                        self.revision = self.revision.wrapping_add(1);
                    }
                }
            }
        }
        if let Some(worker) = &self.avatar_worker {
            if let Some((generation, image)) = worker.ready() {
                if generation == self.avatar_generation {
                    self.avatar = image;
                    self.revision = self.revision.wrapping_add(1);
                }
            }
        }
        background
    }
    pub fn deadline(&self) -> Instant {
        let mut deadline = self.clock_deadline;
        if let Some(appearance) = self.appearance_deadline {
            deadline = deadline.min(appearance);
        }
        if self.bus.as_ref().is_some_and(|b| b.pending()) {
            deadline = deadline.min(Instant::now() + Duration::from_millis(10));
        }
        deadline
    }
}
impl crate::compositor::LingxiState {
    pub(crate) fn set_greeter(&mut self, options: Option<&Options>) -> Result<(), String> {
        if let Some(options) = options {
            self.greeter = Some(Greeter::new(options)?);
            if let Some(keyboard) = self.seat.get_keyboard() {
                let layout = std::env::var("LINGXI_GREETER_LAYOUT").unwrap_or_else(|_| "us".into());
                keyboard
                    .set_xkb_config(
                        self,
                        smithay::input::keyboard::XkbConfig {
                            layout: &layout,
                            ..Default::default()
                        },
                    )
                    .map_err(|e| format!("Cannot configure login keyboard: {e}"))?;
            }
            self.config.no_autostart = true;
            self.config.notifications.enabled = false;
            self.config.binds.clear();
            self.keybinds = Arc::new(Vec::new());
            self.config.wallpaper = crate::config::wallpaper::WallpaperConfig {
                color: [0.11, 0.15, 0.21],
                ..Default::default()
            };
            self.wallpapers.use_solid_fallback();
            self.refresh_wallpapers(false);
        }
        Ok(())
    }
    pub(crate) fn tick_greeter(&mut self) {
        let Some(greeter) = &mut self.greeter else {
            return;
        };
        let previous = greeter.revision;
        let primary = self.outputs.primary_id();
        if greeter.primary.is_some() && greeter.primary != primary {
            greeter.cancel();
        }
        greeter.poll();
        greeter.primary = primary;
        if primary.is_some() && !greeter.handshake_sent {
            greeter.send(UiRequest::Hello {});
            greeter.handshake_sent = true;
        }
        let background = greeter.tick(&self.loop_signal);
        if let Some(keyboard) = self.seat.get_keyboard() {
            let caps = keyboard.modifier_state().caps_lock;
            let layout = keyboard.with_xkb_state(self, |context| {
                let xkb = context.xkb().lock().unwrap();
                xkb.layout_name(xkb.active_layout()).to_owned()
            });
            let greeter = self.greeter.as_mut().unwrap();
            if caps != greeter.caps_lock || layout != greeter.layout {
                greeter.caps_lock = caps;
                greeter.layout = layout;
                greeter.revision = greeter.revision.wrapping_add(1);
            }
        }
        let greeter = self.greeter.as_ref().unwrap();
        if greeter.fatal {
            self.shutdown_requested = true;
        }
        if background {
            let b = &greeter.appearance.background;
            self.config.wallpaper.color = b.color;
            self.config.wallpaper.path = if b.kind == Kind::Image {
                b.path
                    .as_ref()
                    .and_then(|p| greeter.directory.as_ref().map(|d| d.join(p)))
            } else {
                None
            };
            self.config.wallpaper.mode = match b.mode {
                Mode::Fill => crate::config::wallpaper::WallpaperMode::Fill,
                Mode::Fit => crate::config::wallpaper::WallpaperMode::Fit,
                Mode::Center => crate::config::wallpaper::WallpaperMode::Center,
                Mode::Stretch => crate::config::wallpaper::WallpaperMode::Stretch,
            };
            self.refresh_wallpapers(true);
        }
        if self.greeter.as_ref().unwrap().revision != previous {
            self.mark_dirty();
        }
    }
    pub(crate) fn greeter_button(&mut self, pressed: bool) {
        let Some((id, output)) = self
            .outputs
            .primary_id()
            .and_then(|id| self.outputs.output(id).map(|o| (id, o)))
        else {
            return;
        };
        let Some(geo) = self.space.output_geometry(output) else {
            return;
        };
        let local = self.pointer_location - geo.loc.to_f64();
        if let Some(greeter) = &mut self.greeter {
            if greeter.primary == Some(id) {
                greeter.button(
                    Layout::scaled(geo.size.w, geo.size.h, greeter.appearance.ui_scale),
                    local.x,
                    local.y,
                    pressed,
                );
                self.mark_dirty();
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn panel_is_output_local_and_password_stays_near_vertical_center() {
        for (w, h) in [(1920, 1080), (3840, 2160), (640, 480)] {
            let l = Layout::new(w, h);
            assert!((l.card.x + l.card.w / 2. - w as f32 / 2.).abs() < 1.);
            assert!((l.password.y + l.password.h / 2. - h as f32 / 2.).abs() < 4.);
            assert!(l.card.x >= 0. && l.card.x + l.card.w <= w as f32);
            assert_eq!(
                l.target(l.password.x as f64 + 1., l.password.y as f64 + 1., false),
                Some(Focus::Password)
            );
        }
    }
    #[test]
    fn cancelled_success_is_ignored_and_power_always_has_confirmation() {
        let mut view = Greeter::new(&Options {
            preview: true,
            ..Default::default()
        })
        .unwrap();
        view.phase = Phase::Busy {
            generation: 7,
            prompt: Some((2, PromptKind::Hidden)),
        };
        view.password.push('x');
        view.cancel();
        view.event(UiEvent::Accepted { generation: 7 });
        assert_eq!(view.phase, Phase::Idle);
        assert!(view.password.is_empty());
        view.activate(Focus::Shutdown);
        assert_eq!(view.confirmation, Some(Power::Shutdown));
        assert_eq!(view.focus, Focus::Cancel);
        view.key(0xff0d, None, false, false);
        assert!(view.confirmation.is_none());
        assert_eq!(view.phase, Phase::Idle);
    }
    #[test]
    fn cosmetic_reload_keeps_an_active_prompt_and_password() {
        let directory = std::env::temp_dir().join(format!(
            "lingxi-login-hot-appearance-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let mut view = Greeter::new(&Options {
            preview: true,
            directory: Some(directory.clone()),
        })
        .unwrap();
        view.phase = Phase::Busy {
            generation: 4,
            prompt: Some((3, PromptKind::Hidden)),
        };
        view.password.push('p');
        std::fs::write(
            directory.join("appearance.toml"),
            "[background]\nkind='solid'\ncolor=[0.2,0.3,0.4]\npath='unused.png'\n",
        )
        .unwrap();
        let event_loop = smithay::reexports::calloop::EventLoop::<()>::try_new().unwrap();
        assert!(view.tick(&event_loop.get_signal()));
        assert_eq!(view.appearance.background.color, [0.2, 0.3, 0.4]);
        assert_eq!(view.password.text(), "p");
        assert!(matches!(view.phase, Phase::Busy { generation: 4, .. }));
        std::fs::write(directory.join("appearance.toml"), "username='root'").unwrap();
        view.appearance_deadline = Some(Instant::now());
        assert!(!view.tick(&event_loop.get_signal()));
        assert_eq!(view.appearance.background.color, [0.2, 0.3, 0.4]);
        assert_eq!(view.password.text(), "p");
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn private_input_flow_handles_repeated_submit_visible_prompts_and_cancellation() {
        let (ui, parent) = UnixStream::pair().unwrap();
        let mut parent = Channel::<UiEvent, UiRequest>::new(parent).unwrap();
        let mut view = Greeter::new(&Options {
            preview: true,
            ..Default::default()
        })
        .unwrap();
        view.preview = false;
        view.bus = Some(Channel::new(ui).unwrap());
        for ch in "private-fixture".chars() {
            view.key(ch as u32, Some(ch), false, false);
        }
        assert_eq!(view.displayed_input(), "●".repeat(15));
        view.key(0xff0d, None, false, false);
        assert!(view.password.is_empty());
        let requests = parent.receive().unwrap();
        assert!(
            matches!(&requests[0],UiRequest::Begin{generation:1,answer} if answer.text()=="private-fixture")
        );
        view.key(0xff0d, None, false, false);
        assert!(parent.receive().unwrap().is_empty());
        view.event(UiEvent::Prompt {
            generation: 1,
            prompt: 2,
            kind: PromptKind::Visible,
            text: "test response".into(),
        });
        view.key('x' as u32, Some('x'), false, false);
        assert_eq!(view.displayed_input(), "x");
        view.key(0xff0d, None, false, false);
        assert!(
            matches!(&parent.receive().unwrap()[0],UiRequest::Answer{generation:1,prompt:2,answer} if answer.text()=="x")
        );
        view.cancel();
        assert!(matches!(
            &parent.receive().unwrap()[0],
            UiRequest::Cancel { generation: 1 }
        ));
        view.event(UiEvent::Accepted { generation: 1 });
        assert_eq!(view.phase, Phase::Idle);
        assert!(!view.fatal);
    }
    #[test]
    fn mouse_release_requires_a_matching_press_before_power_confirmation() {
        let mut view = Greeter::new(&Options {
            preview: true,
            ..Default::default()
        })
        .unwrap();
        let layout = Layout::new(1920, 1080);
        let (x, y) = (
            layout.shutdown.x as f64 + 12.,
            layout.shutdown.y as f64 + 12.,
        );
        view.button(layout, x, y, false);
        assert!(view.confirmation.is_none());
        view.button(layout, 0., 0., true);
        view.button(layout, x, y, false);
        assert!(view.confirmation.is_none());
        view.button(layout, x, y, true);
        view.button(layout, x, y, false);
        assert_eq!(view.confirmation, Some(Power::Shutdown));
        assert_eq!(view.focus, Focus::Cancel);
    }
    #[test]
    fn ui_scaling_preserves_center_and_mouse_geometry() {
        for scale in [1., 1.5, 2.] {
            let layout = Layout::scaled(3840, 2160, scale);
            assert_eq!(layout.factor, scale);
            assert!((layout.card.x + layout.card.w / 2. - 1920.).abs() < 1.);
            assert!((layout.password.y + layout.password.h / 2. - 1080.).abs() <= 2.);
            assert_eq!(
                layout.target(
                    layout.password.x as f64 + 1.,
                    layout.password.y as f64 + 1.,
                    false
                ),
                Some(Focus::Password)
            );
        }
    }
}
