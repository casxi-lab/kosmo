//! Canonical bounded wire-format reader and writer primitives.
//!
//! All values are little-endian and occupy whole 4-byte words. `u64` values are
//! encoded low 32-bit word first; narrow values (`u16`, `u8`, `bool`) require
//! zero upper bits; segments (`bytes`, `string`, `array`) carry a 4-byte
//! element/byte count followed by zero-padded 4-byte-aligned content and may
//! not nest (`MAX_NESTING = 1`).

use core::str;

use crate::bounds::{HEADER_LEN, MAX_FRAME, MAX_FRAME_V2, MAX_NESTING};
use crate::error::{EncodeError, ViolationReason};

/// Parsed 8-byte little-endian frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameHeader {
    /// Target object of a request or source object of an event.
    pub object: u32,
    /// Operation code within `(interface, version, direction)`.
    pub opcode: u16,
    /// Total frame byte length including the 8-byte header.
    pub length: u16,
}

impl FrameHeader {
    /// Parses and validates a frame header against `bytes` using the v1 frame bound ([`MAX_FRAME`]).
    pub fn parse(bytes: &[u8]) -> Result<FrameHeader, ViolationReason> {
        Self::parse_with_limit(bytes, MAX_FRAME)
    }

    /// Parses and validates a frame header against `bytes` using an explicit `max_frame` limit
    /// (`<= MAX_FRAME_V2`).
    pub fn parse_with_limit(
        bytes: &[u8],
        max_frame: usize,
    ) -> Result<FrameHeader, ViolationReason> {
        if max_frame > MAX_FRAME_V2 {
            return Err(ViolationReason::TooLong);
        }
        let head = bytes.get(..HEADER_LEN).ok_or(ViolationReason::Truncated)?;
        let object = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let opcode = u16::from_le_bytes([head[4], head[5]]);
        let length = u16::from_le_bytes([head[6], head[7]]);

        let total = length as usize;
        if total > max_frame {
            return Err(ViolationReason::TooLong);
        }
        if total < HEADER_LEN {
            return Err(ViolationReason::Truncated);
        }
        if bytes.len() < total {
            return Err(ViolationReason::Truncated);
        }
        if bytes.len() > total {
            return Err(ViolationReason::TooLong);
        }
        if !total.is_multiple_of(4) {
            return Err(ViolationReason::OutOfRange);
        }

        Ok(FrameHeader {
            object,
            opcode,
            length,
        })
    }

    /// Writes this 8-byte little-endian header into `dst`.
    pub fn write(self, dst: &mut [u8]) -> Result<(), EncodeError> {
        let head = dst
            .get_mut(..HEADER_LEN)
            .ok_or(EncodeError::BufferTooSmall)?;
        head[0..4].copy_from_slice(&self.object.to_le_bytes());
        head[4..6].copy_from_slice(&self.opcode.to_le_bytes());
        head[6..8].copy_from_slice(&self.length.to_le_bytes());
        Ok(())
    }
}

/// Zero-allocation reader over the body words of a validated frame.
#[derive(Debug)]
pub struct WireReader<'a> {
    body: &'a [u8],
    offset: usize,
    nesting: usize,
}

impl<'a> WireReader<'a> {
    /// Creates a reader over the body slice (already trimmed to the declared frame length).
    pub const fn new(body: &'a [u8]) -> WireReader<'a> {
        WireReader {
            body,
            offset: 0,
            nesting: 0,
        }
    }

    /// Remaining unread bytes in this reader.
    pub const fn remaining(&self) -> usize {
        self.body.len().saturating_sub(self.offset)
    }

    /// Reads one 4-byte little-endian `u32` word.
    pub fn read_u32(&mut self) -> Result<u32, ViolationReason> {
        let next = self
            .offset
            .checked_add(4)
            .ok_or(ViolationReason::Truncated)?;
        let word = self
            .body
            .get(self.offset..next)
            .ok_or(ViolationReason::Truncated)?;
        self.offset = next;
        Ok(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
    }

    /// Reads one 4-byte little-endian two's-complement `i32` word.
    pub fn read_i32(&mut self) -> Result<i32, ViolationReason> {
        self.read_u32().map(|word| word as i32)
    }

    /// Reads a `u64` encoded as two 32-bit words, low word first.
    pub fn read_u64(&mut self) -> Result<u64, ViolationReason> {
        let lo = self.read_u32()?;
        let hi = self.read_u32()?;
        Ok(u64::from(lo) | (u64::from(hi) << 32))
    }

    /// Reads a `u16` in one 4-byte word, requiring the upper 16 bits to be `0`.
    pub fn read_u16(&mut self) -> Result<u16, ViolationReason> {
        let word = self.read_u32()?;
        if word > u32::from(u16::MAX) {
            return Err(ViolationReason::OutOfRange);
        }
        Ok(word as u16)
    }

    /// Reads a `u8` in one 4-byte word, requiring the upper 24 bits to be `0`.
    pub fn read_u8(&mut self) -> Result<u8, ViolationReason> {
        let word = self.read_u32()?;
        if word > u32::from(u8::MAX) {
            return Err(ViolationReason::OutOfRange);
        }
        Ok(word as u8)
    }

    /// Reads a `bool` in one 4-byte word (`0` or `1`, else `OutOfRange`).
    pub fn read_bool(&mut self) -> Result<bool, ViolationReason> {
        match self.read_u32()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ViolationReason::OutOfRange),
        }
    }

