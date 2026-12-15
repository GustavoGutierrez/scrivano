//! Kernel-verified identity of the other end of a Unix socket. Both the app and the host
//! only talk to processes of the same user.

use std::io;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixStream;

/// Real uid of this process.
pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

/// Effective uid of the peer of `stream` (`SO_PEERCRED` on Linux).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the fd is a valid open socket owned by `stream` for the whole call, and
    // `cred`/`len` point to a properly sized, writable `ucred` as SO_PEERCRED requires.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(io::Error::other("short SO_PEERCRED reply"));
    }
    Ok(cred.uid)
}

/// Effective uid of the peer of `stream` (`getpeereid` on BSD and macOS).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn peer_uid(stream: &UnixStream) -> io::Result<u32> {
    let mut uid: libc::uid_t = 0;
    let mut gid: libc::gid_t = 0;
    // SAFETY: valid fd for the duration of the call; uid/gid are writable locals.
    let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// `Ok(())` when the peer runs as this user.
pub fn require_same_user(stream: &UnixStream) -> io::Result<()> {
    let peer = peer_uid(stream)?;
    if peer == current_uid() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("peer uid {peer} is not this user"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_socket_pair_belongs_to_this_user() {
        let (a, b) = UnixStream::pair().expect("pair");
        assert_eq!(peer_uid(&a).expect("uid"), current_uid());
        require_same_user(&b).expect("same user");
    }
}
