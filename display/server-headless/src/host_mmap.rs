//! Validated read-only shared memory mapping for host transport buffers.

#![allow(
    unsafe_code,
    reason = "maps validated client shared-memory file descriptors via rustix::mm::mmap and unmaps on Drop"
)]

use core::ffi::c_void;
use core::ptr::{self, NonNull};
use std::os::fd::OwnedFd;

use rustix::fs::fstat;
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};

/// Error returned when validating or mapping a client shared-memory descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MmapReject {
    /// Descriptor is not a sealed memfd (Linux) or POSIX shared memory object (macOS).
    InvalidKind,
    /// Descriptor size is zero, smaller than required, or overflows `usize`.
    InvalidSize,
    /// Kernel `fstat`, `fcntl`, or `mmap` failed.
    OsError,
}

/// Read-only memory mapping of a validated client shared-memory object.
///
/// The original file descriptor is closed immediately after `mmap` succeeds, and
/// the mapping is released via `munmap` when dropped.
#[derive(Debug)]
pub struct ReadOnlyMapping {
    ptr: NonNull<u8>,
    len: usize,
}

impl ReadOnlyMapping {
    /// Validates `fd` as a shrink-safe shared-memory object of at least
    /// `min_len` bytes, maps it read-only (`PROT_READ | MAP_SHARED`), and
    /// closes `fd`.
    pub fn from_fd(fd: OwnedFd, min_len: usize) -> Result<Self, MmapReject> {
        let len = validate_fd(&fd, min_len)?;
        // SAFETY: `fd` is validated above as a shared-memory descriptor of at
        // least `len` bytes (`len >= 1`), `ptr::null_mut()` requests a fresh
        // mapping, `PROT_READ` + `MAP_SHARED` maps it read-only, and `fd` is
        // valid for the duration of the call.
        let mapped = unsafe {
            mmap(
                ptr::null_mut(),
                len,
                ProtFlags::READ,
                MapFlags::SHARED,
                &fd,
                0,
            )
        }
        .map_err(|_| MmapReject::OsError)?;
        drop(fd);
        let Some(ptr) = NonNull::new(mapped.cast::<u8>()) else {
            // SAFETY: `mapped` was returned by `mmap` with length `len`.
            let _ = unsafe { munmap(mapped, len) };
            return Err(MmapReject::OsError);
        };
        Ok(Self { ptr, len })
    }

    /// Mapped byte length.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether the mapping has zero length (always `false` after validation).
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Base pointer to the read-only mapped bytes.
    pub(crate) const fn as_ptr(&self) -> *const u8 {
        self.ptr.as_ptr().cast_const()
    }
}

impl Drop for ReadOnlyMapping {
    fn drop(&mut self) {
        let addr: *mut c_void = self.ptr.as_ptr().cast();
        // SAFETY: `(addr, self.len)` came from a successful `rustix::mm::mmap`
        // call in `from_fd` and has not been unmapped yet.
        let _ = unsafe { munmap(addr, self.len) };
    }
}

