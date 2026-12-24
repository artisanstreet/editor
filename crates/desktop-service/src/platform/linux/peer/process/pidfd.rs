use std::os::fd::{AsRawFd as _, BorrowedFd, FromRawFd as _, OwnedFd};

const PEER_PIDFD: libc::c_int = 77;

pub(super) fn behind(socket: BorrowedFd<'_>) -> Result<OwnedFd, rustix::io::Errno> {
    let mut found: libc::c_int = -1;
    let mut length = libc::socklen_t::try_from(size_of::<libc::c_int>())
        .expect("invariant: the size of a descriptor fits");
    let status = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            PEER_PIDFD,
            (&raw mut found).cast(),
            &raw mut length,
        )
    };
    if status == 0 {
        Ok(unsafe { OwnedFd::from_raw_fd(found) })
    } else {
        Err(
            rustix::io::Errno::from_io_error(&std::io::Error::last_os_error())
                .expect("invariant: a failed system call names its error"),
        )
    }
}
