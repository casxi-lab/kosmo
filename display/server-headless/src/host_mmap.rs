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
