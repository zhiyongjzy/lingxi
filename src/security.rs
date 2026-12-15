//! Kernel supplied executable identity for independently granted client capabilities.
use std::{
    collections::HashSet,
    io,
    os::{
        fd::AsRawFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
    path::Path,
};
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Executable {
    device: u64,
    inode: u64,
}
impl Executable {
    fn at(path: &Path) -> io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        if !metadata.is_file() || metadata.mode() & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an executable file",
            ));
        }
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}
#[derive(Debug, Default)]
pub(crate) struct ExecutablePolicy {
    executables: HashSet<Executable>,
}
pub(crate) fn peer_pid(stream: &UnixStream) -> Option<u32> {
    let mut peer = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: live socket, correctly sized writable credentials and length.
    if unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            peer.as_mut_ptr().cast(),
            &mut size,
        )
    } != 0
        || size as usize != std::mem::size_of::<libc::ucred>()
    {
        return None;
    }
    // SAFETY: getsockopt initialized exactly one ucred.
    let peer = unsafe { peer.assume_init() };
    // SAFETY: geteuid takes no pointers.
    (peer.pid > 0 && peer.uid == unsafe { libc::geteuid() }).then_some(peer.pid as u32)
}
impl ExecutablePolicy {
    pub(crate) fn includes_path(&self, path: &Path) -> bool {
        Executable::at(path).is_ok_and(|identity| self.executables.contains(&identity))
    }
    pub fn from_paths(paths: &[String], label: &str) -> Result<Self, String> {
        let mut executables = HashSet::new();
        for path in paths {
            if !Path::new(path).is_absolute() {
                return Err(format!("{label} requires absolute paths"));
            }
            executables.insert(
                Executable::at(Path::new(path)).map_err(|e| format!("{label} {path}: {e}"))?,
            );
        }
        Ok(Self { executables })
    }
    pub fn authorizes(&self, stream: &UnixStream) -> bool {
        if self.executables.is_empty() {
            return false;
        }
        let mut peer = std::mem::MaybeUninit::<libc::ucred>::uninit();
        let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: a live socket and correctly sized writable credentials and length.
        let status = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                peer.as_mut_ptr().cast(),
                &mut length,
            )
        };
        if status != 0 || length as usize != std::mem::size_of::<libc::ucred>() {
            return false;
        }
        // SAFETY: getsockopt initialized exactly one ucred.
        let peer = unsafe { peer.assume_init() };
        // SAFETY: geteuid takes no pointers and changes no state.
        if peer.pid <= 0 || peer.uid != unsafe { libc::geteuid() } {
            return false;
        }
        Executable::at(Path::new(&format!("/proc/{}/exe", peer.pid)))
            .is_ok_and(|identity| self.executables.contains(&identity))
    }
}