    /// Reads a byte-string segment bounded by `max_bytes`, checking zero padding and nesting.
    pub fn read_bytes(&mut self, max_bytes: usize) -> Result<&'a [u8], ViolationReason> {
        if self.nesting >= MAX_NESTING {
            return Err(ViolationReason::TooLong);
        }
        let count = self.read_u32()? as usize;
        if count > max_bytes {
            return Err(ViolationReason::TooLong);
        }
        let padded = padded_word_len(count).ok_or(ViolationReason::TooLong)?;
        let end = self
            .offset
            .checked_add(padded)
            .ok_or(ViolationReason::Truncated)?;
        let slice = self
            .body
            .get(self.offset..end)
            .ok_or(ViolationReason::Truncated)?;
        let payload = slice.get(..count).ok_or(ViolationReason::Truncated)?;
        let padding = slice.get(count..).ok_or(ViolationReason::Truncated)?;
        if padding.iter().any(|&byte| byte != 0) {
            return Err(ViolationReason::OutOfRange);
        }
        self.offset = end;
        Ok(payload)
    }

    /// Reads a UTF-8 string segment bounded by `max_bytes` without `U+0000` / NUL bytes.
    pub fn read_str(&mut self, max_bytes: usize) -> Result<&'a str, ViolationReason> {
        let raw = self.read_bytes(max_bytes)?;
        if raw.contains(&0) {
            return Err(ViolationReason::OutOfRange);
        }
        str::from_utf8(raw).map_err(|_| ViolationReason::OutOfRange)
    }

    /// Reads a fixed-element-size array segment bounded by `max_elems` and runs `decode_elem`
    /// on each element at nesting depth `1`.
    pub fn read_array_with<F>(
        &mut self,
        max_elems: usize,
        elem_words: usize,
        mut decode_elem: F,
    ) -> Result<usize, ViolationReason>
    where
        F: FnMut(&mut WireReader<'a>) -> Result<(), ViolationReason>,
    {
        if self.nesting >= MAX_NESTING {
            return Err(ViolationReason::TooLong);
        }
        let count = self.read_u32()? as usize;
        if count > max_elems {
            return Err(ViolationReason::TooLong);
        }
        let elem_bytes = elem_words.checked_mul(4).ok_or(ViolationReason::TooLong)?;
        let total_bytes = count
            .checked_mul(elem_bytes)
            .ok_or(ViolationReason::TooLong)?;
        let end = self
            .offset
            .checked_add(total_bytes)
            .ok_or(ViolationReason::Truncated)?;
        let payload = self
            .body
            .get(self.offset..end)
            .ok_or(ViolationReason::Truncated)?;
        self.offset = end;

        let mut sub = WireReader {
            body: payload,
            offset: 0,
            nesting: self.nesting + 1,
        };
        for _ in 0..count {
            decode_elem(&mut sub)?;
        }
        sub.finish()?;
        Ok(count)
    }

    /// Ensures all bytes in this reader have been consumed (`TooLong` if trailing bytes remain).
    pub fn finish(&self) -> Result<(), ViolationReason> {
        if self.offset == self.body.len() {
            Ok(())
        } else {
            Err(ViolationReason::TooLong)
        }
    }
}

/// Zero-allocation canonical wire frame writer into a caller-provided slice.
#[derive(Debug)]
pub struct WireWriter<'a> {
    buf: &'a mut [u8],
    offset: usize,
    nesting: usize,
    max_frame: usize,
}

