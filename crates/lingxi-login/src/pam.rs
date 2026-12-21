//! A PAM transaction belongs to one fresh worker, including the whole session.
use lingxi_login_protocol::{Failure, PromptKind, WorkerCommand, WorkerEvent, channel::Channel};
use pam_sys::{types::*, wrapped};
use std::{
    ffi::CStr,
    os::raw::{c_int, c_void},
    ptr,
    sync::atomic::Ordering,
};

pub type Bus = Channel<WorkerEvent, WorkerCommand>;
struct Conversation {
    pub bus: Bus,
    prompt: u64,
}
pub struct Pam {
    handle: *mut PamHandle,
    conversation: Box<Conversation>,
    opened: bool,
    credentials: bool,
}
impl Pam {
    pub fn new(service: &str, user: &str, bus: Bus) -> Result<Self, String> {
        Self::with_start(bus, |conv, handle| {
            wrapped::start(service, Some(user), conv, handle)
        })
    }
    fn with_start(
        bus: Bus,
        start: impl FnOnce(&PamConversation, *mut *mut PamHandle) -> PamReturnCode,
    ) -> Result<Self, String> {
        let mut conversation = Box::new(Conversation { bus, prompt: 0 });
        let conv = PamConversation {
            conv: Some(converse),
            data_ptr: (&mut *conversation as *mut Conversation).cast(),
        };
        let mut handle = ptr::null_mut();
        let status = start(&conv, &mut handle);
        if status != PamReturnCode::SUCCESS || handle.is_null() {
            if !handle.is_null() {
                wrapped::end(unsafe { &mut *handle }, status);
            }
            return Err("Cannot start PAM transaction".into());
        }
        Ok(Self {
            handle,
            conversation,
            opened: false,
            credentials: false,
        })
    }
    fn handle(&mut self) -> &mut PamHandle {
        unsafe { &mut *self.handle }
    }
    pub fn bus(&mut self) -> &mut Bus {
        &mut self.conversation.bus
    }
    pub fn authenticate(&mut self, expected: &str) -> Result<(), Failure> {
        let status = wrapped::authenticate(self.handle(), PamFlag::NONE);
        if status != PamReturnCode::SUCCESS {
            return Err(match status {
                PamReturnCode::AUTH_ERR | PamReturnCode::MAXTRIES | PamReturnCode::USER_UNKNOWN => {
                    Failure::Rejected
                }
                _ => Failure::Unavailable,
            });
        }
        let status = wrapped::acct_mgmt(self.handle(), PamFlag::NONE);
        if status != PamReturnCode::SUCCESS {
            return Err(Failure::AccountDenied);
        }
        // A configured single account cannot be replaced by a PAM conversation.
        let mut user = ptr::null();
        if wrapped::get_item(self.handle(), PamItemType::USER, &mut user) != PamReturnCode::SUCCESS
            || user.is_null()
            || unsafe { CStr::from_ptr(user.cast()) }.to_bytes() != expected.as_bytes()
        {
            return Err(Failure::AccountDenied);
        }
        Ok(())
    }
    pub fn environment(&mut self, name: &str) -> Option<String> {
        wrapped::getenv(self.handle(), name).map(str::to_owned)
    }
    pub fn open(&mut self, seat: &str, vt: u32, greeter: bool) -> Result<(), String> {
        let tty = std::ffi::CString::new(format!("/dev/tty{vt}")).unwrap();
        let status = PamReturnCode::from(unsafe {
            pam_sys::raw::pam_set_item(self.handle, PamItemType::TTY as c_int, tty.as_ptr().cast())
        });
        if status != PamReturnCode::SUCCESS {
            return Err("Cannot set PAM TTY".into());
        }
        for value in [
            format!(
                "XDG_SESSION_CLASS={}",
                if greeter { "greeter" } else { "user" }
            ),
            "XDG_SESSION_TYPE=wayland".into(),
            format!("XDG_SEAT={seat}"),
            format!("XDG_VTNR={vt}"),
            "XDG_SESSION_DESKTOP=Lingxi".into(),
        ] {
            if wrapped::putenv(self.handle(), &value) != PamReturnCode::SUCCESS {
                return Err("Cannot prepare PAM session environment".into());
            }
        }
        if wrapped::setcred(self.handle(), PamFlag::ESTABLISH_CRED) != PamReturnCode::SUCCESS {
            return Err("Cannot establish PAM credentials".into());
        }
        self.credentials = true;
        if wrapped::open_session(self.handle(), PamFlag::NONE) != PamReturnCode::SUCCESS {
            return Err("Cannot open PAM session".into());
        }
        self.opened = true;
        Ok(())
    }
}
impl Drop for Pam {
    fn drop(&mut self) {
        if self.opened {
            wrapped::close_session(self.handle(), PamFlag::NONE);
        }
        if self.credentials {
            wrapped::setcred(self.handle(), PamFlag::DELETE_CRED);
        }
        wrapped::end(self.handle(), PamReturnCode::SUCCESS);
    }
}

