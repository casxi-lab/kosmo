//! The digest of a file that a test holds: its SHA-256 as text.
//!
//! A test that depends on a frozen data file, such as a corpus of results
//! that no test can compute again, compares the digest of the file with the
//! one that it states, so that a change of the file never passes unseen. The
//! digest is that of the bytes alone, as `shasum -a 256` prints it, and is
//! computed with the `sha2` package, pinned exactly, not by hand.
//!
//! ```
//! use kosmo_testkit::digest::sha256_hex;
//!
//! assert_eq!(
//!     sha256_hex(b"abc"),
//!     "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
//! );
//! ```

use sha2::{Digest, Sha256};

/// The SHA-256 of `bytes` in 64 lowercase hexadecimal digits.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