impl<'a> WireWriter<'a> {
    /// Starts writing a frame bounded by [`MAX_FRAME`], reserving the 8-byte header.
    pub fn new_frame(buf: &'a mut [u8]) -> Result<WireWriter<'a>, EncodeError> {
        Self::new_frame_with_limit(buf, MAX_FRAME)
    }

    /// Starts writing a frame bounded by `max_frame` (`HEADER_LEN..=MAX_FRAME_V2`).
    pub fn new_frame_with_limit(
        buf: &'a mut [u8],
        max_frame: usize,
    ) -> Result<WireWriter<'a>, EncodeError> {
        if !(HEADER_LEN..=MAX_FRAME_V2).contains(&max_frame) {
            return Err(EncodeError::TooLong);
        }
        if buf.len() < HEADER_LEN {
            return Err(EncodeError::BufferTooSmall);
        }
        Ok(WireWriter {
            buf,
            offset: HEADER_LEN,
            nesting: 0,
            max_frame,
        })
    }

    /// Writes one 4-byte little-endian `u32` word.
    pub fn write_u32(&mut self, value: u32) -> Result<(), EncodeError> {
        let next = self.offset.checked_add(4).ok_or(EncodeError::TooLong)?;
        if next > self.max_frame {
            return Err(EncodeError::TooLong);
        }
        let slot = self
            .buf
            .get_mut(self.offset..next)
            .ok_or(EncodeError::BufferTooSmall)?;
        slot.copy_from_slice(&value.to_le_bytes());
        self.offset = next;
        Ok(())
    }

    /// Writes one 4-byte little-endian two's-complement `i32` word.
    pub fn write_i32(&mut self, value: i32) -> Result<(), EncodeError> {
        self.write_u32(value as u32)
    }

    /// Writes a `u64` as two 32-bit words, low word first.
    pub fn write_u64(&mut self, value: u64) -> Result<(), EncodeError> {
        let lo = (value & 0xFFFF_FFFF) as u32;
        let hi = (value >> 32) as u32;
        self.write_u32(lo)?;
        self.write_u32(hi)
    }

    /// Writes a `u16` zero-extended to a 4-byte word.
    pub fn write_u16(&mut self, value: u16) -> Result<(), EncodeError> {
        self.write_u32(u32::from(value))
    }

    /// Writes a `u8` zero-extended to a 4-byte word.
    pub fn write_u8(&mut self, value: u8) -> Result<(), EncodeError> {
        self.write_u32(u32::from(value))
    }

    /// Writes a `bool` as `0` or `1` in a 4-byte word.
    pub fn write_bool(&mut self, value: bool) -> Result<(), EncodeError> {
        self.write_u32(u32::from(value))
    }

    /// Writes a bounded byte-string segment with 4-byte zero padding.
    pub fn write_bytes(&mut self, bytes: &[u8], max_bytes: usize) -> Result<(), EncodeError> {
        if self.nesting >= MAX_NESTING || bytes.len() > max_bytes {
            return Err(EncodeError::TooLong);
        }
        let count_u32 = u32::try_from(bytes.len()).map_err(|_| EncodeError::TooLong)?;
        let padded = padded_word_len(bytes.len()).ok_or(EncodeError::TooLong)?;
        let next_after_len = self.offset.checked_add(4).ok_or(EncodeError::TooLong)?;
        let end = next_after_len
            .checked_add(padded)
            .ok_or(EncodeError::TooLong)?;
        if end > self.max_frame {
            return Err(EncodeError::TooLong);
        }
        if end > self.buf.len() {
            return Err(EncodeError::BufferTooSmall);
        }
        self.write_u32(count_u32)?;
        let slot = self
            .buf
            .get_mut(self.offset..end)
            .ok_or(EncodeError::BufferTooSmall)?;
        slot.fill(0);
        if let Some(prefix) = slot.get_mut(..bytes.len()) {
            prefix.copy_from_slice(bytes);
        }
        self.offset = end;
        Ok(())
    }

    /// Writes a bounded UTF-8 string segment, rejecting interior NULs (`U+0000`).
    pub fn write_str(&mut self, text: &str, max_bytes: usize) -> Result<(), EncodeError> {
        let bytes = text.as_bytes();
        if bytes.contains(&0) {
            return Err(EncodeError::InvalidField(ViolationReason::OutOfRange));
        }
        self.write_bytes(bytes, max_bytes)
    }

