//! Platform FFI boundary for Unix domain sockets (`SCM_RIGHTS`), `poll`, and shared memory.
//!
//! Supported hosts: Linux (`memfd_create` + file seals) and macOS (`shm_open` + `shm_unlink`).

#![cfg(any(target_os = "linux", target_os = "macos"))]
#![allow(
    unsafe_code,
    reason = "Direct OS syscall boundary without external crates (kosmo-client F0 layer)"
)]

use core::ffi::{c_char, c_int, c_short, c_uint, c_void};
use core::mem::{MaybeUninit, offset_of, size_of};
use core::ptr::{NonNull, copy_nonoverlapping, null_mut};
use core::slice;
use std::io::{Error, ErrorKind, Result};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_os = "macos")]
static SHM_COUNTER: AtomicU64 = AtomicU64::new(1);

#[cfg(target_os = "linux")]
const fn cmsg_len_usize(len: usize) -> usize {
    len
}

#[cfg(target_os = "macos")]
fn cmsg_len_usize(len: u32) -> usize {
    usize::try_from(len).unwrap_or(0)
}

#[cfg(target_os = "linux")]
type Nfds = usize;
#[cfg(target_os = "macos")]
type Nfds = c_uint;

#[repr(C)]
struct IoVec {
    iov_base: *mut c_void,
    iov_len: usize,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct MsgHdr {
    msg_name: *mut c_void,
    msg_namelen: u32,
    msg_iov: *mut IoVec,
    msg_iovlen: usize,
    msg_control: *mut c_void,
    msg_controllen: usize,
    msg_flags: c_int,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct MsgHdr {
    msg_name: *mut c_void,
    msg_namelen: u32,
    msg_iov: *mut IoVec,
    msg_iovlen: c_int,
    msg_control: *mut c_void,
    msg_controllen: u32,
    msg_flags: c_int,
}

#[cfg(target_os = "linux")]
#[repr(C)]
struct CmsgHdr {
    cmsg_len: usize,
    cmsg_level: c_int,
    cmsg_type: c_int,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct CmsgHdr {
    cmsg_len: u32,
    cmsg_level: c_int,
    cmsg_type: c_int,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

pub const POLL_IN: c_short = 0x0001;
pub const POLL_OUT: c_short = 0x0004;
pub const POLL_ERR: c_short = 0x0008;
pub const POLL_HUP: c_short = 0x0010;

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;
const MAP_FAILED: *mut c_void = (!0_usize) as *mut c_void;

#[cfg(target_os = "linux")]
mod os {
    use super::{CmsgHdr, MsgHdr, c_int, c_uint, offset_of, size_of};

    pub const SOL_SOCKET: c_int = 1;
    pub const SCM_RIGHTS: c_int = 1;
    pub const MSG_NOSIGNAL: c_int = 0x4000;
    pub const MSG_CTRUNC: c_int = 0x08;
    pub const MFD_CLOEXEC: c_uint = 1;
    pub const MFD_ALLOW_SEALING: c_uint = 2;
    pub const F_ADD_SEALS: c_int = 1033;
    pub const F_SEAL_SEAL: c_int = 1;
    pub const F_SEAL_SHRINK: c_int = 2;
    pub const F_SEAL_GROW: c_int = 4;

    pub const fn cmsg_align(len: usize) -> usize {
        let align = size_of::<usize>();
        (len + align - 1) & !(align - 1)
    }

    const _: () = {
        assert!(size_of::<CmsgHdr>() == 16);
        assert!(offset_of!(CmsgHdr, cmsg_len) == 0);
        assert!(offset_of!(CmsgHdr, cmsg_level) == 8);
        assert!(offset_of!(CmsgHdr, cmsg_type) == 12);
        assert!(size_of::<MsgHdr>() == 56);
        assert!(offset_of!(MsgHdr, msg_iov) == 16);
        assert!(offset_of!(MsgHdr, msg_iovlen) == 24);
        assert!(offset_of!(MsgHdr, msg_control) == 32);
        assert!(offset_of!(MsgHdr, msg_controllen) == 40);
        assert!(offset_of!(MsgHdr, msg_flags) == 48);
    };
}

#[cfg(target_os = "macos")]
mod os {
    use super::{CmsgHdr, MsgHdr, PollFd, c_int, offset_of, size_of};

    pub const SOL_SOCKET: c_int = 0xffff;
    pub const SO_SNDBUF: c_int = 0x1001;
    pub const SO_RCVBUF: c_int = 0x1002;
    pub const SO_NOSIGPIPE: c_int = 0x1022;
    pub const SCM_RIGHTS: c_int = 0x01;
    pub const MSG_NOSIGNAL: c_int = 0;
    pub const MSG_CTRUNC: c_int = 0x20;
    pub const O_RDWR: c_int = 0x0002;
    pub const O_CREAT: c_int = 0x0200;
    pub const O_EXCL: c_int = 0x0800;
    pub const F_SETFD: c_int = 2;
    pub const FD_CLOEXEC: c_int = 1;

    pub const fn cmsg_align(len: usize) -> usize {
        (len + 3) & !3
    }

    const _: () = {
        assert!(size_of::<CmsgHdr>() == 12);
        assert!(offset_of!(CmsgHdr, cmsg_len) == 0);
        assert!(offset_of!(CmsgHdr, cmsg_level) == 4);
        assert!(offset_of!(CmsgHdr, cmsg_type) == 8);
        assert!(size_of::<MsgHdr>() == 48);
        assert!(offset_of!(MsgHdr, msg_iov) == 16);
        assert!(offset_of!(MsgHdr, msg_iovlen) == 24);
        assert!(offset_of!(MsgHdr, msg_control) == 32);
        assert!(offset_of!(MsgHdr, msg_controllen) == 40);
        assert!(offset_of!(MsgHdr, msg_flags) == 44);
        assert!(size_of::<PollFd>() == 8);
    };
}

const CMSG_HEADER_ALIGNED: usize = os::cmsg_align(size_of::<CmsgHdr>());
const CMSG_RIGHTS_LEN: usize = CMSG_HEADER_ALIGNED + size_of::<c_int>();
const CMSG_RIGHTS_SPACE: usize = CMSG_HEADER_ALIGNED + os::cmsg_align(size_of::<c_int>());

unsafe extern "C" {
    fn sendmsg(fd: c_int, msg: *const MsgHdr, flags: c_int) -> isize;
    fn recvmsg(fd: c_int, msg: *mut MsgHdr, flags: c_int) -> isize;
    fn poll(fds: *mut PollFd, nfds: Nfds, timeout: c_int) -> c_int;
    fn ftruncate(fd: c_int, length: i64) -> c_int;
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: c_int,
        flags: c_int,
        fd: c_int,
        offset: i64,
    ) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> c_int;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;

    #[cfg(target_os = "macos")]
    fn setsockopt(
        fd: c_int,
        level: c_int,
        option_name: c_int,
        option_value: *const c_void,
        option_len: u32,
    ) -> c_int;
    #[cfg(target_os = "macos")]
    fn shm_open(name: *const c_char, oflag: c_int, ...) -> c_int;
    #[cfg(target_os = "macos")]
    fn shm_unlink(name: *const c_char) -> c_int;
    #[cfg(target_os = "macos")]
    fn getpid() -> c_int;

    #[cfg(target_os = "linux")]
    fn memfd_create(name: *const c_char, flags: c_uint) -> c_int;
}

/// Read-write shared memory mapping owned by the client transport.
#[derive(Debug)]
pub struct SharedMemoryMapping {
    fd: OwnedFd,
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: `SharedMemoryMapping` owns a process-wide memory mapping and its `OwnedFd`.
unsafe impl Send for SharedMemoryMapping {}

impl SharedMemoryMapping {
    /// Allocates and seals (Linux) or unlinks (macOS) a shared memory object of `len` bytes.
    pub fn create(len: usize) -> Result<Self> {
        if len == 0 {
            return Err(Error::from(ErrorKind::InvalidInput));
        }
        let len_i64 = i64::try_from(len).map_err(|_| Error::from(ErrorKind::InvalidInput))?;
        let fd = create_backing_fd(len_i64)?;

        #[cfg(target_os = "linux")]
        seal_memfd(&fd)?;

        // SAFETY: `fd` is a valid open shared-memory descriptor sized to `len`.
        let raw_ptr = unsafe {
            mmap(
                null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                fd.as_raw_fd(),
                0,
            )
        };
        if raw_ptr == MAP_FAILED {
            return Err(Error::last_os_error());
        }
        let Some(ptr) = NonNull::new(raw_ptr.cast::<u8>()) else {
            // SAFETY: `raw_ptr` came from a successful `mmap` call with `len` bytes.
            let _ = unsafe { munmap(raw_ptr, len) };
            return Err(Error::from(ErrorKind::Other));
        };

        Ok(Self { fd, ptr, len })
    }

    /// Borrowed file descriptor suitable for `SCM_RIGHTS` attachment.
    pub fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Byte length of the mapped region.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Mutable slice over the entire shared memory mapping.
    pub fn as_slice_mut(&mut self) -> &mut [u8] {
        // SAFETY: `self.ptr` points to a writable `MAP_SHARED` mapping of `self.len` bytes
        // uniquely borrowed via `&mut self`.
        unsafe { slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for SharedMemoryMapping {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.len` came from a successful `mmap` call.
        let _ = unsafe { munmap(self.ptr.as_ptr().cast::<c_void>(), self.len) };
    }
}

#[cfg(target_os = "linux")]
fn create_backing_fd(len_i64: i64) -> Result<OwnedFd> {
    // SAFETY: `cstr` is a valid static NUL-terminated ASCII string.
    let raw_fd = unsafe {
        memfd_create(
            c"kosmo-client".as_ptr(),
            os::MFD_CLOEXEC | os::MFD_ALLOW_SEALING,
        )
    };
    if raw_fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: `raw_fd` is newly created and owned exclusively here.
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    // SAFETY: `fd` is open and writable.
    let trunc_rc = unsafe { ftruncate(fd.as_raw_fd(), len_i64) };
    if trunc_rc < 0 {
        return Err(Error::last_os_error());
    }
    Ok(fd)
}

#[cfg(target_os = "linux")]
fn seal_memfd(fd: &OwnedFd) -> Result<()> {
    let seals = os::F_SEAL_SHRINK | os::F_SEAL_GROW | os::F_SEAL_SEAL;
    // SAFETY: `fd` is a sealable memfd opened with `MFD_ALLOW_SEALING`.
    let rc = unsafe { fcntl(fd.as_raw_fd(), os::F_ADD_SEALS, seals) };
    if rc < 0 {
        return Err(Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn create_backing_fd(len_i64: i64) -> Result<OwnedFd> {
    // SAFETY: `getpid` returns the current process identifier with no preconditions.
    let pid = unsafe { getpid() };
    let mut name_buf = [0_u8; 32];
    let mut raw_fd: c_int = -1;

    for _ in 0..128 {
        let seq = SHM_COUNTER.fetch_add(1, Ordering::Relaxed);
        format_shm_name(&mut name_buf, pid, seq);
        let name_ptr = name_buf.as_ptr().cast::<c_char>();
        // SAFETY: `name_buf` is NUL-terminated and strictly under `SHM_NAME_MAX` (`31` bytes).
        let fd = unsafe {
            shm_open(
                name_ptr,
                os::O_RDWR | os::O_CREAT | os::O_EXCL,
                0o600_u32 as c_uint,
            )
        };
        if fd >= 0 {
            // SAFETY: immediately unlink so the name disappears from the POSIX shm namespace.
            let _ = unsafe { shm_unlink(name_ptr) };
            raw_fd = fd;
            break;
        }
        let err = Error::last_os_error();
        if err.kind() == ErrorKind::AlreadyExists {
            continue;
        }
        return Err(err);
    }

    if raw_fd < 0 {
        return Err(Error::from(ErrorKind::AlreadyExists));
    }

    // SAFETY: `raw_fd` is newly created and owned exclusively here.
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    // SAFETY: `fd` is a valid descriptor.
    let _ = unsafe { fcntl(fd.as_raw_fd(), os::F_SETFD, os::FD_CLOEXEC) };
    // SAFETY: `fd` is open and writable.
    let trunc_rc = unsafe { ftruncate(fd.as_raw_fd(), len_i64) };
    if trunc_rc < 0 {
        return Err(Error::last_os_error());
    }
    Ok(fd)
}

#[cfg(target_os = "macos")]
fn format_shm_name(buf: &mut [u8; 32], pid: c_int, seq: u64) {
    let prefix = b"/kshm-";
    buf.fill(0);
    buf[..prefix.len()].copy_from_slice(prefix);
    let mut pos = prefix.len();
    pos = write_u32_hex(buf, pos, pid.unsigned_abs());
    if pos < buf.len() - 1 {
        buf[pos] = b'-';
        pos += 1;
    }
    pos = write_u64_hex(buf, pos, seq);
    if pos < buf.len() {
        buf[pos] = 0;
    }
}

#[cfg(target_os = "macos")]
fn write_u32_hex(buf: &mut [u8; 32], start: usize, val: u32) -> usize {
    write_u64_hex(buf, start, u64::from(val))
}

#[cfg(target_os = "macos")]
fn write_u64_hex(buf: &mut [u8; 32], start: usize, mut val: u64) -> usize {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut digits = [0_u8; 16];
    let mut count = 0_usize;
    loop {
        digits[count] = HEX[(val & 0xf) as usize];
        count += 1;
        val >>= 4;
        if val == 0 {
            break;
        }
    }
    let mut pos = start;
    for i in (0..count).rev() {
        if pos >= buf.len() - 1 {
            break;
        }
        buf[pos] = digits[i];
        pos += 1;
    }
    pos
}

/// Configures `stream` for non-blocking I/O and suppresses `SIGPIPE` on macOS.
pub fn configure_socket(stream: &UnixStream) -> Result<()> {
    stream.set_nonblocking(true)?;
    #[cfg(target_os = "macos")]
    {
        let on: c_int = 1;
        let ptr: *const c_int = &on;
        // SAFETY: `stream` holds a valid socket descriptor and `on` is a valid `c_int`.
        let rc = unsafe {
            setsockopt(
                stream.as_raw_fd(),
                os::SOL_SOCKET,
                os::SO_NOSIGPIPE,
                ptr.cast::<c_void>(),
                u32::try_from(size_of::<c_int>()).unwrap_or(4),
            )
        };
        if rc < 0 {
            return Err(Error::last_os_error());
        }
        // Best-effort socket buffer raise above `12 + MAX_FRAME_V2` (`8204 B`) so a single
        // v2 inline frame never stalls on macOS's default 8 KiB AF_UNIX socket buffer.
        let buf_sz: c_int = 32_768;
        let buf_ptr: *const c_int = &buf_sz;
        for opt in [os::SO_SNDBUF, os::SO_RCVBUF] {
            // SAFETY: `stream` holds a valid socket descriptor and `buf_sz` is a valid `c_int`.
            let _ = unsafe {
                setsockopt(
                    stream.as_raw_fd(),
                    os::SOL_SOCKET,
                    opt,
                    buf_ptr.cast::<c_void>(),
                    u32::try_from(size_of::<c_int>()).unwrap_or(4),
                )
            };
        }
    }
    Ok(())
}

#[repr(C, align(8))]
struct AlignedCmsgBuf<const N: usize>([MaybeUninit<u8>; N]);

impl<const N: usize> AlignedCmsgBuf<N> {
    const fn uninit() -> Self {
        Self([MaybeUninit::uninit(); N])
    }

    const fn len(&self) -> usize {
        N
    }

    fn as_slice(&self) -> &[MaybeUninit<u8>] {
        &self.0
    }

    fn as_mut_slice(&mut self) -> &mut [MaybeUninit<u8>] {
        &mut self.0
    }

    fn as_mut_ptr(&mut self) -> *mut MaybeUninit<u8> {
        self.0.as_mut_ptr()
    }
}

/// Sends a complete `[header(12), payload]` frame over a non-blocking Unix socket,
/// optionally attaching one `SCM_RIGHTS` descriptor on the first byte batch.
///
/// When `wait_timeout_ms` is `None`, returns `ErrorKind::WouldBlock` immediately if
/// the socket is full before any byte is written (or waits briefly up to 100 ms to
/// complete an in-flight partial frame). When `wait_timeout_ms` is `Some(ms)`, waits
/// up to `ms` milliseconds for writability via `poll_fd`, returning `ErrorKind::TimedOut`
/// if the socket remains blocked.
pub fn send_frame_msg(
    fd: BorrowedFd<'_>,
    header: &[u8; 12],
    payload: &[u8],
    attach_fd: Option<BorrowedFd<'_>>,
    wait_timeout_ms: Option<c_int>,
) -> Result<()> {
    let total = 12_usize.saturating_add(payload.len());
    let mut sent = 0_usize;
    let mut pending_fd = attach_fd.map(|f| f.as_raw_fd());

    while sent < total {
        let mut iovs = [
            IoVec {
                iov_base: null_mut(),
                iov_len: 0,
            },
            IoVec {
                iov_base: null_mut(),
                iov_len: 0,
            },
        ];
        let iov_count = build_send_iovs(header, payload, sent, &mut iovs);

        let mut cmsg_buf = AlignedCmsgBuf::<{ CMSG_RIGHTS_SPACE + 16 }>::uninit();
        let mut msg = make_empty_msghdr();
        msg.msg_iov = iovs.as_mut_ptr();
        #[cfg(target_os = "linux")]
        {
            msg.msg_iovlen = iov_count;
        }
        #[cfg(target_os = "macos")]
        {
            msg.msg_iovlen = c_int::try_from(iov_count).unwrap_or(0);
        }

        if let Some(raw_attach) = pending_fd {
            init_scm_rights(cmsg_buf.as_mut_slice(), raw_attach);
            msg.msg_control = cmsg_buf.as_mut_ptr().cast::<c_void>();
            #[cfg(target_os = "linux")]
            {
                msg.msg_controllen = CMSG_RIGHTS_SPACE;
            }
            #[cfg(target_os = "macos")]
            {
                msg.msg_controllen = u32::try_from(CMSG_RIGHTS_SPACE).unwrap_or(0);
            }
        }

        // SAFETY: `fd` is open, `msg` points to valid `iovs` and properly initialized `cmsg_buf`.
        let n = unsafe { sendmsg(fd.as_raw_fd(), &msg, os::MSG_NOSIGNAL) };
        if n > 0 {
            let written = usize::try_from(n).unwrap_or(0);
            sent = sent.saturating_add(written);
            pending_fd = None;
            continue;
        }
        if n == 0 {
            return Err(Error::from(ErrorKind::WriteZero));
        }
        let err = Error::last_os_error();
        match err.kind() {
            ErrorKind::Interrupted => continue,
            ErrorKind::WouldBlock => {
                let poll_ms = match wait_timeout_ms {
                    Some(ms) => ms.max(0),
                    None if sent == 0 => return Err(err),
                    None => 100,
                };
                let revents = poll_fd(fd, POLL_OUT, poll_ms)?;
                if revents == 0 {
                    return Err(Error::from(ErrorKind::TimedOut));
                }
                if (revents & (POLL_ERR | POLL_HUP)) != 0 && (revents & POLL_OUT) == 0 {
                    return Err(Error::from(ErrorKind::BrokenPipe));
                }
            }
            _ => return Err(err),
        }
    }
    Ok(())
}

fn build_send_iovs(header: &[u8; 12], payload: &[u8], sent: usize, iovs: &mut [IoVec; 2]) -> usize {
    if sent < 12 {
        let hdr_tail = &header[sent..];
        iovs[0] = IoVec {
            iov_base: hdr_tail.as_ptr().cast_mut().cast::<c_void>(),
            iov_len: hdr_tail.len(),
        };
        if payload.is_empty() {
            1
        } else {
            iovs[1] = IoVec {
                iov_base: payload.as_ptr().cast_mut().cast::<c_void>(),
                iov_len: payload.len(),
            };
            2
        }
    } else {
        let pay_off = sent - 12;
        let pay_tail = &payload[pay_off..];
        iovs[0] = IoVec {
            iov_base: pay_tail.as_ptr().cast_mut().cast::<c_void>(),
            iov_len: pay_tail.len(),
        };
        1
    }
}

fn make_empty_msghdr() -> MsgHdr {
    MsgHdr {
        msg_name: null_mut(),
        msg_namelen: 0,
        msg_iov: null_mut(),
        msg_iovlen: 0,
        msg_control: null_mut(),
        msg_controllen: 0,
        msg_flags: 0,
    }
}

fn init_scm_rights(cmsg_buf: &mut [MaybeUninit<u8>], attached_fd: c_int) {
    cmsg_buf.fill(MaybeUninit::new(0));
    let hdr = CmsgHdr {
        #[cfg(target_os = "linux")]
        cmsg_len: CMSG_RIGHTS_LEN,
        #[cfg(target_os = "macos")]
        cmsg_len: u32::try_from(CMSG_RIGHTS_LEN).unwrap_or(0),
        cmsg_level: os::SOL_SOCKET,
        cmsg_type: os::SCM_RIGHTS,
    };
    let base = cmsg_buf.as_mut_ptr().cast::<u8>();
    // SAFETY: `cmsg_buf` is `>= CMSG_RIGHTS_SPACE + 16` bytes, well above `size_of::<CmsgHdr>()`.
    unsafe {
        copy_nonoverlapping((&raw const hdr).cast::<u8>(), base, size_of::<CmsgHdr>());
        let data_ptr = base.add(CMSG_HEADER_ALIGNED);
        let fd_bytes = attached_fd.to_ne_bytes();
        copy_nonoverlapping(fd_bytes.as_ptr(), data_ptr, size_of::<c_int>());
    }
}

/// Non-blockingly reads available bytes from `fd` via `recvmsg`.
///
/// Returns `Ok(None)` on `WouldBlock`, `Ok(Some(0))` on EOF, or `Ok(Some(n))` bytes read.
pub fn recv_nonblocking(fd: BorrowedFd<'_>, buf: &mut [u8]) -> Result<Option<usize>> {
    if buf.is_empty() {
        return Ok(Some(0));
    }
    loop {
        let mut iov = [IoVec {
            iov_base: buf.as_mut_ptr().cast::<c_void>(),
            iov_len: buf.len(),
        }];
        let mut msg = make_empty_msghdr();
        msg.msg_iov = iov.as_mut_ptr();
        msg.msg_iovlen = 1;
        // SAFETY: `fd` is open and `msg` references valid `buf`.
        let n = unsafe { recvmsg(fd.as_raw_fd(), &mut msg, 0) };
        if n >= 0 {
            if (msg.msg_flags & os::MSG_CTRUNC) != 0 {
                return Err(Error::from(ErrorKind::InvalidData));
            }
            return Ok(Some(usize::try_from(n).unwrap_or(0)));
        }
        let err = Error::last_os_error();
        match err.kind() {
            ErrorKind::Interrupted => continue,
            ErrorKind::WouldBlock => return Ok(None),
            _ => return Err(err),
        }
    }
}

/// Polls a single file descriptor for `events` up to `timeout_ms` (`< 0` blocks indefinitely).
pub fn poll_fd(fd: BorrowedFd<'_>, events: c_short, timeout_ms: c_int) -> Result<c_short> {
    let mut pfd = PollFd {
        fd: fd.as_raw_fd(),
        events,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` points to a single valid `PollFd`.
        let rc = unsafe { poll(&mut pfd, 1 as Nfds, timeout_ms) };
        if rc >= 0 {
            return Ok(pfd.revents);
        }
        let err = Error::last_os_error();
        if err.kind() == ErrorKind::Interrupted {
            continue;
        }
        return Err(err);
    }
}

/// Non-blockingly reads available bytes and any attached `SCM_RIGHTS` file descriptors.
pub fn recv_chunk_with_fds(
    fd: BorrowedFd<'_>,
    buf: &mut [u8],
    fds_out: &mut Vec<OwnedFd>,
) -> Result<Option<usize>> {
    if buf.is_empty() {
        return Ok(Some(0));
    }

    loop {
        let mut iov = [IoVec {
            iov_base: buf.as_mut_ptr().cast::<c_void>(),
            iov_len: buf.len(),
        }];
        let mut cmsg_buf = AlignedCmsgBuf::<{ CMSG_RIGHTS_SPACE * 4 + 32 }>::uninit();
        let mut msg = make_empty_msghdr();
        msg.msg_iov = iov.as_mut_ptr();
        #[cfg(target_os = "linux")]
        {
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg_buf.as_mut_ptr().cast::<c_void>();
            msg.msg_controllen = cmsg_buf.len();
        }
        #[cfg(target_os = "macos")]
        {
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg_buf.as_mut_ptr().cast::<c_void>();
            msg.msg_controllen = u32::try_from(cmsg_buf.len()).unwrap_or(0);
        }

        // SAFETY: `fd` is open and `msg` points to valid `buf` and `cmsg_buf`.
        let n = unsafe { recvmsg(fd.as_raw_fd(), &mut msg, 0) };
        if n >= 0 {
            let ctrl_len = cmsg_len_usize(msg.msg_controllen);
            if (msg.msg_flags & os::MSG_CTRUNC) != 0 {
                let mut partial = Vec::new();
                extract_scm_rights(
                    cmsg_buf.as_slice(),
                    ctrl_len.min(cmsg_buf.len()),
                    &mut partial,
                );
                drop(partial);
                return Err(Error::from(ErrorKind::InvalidData));
            }
            extract_scm_rights(cmsg_buf.as_slice(), ctrl_len.min(cmsg_buf.len()), fds_out);
            return Ok(Some(usize::try_from(n).unwrap_or(0)));
        }
        let err = Error::last_os_error();
        match err.kind() {
            ErrorKind::Interrupted => continue,
            ErrorKind::WouldBlock => return Ok(None),
            _ => return Err(err),
        }
    }
}

fn extract_scm_rights(cmsg_buf: &[MaybeUninit<u8>], ctrl_len: usize, out: &mut Vec<OwnedFd>) {
    let base = cmsg_buf.as_ptr().cast::<u8>();
    let mut offset = 0_usize;
    while offset.saturating_add(size_of::<CmsgHdr>()) <= ctrl_len {
        let mut hdr = MaybeUninit::<CmsgHdr>::uninit();
        // SAFETY: `offset + size_of::<CmsgHdr>() <= ctrl_len <= cmsg_buf.len()`.
        let hdr = unsafe {
            copy_nonoverlapping(
                base.add(offset),
                hdr.as_mut_ptr().cast::<u8>(),
                size_of::<CmsgHdr>(),
            );
            hdr.assume_init()
        };
        let cmsg_len = cmsg_len_usize(hdr.cmsg_len);
        if cmsg_len < CMSG_HEADER_ALIGNED || offset.saturating_add(cmsg_len) > ctrl_len {
            break;
        }
        if hdr.cmsg_level == os::SOL_SOCKET && hdr.cmsg_type == os::SCM_RIGHTS {
            let mut data_off = offset.saturating_add(CMSG_HEADER_ALIGNED);
            let data_end = offset.saturating_add(cmsg_len);
            while data_off.saturating_add(size_of::<c_int>()) <= data_end {
                let mut fd_bytes = [0_u8; size_of::<c_int>()];
                // SAFETY: `data_off + size_of::<c_int>() <= data_end <= ctrl_len`.
                unsafe {
                    copy_nonoverlapping(
                        base.add(data_off),
                        fd_bytes.as_mut_ptr(),
                        size_of::<c_int>(),
                    );
                }
                let raw_fd = c_int::from_ne_bytes(fd_bytes);
                if raw_fd >= 0 {
                    // SAFETY: `recvmsg` transferred ownership of this newly dup'd descriptor.
                    out.push(unsafe { OwnedFd::from_raw_fd(raw_fd) });
                }
                data_off = data_off.saturating_add(size_of::<c_int>());
            }
        }
        let step = os::cmsg_align(cmsg_len).max(size_of::<CmsgHdr>());
        offset = offset.saturating_add(step);
    }
}

/// Read-only mapping view used by conformance test peers to verify `SCM_RIGHTS` transfers.
#[derive(Debug)]
pub struct ReadOnlyShmView {
    ptr: NonNull<u8>,
    len: usize,
}

// SAFETY: Read-only shared memory mapping.
unsafe impl Send for ReadOnlyShmView {}

impl ReadOnlyShmView {
    /// Maps `len` bytes read-only from an incoming `SCM_RIGHTS` descriptor and closes `fd`.
    pub fn from_fd(fd: OwnedFd, len: usize) -> Result<Self> {
        if len == 0 {
            return Err(Error::from(ErrorKind::InvalidInput));
        }
        // SAFETY: `fd` is an open shared-memory descriptor and `len > 0`.
        let raw_ptr = unsafe { mmap(null_mut(), len, PROT_READ, MAP_SHARED, fd.as_raw_fd(), 0) };
        if raw_ptr == MAP_FAILED {
            return Err(Error::last_os_error());
        }
        let Some(ptr) = NonNull::new(raw_ptr.cast::<u8>()) else {
            // SAFETY: `raw_ptr` came from a successful `mmap` call with `len` bytes.
            let _ = unsafe { munmap(raw_ptr, len) };
            return Err(Error::from(ErrorKind::Other));
        };
        Ok(Self { ptr, len })
    }

    /// Reads `len` bytes at offset `0` into `dst`.
    pub fn read_into(&self, dst: &mut [u8]) -> Result<()> {
        if dst.len() > self.len {
            return Err(Error::from(ErrorKind::InvalidInput));
        }
        // SAFETY: `self.ptr` points to a read-only `MAP_SHARED` mapping of `self.len` bytes.
        let slice = unsafe { slice::from_raw_parts(self.ptr.as_ptr(), self.len) };
        if let Some(src) = slice.get(..dst.len()) {
            dst.copy_from_slice(src);
        }
        Ok(())
    }
}

impl Drop for ReadOnlyShmView {
    fn drop(&mut self) {
        // SAFETY: `self.ptr` and `self.len` came from `mmap`.
        let _ = unsafe { munmap(self.ptr.as_ptr().cast::<c_void>(), self.len) };
    }
}