fn validate_fd(fd: &OwnedFd, min_len: usize) -> Result<usize, MmapReject> {
    let min_len = min_len.max(1);
    #[cfg(target_os = "linux")]
    {
        let seals = rustix::fs::fcntl_get_seals(fd).map_err(|_| MmapReject::InvalidKind)?;
        if !seals.contains(rustix::fs::SealFlags::SHRINK) {
            return Err(MmapReject::InvalidKind);
        }
    }
    let st = fstat(fd).map_err(|_| MmapReject::OsError)?;
    #[cfg(target_os = "macos")]
    {
        // POSIX shared-memory objects report no S_IFMT type bits on macOS,
        // rejecting regular files (S_IFREG), pipes, sockets, and directories.
        const S_IFMT_MASK: u32 = 0o17_0000;
        if (u32::from(st.st_mode) & S_IFMT_MASK) != 0 {
            return Err(MmapReject::InvalidKind);
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = st;
        return Err(MmapReject::InvalidKind);
    }
    let size_u64 = u64::try_from(st.st_size).map_err(|_| MmapReject::InvalidSize)?;
    let size = usize::try_from(size_u64).map_err(|_| MmapReject::InvalidSize)?;
    if size < min_len {
        return Err(MmapReject::InvalidSize);
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use std::io::IoSlice;
    use std::mem::MaybeUninit;
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;

    use kosmo_proto::{
        MAX_FRAME, Message, ObjectId, PROTOCOL_MAJOR, Request, SessionQuotas, encode_message,
    };
    use kosmo_server::{DEFAULT_STOP_KEY, ServerHost as _, ServerLoop, ServerLoopConfig};
    use kosmo_types::PixelFormat;
    use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

    use crate::{
        DisplayDeviceConfig, FullscreenPolicy, HostServerHost, HostServerTransport, SocketGuard,
        TRANSPORT_HEADER_LEN, host_policy_table, unlink_socket_pair,
    };

    #[cfg(target_os = "linux")]
    fn create_test_shm(bytes: &[u8]) -> std::os::fd::OwnedFd {
        use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};

        let fd = memfd_create(
            c"kosmo-mmap-test",
            MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
        )
        .unwrap();
        ftruncate(&fd, u64::try_from(bytes.len()).unwrap()).unwrap();
        // SAFETY: `fd` is a valid shared memory object of `bytes.len()` bytes; we map it
        // read-write, initialize its contents, and unmap it immediately.
        unsafe {
            let ptr = rustix::mm::mmap(
                core::ptr::null_mut(),
                bytes.len(),
                rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
                rustix::mm::MapFlags::SHARED,
                &fd,
                0,
            )
            .unwrap();
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            rustix::mm::munmap(ptr, bytes.len()).unwrap();
        }
        fcntl_add_seals(&fd, SealFlags::SHRINK).unwrap();
        fd
    }

    #[cfg(target_os = "macos")]
    fn create_test_shm(bytes: &[u8]) -> std::os::fd::OwnedFd {
        use core::ffi::{c_char, c_int};
        use std::os::fd::FromRawFd;

        const O_RDWR: c_int = 0x0002;
        const O_CREAT: c_int = 0x0200;
        const O_EXCL: c_int = 0x0800;

        unsafe extern "C" {
            fn shm_open(name: *const c_char, oflag: c_int, ...) -> c_int;
            fn shm_unlink(name: *const c_char) -> c_int;
        }

        let mut raw_fd = -1;
        for slot in 0..64_u32 {
            let name = format!("/kmmap_k{slot}\0");
            let name_ptr = name.as_ptr().cast::<c_char>();
            // SAFETY: `name_ptr` is NUL-terminated; `shm_open` with `O_CREAT | O_EXCL`
            // returns a fresh owned descriptor, immediately unlinked by name.
            let fd_try = unsafe { shm_open(name_ptr, O_RDWR | O_CREAT | O_EXCL, 0o600_u32) };
            if fd_try >= 0 {
                // SAFETY: unlinking the POSIX shared memory name keeps the open fd valid.
                let _ = unsafe { shm_unlink(name_ptr) };
                raw_fd = fd_try;
                break;
            }
        }
        assert!(raw_fd >= 0, "shm_open failed");
        // SAFETY: `raw_fd` is freshly opened and uniquely owned here.
        let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw_fd) };
        rustix::fs::ftruncate(&fd, u64::try_from(bytes.len()).unwrap()).unwrap();
        // SAFETY: `fd` is a valid shared memory object of `bytes.len()` bytes; we map it
        // read-write, initialize its contents, and unmap it immediately.
        unsafe {
            let ptr = rustix::mm::mmap(
                core::ptr::null_mut(),
                bytes.len(),
                rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
                rustix::mm::MapFlags::SHARED,
                &fd,
                0,
            )
            .unwrap();
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            rustix::mm::munmap(ptr, bytes.len()).unwrap();
        }
        fd
    }

    fn encode_req(object: ObjectId, req: Request) -> Vec<u8> {
        let mut buf = [0_u8; MAX_FRAME];
        let len = encode_message(object, &Message::Request(req), &mut buf).unwrap();
        buf[..len].to_vec()
    }

    fn encode_client_call(payload: &[u8], has_fd: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(TRANSPORT_HEADER_LEN + payload.len());
        out.push(1); // KIND_CALL
        out.push(u8::from(has_fd));
        out.extend_from_slice(&u16::try_from(payload.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&0_u64.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn send_call_fd(stream: &UnixStream, payload: &[u8], fd: Option<&std::os::fd::OwnedFd>) {
        let wire = encode_client_call(payload, fd.is_some());
        let iov = [IoSlice::new(&wire)];
        if let Some(fd) = fd {
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
            let mut anc = SendAncillaryBuffer::new(&mut space);
            let fds = [fd.as_fd()];
            assert!(anc.push(SendAncillaryMessage::ScmRights(&fds)));
            sendmsg(stream, &iov, &mut anc, SendFlags::empty()).unwrap();
        } else {
            let mut empty = SendAncillaryBuffer::default();
            sendmsg(stream, &iov, &mut empty, SendFlags::empty()).unwrap();
        }
    }

    #[test]
    fn killed_client_unmaps_shared_memory_and_closes_host_connection() {
        let primary = "../target/kmmap_kill_test.sock";
        unlink_socket_pair(primary);
        let (sock_path, transport) = match HostServerTransport::bind(primary) {
            Ok(t) => (primary, t),
            Err(_) => {
                let fallback = ".kmmap_kill_test.sock";
                unlink_socket_pair(fallback);
                (fallback, HostServerTransport::bind(fallback).unwrap())
            }
        };
        let _guard = SocketGuard::new(sock_path);
        let mut host = HostServerHost::with_display_config(
            DisplayDeviceConfig::new(64, 64),
            DEFAULT_STOP_KEY,
            transport,
            true,
        );
        let policy_table = host_policy_table(SessionQuotas::default(), 16);
        let mut server = ServerLoop::new(
            ServerLoopConfig::default(),
            policy_table,
            FullscreenPolicy::new(64, 64),
            &mut host,
        )
        .unwrap();

        assert_eq!(host.transport().active_mapping_count(), 0);
        assert_eq!(host.transport().active_mapped_bytes(), 0);

        let client = UnixStream::connect(sock_path).unwrap();
        send_call_fd(
            &client,
            &encode_req(
                ObjectId::SESSION,
                Request::Hello {
                    queued_before: 0,
                    major: PROTOCOL_MAJOR,
                    session_version: 1,
                },
            ),
            None,
        );
        let _ = host.transport_mut().poll_nonblocking();
        server.run_until_idle(&mut host, 8);
        assert_eq!(server.live_connection_count(), 1);
        assert_eq!(host.transport().live_connection_count(), 1);

        let pixels = vec![0xAA_u8; 4096];
        let shm_fd = create_test_shm(&pixels);
        send_call_fd(
            &client,
            &encode_req(
                ObjectId::SESSION,
                Request::CreateBuffer {
                    queued_before: 0,
                    new_id: ObjectId::new(2).unwrap(),
                    version: 1,
                    width: 32,
                    height: 32,
                    stride: 128,
                    format: PixelFormat::Xrgb8888,
                },
            ),
            Some(&shm_fd),
        );
        drop(shm_fd);
        let _ = host.transport_mut().poll_nonblocking();
        server.run_until_idle(&mut host, 8);

        assert_eq!(server.buffer_memory_count(), 1);
        assert_eq!(host.transport().active_mapping_count(), 1);
        assert!(host.transport().active_mapped_bytes() >= 4096);

        // Abruptly kill the client connection without closing protocol objects.
        drop(client);
        let _ = host.transport_mut().poll_nonblocking();
        server.run_until_idle(&mut host, 8);

        assert_eq!(server.live_connection_count(), 0);
        assert_eq!(host.transport().live_connection_count(), 0);
        assert_eq!(host.transport().pending_fd_count(), 0);
        assert_eq!(host.transport().inbound_memory_count(), 0);
        assert_eq!(server.buffer_memory_count(), 0);
        assert_eq!(host.transport().active_mapping_count(), 0);
        assert_eq!(host.transport().active_mapped_bytes(), 0);
        assert_eq!(host.transport().dropped_mapping_count(), 1);
        assert_eq!(server.core().retained_session_count(), 0);
    }
}