    /// Begins an array segment of `count` elements, returning an error if nesting > 1 or
    /// `count > max_elems`.
    pub fn write_array_with<T, F>(
        &mut self,
        items: &[T],
        max_elems: usize,
        mut encode_elem: F,
    ) -> Result<(), EncodeError>
    where
        F: FnMut(&mut WireWriter<'_>, &T) -> Result<(), EncodeError>,
    {
        if self.nesting >= MAX_NESTING || items.len() > max_elems {
            return Err(EncodeError::TooLong);
        }
        let count_u32 = u32::try_from(items.len()).map_err(|_| EncodeError::TooLong)?;
        self.write_u32(count_u32)?;
        self.nesting += 1;
        for item in items {
            if let Err(err) = encode_elem(self, item) {
                self.nesting -= 1;
                return Err(err);
            }
        }
        self.nesting -= 1;
        Ok(())
    }

    /// Finalizes the 8-byte frame header and returns total encoded frame byte length.
    pub fn finish_frame(self, object: u32, opcode: u16) -> Result<usize, EncodeError> {
        let length = u16::try_from(self.offset).map_err(|_| EncodeError::TooLong)?;
        FrameHeader {
            object,
            opcode,
            length,
        }
        .write(self.buf)?;
        Ok(self.offset)
    }
}

/// Rounds `len` up to a 4-byte boundary.
const fn padded_word_len(len: usize) -> Option<usize> {
    let rem = len % 4;
    if rem == 0 {
        Some(len)
    } else {
        len.checked_add(4 - rem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_bytes_roundtrip_and_padding_check() {
        let mut buf = [0u8; MAX_FRAME];
        let mut writer = WireWriter::new_frame(&mut buf).unwrap();
        writer.write_bytes(b"hello", 16).unwrap();
        let len = writer.finish_frame(1, 0).unwrap();
        assert_eq!(len, 8 + 4 + 8); // 5 bytes padded to 8
        assert_eq!(&buf[17..20], &[0, 0, 0]);

        let header = FrameHeader::parse(&buf[..len]).unwrap();
        assert_eq!((header.object, header.opcode, header.length), (1, 0, 20));
        let mut reader = WireReader::new(&buf[HEADER_LEN..len]);
        assert_eq!(reader.read_bytes(16).unwrap(), b"hello");
        reader.finish().unwrap();

        // Non-zero segment padding byte must return OutOfRange(66).
        buf[19] = 0xAA;
        let mut reader = WireReader::new(&buf[HEADER_LEN..len]);
        assert_eq!(reader.read_bytes(16), Err(ViolationReason::OutOfRange));
    }

    #[test]
    fn segment_str_rejects_nul_and_invalid_utf8() {
        let mut buf = [0u8; MAX_FRAME];
        let mut writer = WireWriter::new_frame(&mut buf).unwrap();
        assert_eq!(
            writer.write_str("a\0b", 16),
            Err(EncodeError::InvalidField(ViolationReason::OutOfRange))
        );

        let mut writer = WireWriter::new_frame(&mut buf).unwrap();
        writer.write_str("kosmo", 16).unwrap();
        let len = writer.finish_frame(1, 0).unwrap();

        let mut reader = WireReader::new(&buf[HEADER_LEN..len]);
        assert_eq!(reader.read_str(16).unwrap(), "kosmo");
        reader.finish().unwrap();

        // Corrupt a byte inside the string to an invalid UTF-8 sequence.
        buf[12] = 0xFF;
        let mut reader = WireReader::new(&buf[HEADER_LEN..len]);
        assert_eq!(reader.read_str(16), Err(ViolationReason::OutOfRange));

        // Corrupt a byte to NUL.
        buf[12] = 0x00;
        let mut reader = WireReader::new(&buf[HEADER_LEN..len]);
        assert_eq!(reader.read_str(16), Err(ViolationReason::OutOfRange));
    }

    #[test]
    fn segment_nesting_depth_is_limited_to_one() {
        let mut buf = [0u8; MAX_FRAME];
        let mut writer = WireWriter::new_frame(&mut buf).unwrap();
        // Array of 1 element containing 2 words (8 bytes) matching a nested segment attempt.
        writer
            .write_array_with(&[1u32], 4, |w, _| {
                w.write_u32(1)?;
                w.write_u32(0x4100_0000)
            })
            .unwrap();
        let len = writer.finish_frame(1, 0).unwrap();

        let mut reader = WireReader::new(&buf[HEADER_LEN..len]);
        let err = reader
            .read_array_with(4, 2, |sub| {
                let _nested = sub.read_bytes(4)?;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err, ViolationReason::TooLong);
    }

    #[test]
    fn narrow_nonzero_high_bits_are_rejected() {
        let mut buf = [0u8; 12];
        FrameHeader {
            object: 1,
            opcode: 0,
            length: 12,
        }
        .write(&mut buf)
        .unwrap();
        buf[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());

        let mut reader = WireReader::new(&buf[HEADER_LEN..12]);
        assert_eq!(reader.read_u16(), Err(ViolationReason::OutOfRange));

        let mut reader = WireReader::new(&buf[HEADER_LEN..12]);
        assert_eq!(reader.read_u8(), Err(ViolationReason::OutOfRange));
    }
}