extern "C" fn converse(
    count: c_int,
    messages: *mut *mut PamMessage,
    reply: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conversation(count, messages, reply, data)
    }))
    .unwrap_or(PamReturnCode::CONV_ERR as c_int)
}
fn conversation(
    count: c_int,
    messages: *mut *mut PamMessage,
    reply: *mut *mut PamResponse,
    data: *mut c_void,
) -> c_int {
    if reply.is_null() {
        return PamReturnCode::CONV_ERR as c_int;
    }
    unsafe {
        *reply = ptr::null_mut();
    }
    if !(1..=32).contains(&count) || messages.is_null() || data.is_null() {
        return PamReturnCode::CONV_ERR as c_int;
    }
    let ctx = unsafe { &mut *data.cast::<Conversation>() };
    let responses = unsafe { libc::calloc(count as usize, std::mem::size_of::<PamResponse>()) }
        .cast::<PamResponse>();
    if responses.is_null() {
        return PamReturnCode::BUF_ERR as c_int;
    }
    let result = (|| {
        for at in 0..count as usize {
            if crate::process::STOP.load(Ordering::SeqCst) {
                return Err(());
            }
            let message = unsafe { *messages.add(at) };
            if message.is_null() {
                return Err(());
            }
            let message = unsafe { &*message };
            let text = if message.msg.is_null() {
                String::new()
            } else {
                let n = unsafe { libc::strnlen(message.msg, 4096) };
                String::from_utf8_lossy(unsafe {
                    std::slice::from_raw_parts(message.msg.cast::<u8>(), n)
                })
                .chars()
                .filter(|c| !c.is_control() || *c == '\n')
                .collect::<String>()
            };
            match message.msg_style {
                1 | 2 => {
                    ctx.prompt += 1;
                    let prompt = ctx.prompt;
                    ctx.bus
                        .send(WorkerEvent::Prompt {
                            prompt,
                            kind: if message.msg_style == 1 {
                                PromptKind::Hidden
                            } else {
                                PromptKind::Visible
                            },
                            text,
                        })
                        .map_err(|_| ())?;
                    let answer = 'answer: loop {
                        if crate::process::STOP.load(Ordering::SeqCst) {
                            return Err(());
                        }
                        for command in ctx.bus.wait(1000).map_err(|_| ())? {
                            match command {
                                WorkerCommand::Answer { prompt: id, answer } if id == prompt => {
                                    break 'answer answer;
                                }
                                WorkerCommand::Stop {} => return Err(()),
                                _ => return Err(()), // unexpected/stale replies fail closed
                            }
                        }
                    };
                    let bytes = answer.bytes();
                    let value = unsafe { libc::calloc(bytes.len() + 1, 1) }.cast::<libc::c_char>();
                    if value.is_null() {
                        return Err(());
                    }
                    unsafe {
                        ptr::copy_nonoverlapping(bytes.as_ptr(), value.cast(), bytes.len());
                        (*responses.add(at)).resp = value;
                    }
                }
                3 | 4 => ctx
                    .bus
                    .send(WorkerEvent::Notice {
                        text,
                        error: message.msg_style == 3,
                    })
                    .map_err(|_| ())?,
                _ => return Err(()),
            }
        }
        Ok(())
    })();
    if result.is_err() {
        for at in 0..count as usize {
            let value = unsafe { (*responses.add(at)).resp };
            if !value.is_null() {
                unsafe {
                    libc::explicit_bzero(value.cast(), libc::strlen(value));
                    libc::free(value.cast());
                }
            }
        }
        unsafe { libc::free(responses.cast()) };
        return PamReturnCode::CONV_ERR as c_int;
    }
    unsafe {
        *reply = responses;
    }
    PamReturnCode::SUCCESS as c_int
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{ffi::CString, os::unix::net::UnixStream};
    unsafe extern "C" {
        fn pam_start_confdir(
            service: *const libc::c_char,
            user: *const libc::c_char,
            conv: *const PamConversation,
            directory: *const libc::c_char,
            handle: *mut *mut PamHandle,
        ) -> c_int;
    }
    #[test]
    fn multiple_pam_prompts_reject_stale_replies_and_close_the_exact_transaction() {
        use lingxi_login_protocol::Secret;
        let dir =
            std::env::temp_dir().join(format!("lingxi-login-conversation-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let module = dir.join("fixture.so");
        assert!(
            std::process::Command::new("cc")
                .args(["-shared", "-fPIC", "-Wall", "-Wextra"])
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/auth-fixture.c"))
                .arg("-o")
                .arg(&module)
                .arg("-lpam")
                .status()
                .unwrap()
                .success()
        );
        for case in ["success", "stale", "cancel"] {
            let record = dir.join(format!("{case}.log"));
            std::fs::write(
                dir.join(case),
                format!(
                    "auth required {} {}\naccount required {} {}\nsession required {} {}\n",
                    module.display(),
                    record.display(),
                    module.display(),
                    record.display(),
                    module.display(),
                    record.display()
                ),
            )
            .unwrap();
            let (worker, parent) = UnixStream::pair().unwrap();
            let mut parent = Channel::<WorkerCommand, WorkerEvent>::new(parent).unwrap();
            let fixture = std::thread::spawn(move || {
                for (at, value) in ["fixture-password", "fixture-visible", "fixture-otp"]
                    .into_iter()
                    .enumerate()
                {
                    let prompt = loop {
                        let messages = parent.wait(1000).unwrap();
                        if !messages.is_empty() {
                            break messages;
                        }
                    };
                    let WorkerEvent::Prompt { prompt, kind, .. } = &prompt[0] else {
                        panic!("expected prompt");
                    };
                    assert_eq!(*prompt, (at + 1) as u64);
                    assert_eq!(
                        *kind,
                        if at == 1 {
                            PromptKind::Visible
                        } else {
                            PromptKind::Hidden
                        }
                    );
                    if case == "cancel" {
                        parent.send(WorkerCommand::Stop {}).unwrap();
                        break;
                    }
                    parent
                        .send(WorkerCommand::Answer {
                            prompt: if case == "stale" { 99 } else { *prompt },
                            answer: Secret::from_text(value).unwrap(),
                        })
                        .unwrap();
                    if case == "stale" {
                        break;
                    }
                }
            });
            let directory = CString::new(dir.to_str().unwrap()).unwrap();
            let service = CString::new(case).unwrap();
            let mut pam = Pam::with_start(Bus::new(worker).unwrap(), |conv, handle| unsafe {
                PamReturnCode::from(pam_start_confdir(
                    service.as_ptr(),
                    c"fixture".as_ptr(),
                    conv,
                    directory.as_ptr(),
                    handle,
                ))
            })
            .unwrap();
            let result = pam.authenticate("fixture");
            if case == "success" {
                assert_eq!(result, Ok(()));
                pam.open("seat0", 7, false).unwrap();
            } else {
                assert_eq!(result, Err(Failure::Unavailable));
            }
            drop(pam);
            fixture.join().unwrap();
            if case == "success" {
                assert_eq!(
                    std::fs::read_to_string(record).unwrap(),
                    "authenticated\naccount\nestablish\nopen\nclose\ndelete\n"
                );
            } else {
                assert!(!record.exists());
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn private_pam_stacks_cover_account_policy_and_open_close_without_system_login() {
        for (name, auth, account, expected) in [
            ("permit", "pam_permit.so", "pam_permit.so", Ok(())),
            (
                "deny",
                "pam_deny.so",
                "pam_permit.so",
                Err(Failure::Rejected),
            ),
            (
                "account",
                "pam_permit.so",
                "pam_deny.so",
                Err(Failure::AccountDenied),
            ),
        ] {
            let dir = std::env::temp_dir()
                .join(format!("lingxi-login-pam-{}-{name}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(name),format!("auth required {auth}\naccount required {account}\nsession required pam_permit.so\n")).unwrap();
            let (worker, _parent) = UnixStream::pair().unwrap();
            let directory = CString::new(dir.to_str().unwrap()).unwrap();
            let service = CString::new(name).unwrap();
            let user = c"fixture";
            let mut pam = Pam::with_start(Bus::new(worker).unwrap(), |conv, handle| unsafe {
                PamReturnCode::from(pam_start_confdir(
                    service.as_ptr(),
                    user.as_ptr(),
                    conv,
                    directory.as_ptr(),
                    handle,
                ))
            })
            .unwrap();
            assert_eq!(pam.authenticate("fixture"), expected);
            if expected.is_ok() {
                pam.open("seat0", 7, false).unwrap();
            }
            drop(pam);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
    #[test]
    fn invalid_conversation_is_rejected_before_allocating() {
        let mut reply = ptr::dangling_mut();
        assert_eq!(
            converse(0, ptr::null_mut(), &mut reply, ptr::null_mut()),
            PamReturnCode::CONV_ERR as c_int
        );
        assert!(reply.is_null());
    }
}
