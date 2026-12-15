//! System PAM authentication; production callers run in a fresh worker process.

pub(crate) mod process;

use pam_sys::{types::*, wrapped};
use std::{
    ffi::{CStr, CString},
    os::raw::{c_int, c_void},
    ptr,
};

pub fn erase_password(password: &mut String) {
    // SAFETY: zeroes preserve UTF-8; the vector is exclusively borrowed.
    unsafe {
        let bytes = password.as_mut_vec();
        for offset in 0..bytes.capacity() {
            ptr::write_volatile(bytes.as_mut_ptr().add(offset), 0);
        }
    }
    password.clear();
}

fn current_username() -> Result<String, String> {
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0u8; 16384];
    let mut result = ptr::null_mut();
    // SAFETY: writable record and bounded buffer; pw_name is read before buffer drops.
    unsafe {
        let status = libc::getpwuid_r(
            libc::geteuid(),
            record.as_mut_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            &mut result,
        );
        if status != 0 || result.is_null() || (*result).pw_name.is_null() {
            return Err("Cannot resolve session user".into());
        }
        CStr::from_ptr((*result).pw_name)
            .to_str()
            .map(str::to_owned)
            .map_err(|_| "Invalid session username".into())
    }
}

pub(crate) fn authenticate(password: &str, service: &str) -> process::Outcome {
    classify(verify_password(password, service))
}
enum Failure {
    Authentication(PamReturnCode),
    Account(PamReturnCode),
}
fn classify(result: Result<(), Failure>) -> process::Outcome {
    use process::Outcome;
    match result {
        Ok(()) => Outcome::Authenticated,
        Err(Failure::Authentication(
            PamReturnCode::AUTH_ERR | PamReturnCode::USER_UNKNOWN | PamReturnCode::MAXTRIES,
        )) => Outcome::Rejected,
        Err(Failure::Account(PamReturnCode::AUTHINFO_UNAVAIL | PamReturnCode::SYSTEM_ERR)) => {
            Outcome::Unavailable
        }
        Err(Failure::Account(_)) => Outcome::AccountDenied,
        Err(_) => Outcome::Unavailable,
    }
}
struct Conversation {
    password: *const std::os::raw::c_char,
    answered: bool,
}
fn verify_password(password: &str, service: &str) -> Result<(), Failure> {
    verify_with(password, |username, conv, handle| {
        wrapped::start(service, Some(username), conv, handle)
    })
}
fn verify_with(
    password: &str,
    start: impl FnOnce(&str, &PamConversation, *mut *mut PamHandle) -> PamReturnCode,
) -> Result<(), Failure> {
    let username =
        current_username().map_err(|_| Failure::Authentication(PamReturnCode::SYSTEM_ERR))?;
    let pw =
        CString::new(password).map_err(|_| Failure::Authentication(PamReturnCode::CONV_ERR))?;
    let mut conversation = Conversation {
        password: pw.as_ptr(),
        answered: false,
    };
    let conv = PamConversation {
        conv: Some(pam_conversation),
        data_ptr: (&mut conversation as *mut Conversation).cast(),
    };
    let mut handle = ptr::null_mut();
    // Use the distribution's existing login policy; no custom PAM file is installed.
    let status = start(&username, &conv, &mut handle);
    let result = if status != PamReturnCode::SUCCESS || handle.is_null() {
        if !handle.is_null() {
            // SAFETY: PAM supplied this non-null handle.
            wrapped::end(unsafe { &mut *handle }, status);
        }
        Err(Failure::Authentication(
            if status == PamReturnCode::SUCCESS {
                PamReturnCode::SYSTEM_ERR
            } else {
                status
            },
        ))
    } else {
        // SAFETY: pam_start succeeded and supplied a live handle, ended once below.
        let handle = unsafe { &mut *handle };
        let mut status = wrapped::authenticate(handle, PamFlag::NONE);
        let account = status == PamReturnCode::SUCCESS;
        if account {
            status = wrapped::acct_mgmt(handle, PamFlag::NONE);
        }
        wrapped::end(handle, status);
        if status == PamReturnCode::SUCCESS {
            Ok(())
        } else {
            Err(if account {
                Failure::Account(status)
            } else {
                Failure::Authentication(status)
            })
        }
    };
    let mut bytes = pw.into_bytes_with_nul();
    for byte in &mut bytes {
        // SAFETY: exclusively borrowed live byte; volatile prevents elision.
        unsafe {
            ptr::write_volatile(byte, 0);
        }
    }
    result
}

