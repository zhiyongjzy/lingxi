use std::{
    ffi::{CStr, CString},
    path::PathBuf,
};

pub struct Identity {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
    pub shell: String,
    pub groups: Vec<u32>,
}
impl Identity {
    pub fn lookup(name: &str) -> Result<Self, String> {
        if !crate::config::identifier(name) {
            return Err("Invalid account name".into());
        }
        let name = CString::new(name).map_err(|_| "Invalid account")?;
        let mut buffer = vec![0; 65536];
        let mut passwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut found = std::ptr::null_mut();
        let result = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                passwd.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut found,
            )
        };
        if result != 0 || found.is_null() {
            return Err("Configured account is unavailable".into());
        }
        let pw = unsafe { passwd.assume_init() };
        let text =
            |p: *const libc::c_char| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        let mut count = 0;
        unsafe { libc::getgrouplist(name.as_ptr(), pw.pw_gid, std::ptr::null_mut(), &mut count) };
        if !(1..=4096).contains(&count) {
            return Err("Account group list exceeds limit".into());
        }
        let mut groups = vec![0; count as usize];
        if unsafe { libc::getgrouplist(name.as_ptr(), pw.pw_gid, groups.as_mut_ptr(), &mut count) }
            < 0
        {
            return Err("Cannot resolve account groups".into());
        }
        groups.truncate(count as usize);
        Ok(Self {
            name: text(pw.pw_name),
            uid: pw.pw_uid,
            gid: pw.pw_gid,
            home: text(pw.pw_dir).into(),
            shell: text(pw.pw_shell),
            groups,
        })
    }
}
