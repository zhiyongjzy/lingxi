//! PAM authentication; called only on the authentication worker thread.

use pam_sys::{types::*, wrapped};
use std::{
    ffi::{CStr, CString},
    os::raw::{c_int, c_void},
    ptr,
};

pub fn erase_password(password: &mut String) {
    // SAFETY: zeroes preserve UTF-8; the vector is exclusively borrowed.
    unsafe {
        for byte in password.as_mut_vec() {
            ptr::write_volatile(byte, 0);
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

pub fn verify_password(password: &str) -> Result<(), String> {
    let username = current_username()?;
    let pw = CString::new(password).map_err(|_| "Invalid password".to_string())?;
    let conv = PamConversation {
        conv: Some(pam_conversation),
        data_ptr: pw.as_ptr() as *mut c_void,
    };
    let mut handle = ptr::null_mut();
    // Use the distribution's existing login policy; no custom PAM file is installed.
    let status = wrapped::start("login", Some(&username), &conv, &mut handle);
    let result = if status != PamReturnCode::SUCCESS || handle.is_null() {
        if !handle.is_null() {
            // SAFETY: PAM supplied this non-null handle.
            wrapped::end(unsafe { &mut *handle }, status);
        }
        Err("Authentication unavailable".into())
    } else {
        // SAFETY: pam_start succeeded and supplied a live handle, ended once below.
        let handle = unsafe { &mut *handle };
        let mut status = wrapped::authenticate(handle, PamFlag::NONE);
        if status == PamReturnCode::SUCCESS {
            status = wrapped::acct_mgmt(handle, PamFlag::NONE);
        }
        wrapped::end(handle, status);
        if status == PamReturnCode::SUCCESS {
            Ok(())
        } else {
            Err("Authentication failed".into())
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
                        (*responses.add(i)).resp = libc::strdup(password.cast());
                        !(*responses.add(i)).resp.is_null()
                    }
                    3 | 4 => true,
                    _ => false, // Never return a password to an echo-on prompt.
                }
            };
            if !valid {
                for j in 0..=i {
                    libc::free((*responses.add(j)).resp.cast());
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
        assert_eq!(
            pam_conversation(
                1,
                &mut message_ptr,
                &mut response,
                password.as_ptr() as *mut _
            ),
            PamReturnCode::CONV_ERR as c_int
        );
        assert!(response.is_null());
    }
}