#[cfg(test)]
pub(crate) fn authenticate_fixture(
    password: &str,
    service: &str,
    directory: &std::path::Path,
) -> process::Outcome {
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn pam_start_confdir(
            service: *const std::os::raw::c_char,
            user: *const std::os::raw::c_char,
            conversation: *const PamConversation,
            directory: *const std::os::raw::c_char,
            handle: *mut *mut PamHandle,
        ) -> c_int;
    }
    let directory = CString::new(directory.as_os_str().as_bytes()).unwrap();
    let service = CString::new(service).unwrap();
    classify(verify_with(password, |username, conv, handle| {
        let user = CString::new(username).unwrap();
        // SAFETY: test-owned valid C strings, live conversation and writable PAM handle.
        unsafe {
            PamReturnCode::from(pam_start_confdir(
                service.as_ptr(),
                user.as_ptr(),
                conv,
                directory.as_ptr(),
                handle,
            ))
        }
    }))
}

extern "C" fn pam_conversation(
    count: c_int,
    messages: *mut *mut PamMessage,
    reply: *mut *mut PamResponse,
    password: *mut c_void,
) -> c_int {
    if reply.is_null() {
        return PamReturnCode::CONV_ERR as c_int;
    }
    // SAFETY: PAM's ABI supplies valid arrays when non-null. Count is bounded,
    // every message/allocation is checked, partial replies are freed on failure.
    unsafe {
        *reply = ptr::null_mut();
        if !(1..=32).contains(&count) || messages.is_null() || password.is_null() {
            return PamReturnCode::CONV_ERR as c_int;
        }
        let conversation = &mut *password.cast::<Conversation>();
        let responses =
            libc::calloc(count as usize, std::mem::size_of::<PamResponse>()) as *mut PamResponse;
        if responses.is_null() {
            return PamReturnCode::BUF_ERR as c_int;
        }
        for i in 0..count as usize {
            let message = *messages.add(i);
            let valid = if message.is_null() {
                false
            } else {
                match (*message).msg_style {
                    1 => {
                        if conversation.answered {
                            false
                        } else {
                            conversation.answered = true;
                            (*responses.add(i)).resp = libc::strdup(conversation.password);
                            !(*responses.add(i)).resp.is_null()
                        }
                    }
                    3 | 4 => true,
                    _ => false, // Never return a password to an echo-on prompt.
                }
            };
            if !valid {
                for j in 0..=i {
                    let value = (*responses.add(j)).resp;
                    if !value.is_null() {
                        for offset in 0..libc::strlen(value) {
                            ptr::write_volatile(value.add(offset), 0);
                        }
                    }
                    libc::free(value.cast());
                }
                libc::free(responses.cast());
                return PamReturnCode::CONV_ERR as c_int;
            }
        }
        *reply = responses;
        PamReturnCode::SUCCESS as c_int
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_conversation_does_not_allocate() {
        let mut response = ptr::dangling_mut();
        assert_eq!(
            pam_conversation(-1, ptr::null_mut(), &mut response, ptr::null_mut()),
            PamReturnCode::CONV_ERR as c_int
        );
        assert!(response.is_null());
    }
    #[test]
    fn echo_on_prompt_is_rejected_and_response_cleared() {
        let mut message = PamMessage {
            msg_style: 2,
            msg: ptr::null(),
        };
        let mut message_ptr = &mut message as *mut _;
        let mut response = ptr::null_mut();
        let password = CString::new("test-only").unwrap();
        let mut conversation = Conversation {
            password: password.as_ptr(),
            answered: false,
        };
        assert_eq!(
            pam_conversation(
                1,
                &mut message_ptr,
                &mut response,
                (&mut conversation as *mut Conversation).cast()
            ),
            PamReturnCode::CONV_ERR as c_int
        );
        assert!(response.is_null());
    }
}
