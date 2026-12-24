// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 korhojoa

//! Emitting protobuf into a caller-provided buffer. Every function appends at
//! `*n` and advances it. None means "the buffer is too small", and by then
//! `out` can be partially written -- callers discard the whole result on
//! None, which is why nothing here tries to roll back.

use crate::varint;

/// Append `bytes` at `*n`. The one building block every writer here uses, so
/// the `get_mut`/checked discipline lives in a single place.
pub fn bytes(out: &mut [u8], n: &mut usize, bytes: &[u8]) -> Option<()> {
    for &b in bytes {
        *out.get_mut(*n)? = b;
        *n = n.checked_add(1)?;
    }
    Some(())
}

/// Append a varint.
pub fn uvarint(out: &mut [u8], n: &mut usize, v: u64) -> Option<()> {
    let w = varint::write(out.get_mut(*n..)?, v)?;
    *n = n.checked_add(w)?;
    Some(())
}

/// Append a tag (`field << 3 | wire`).
pub fn tag(out: &mut [u8], n: &mut usize, field: u32, wire: u8) -> Option<()> {
    if field == 0
        || field > crate::wire::MAX_FIELD_NUMBER
        || !matches!(
            wire,
            crate::wire::VARINT | crate::wire::FIXED64 | crate::wire::LEN | crate::wire::FIXED32
        )
    {
        return None;
    }
    let t = (u64::from(field) << 3) | u64::from(wire);
    uvarint(out, n, t)
}

/// Append a length-delimited field: tag, length, payload.
pub fn len_delimited(out: &mut [u8], n: &mut usize, field: u32, payload: &[u8]) -> Option<()> {
    tag(out, n, field, crate::wire::LEN)?;
    uvarint(out, n, payload.len() as u64)?;
    bytes(out, n, payload)
}

/// Append a varint field: tag and value.
pub fn varint_field(out: &mut [u8], n: &mut usize, field: u32, v: u64) -> Option<()> {
    tag(out, n, field, crate::wire::VARINT)?;
    uvarint(out, n, v)
}

/// A bounded message writer. A failed append stops subsequent writes.
pub struct Writer<'a> {
    out: &'a mut [u8],
    n: usize,
    failed: bool,
}
impl<'a> Writer<'a> {
    pub fn new(out: &'a mut [u8]) -> Self {
        Self {
            out,
            n: 0,
            failed: false,
        }
    }
    fn append(&mut self, f: impl FnOnce(&mut [u8], &mut usize) -> Option<()>) {
        if !self.failed && f(self.out, &mut self.n).is_none() {
            self.failed = true;
        }
    }
    pub fn varint(&mut self, value: u32) {
        self.append(|out, n| uvarint(out, n, u64::from(value)));
    }
    pub fn field_varint(&mut self, field: u32, value: u32) {
        self.append(|out, n| varint_field(out, n, field, u64::from(value)));
    }
    pub fn field_embed(&mut self, field: u32, data: &[u8]) {
        self.append(|out, n| len_delimited(out, n, field, data));
    }
    pub fn bytes(&mut self, data: &[u8]) {
        self.append(|out, n| bytes(out, n, data));
    }
    #[must_use]
    /// Return the output length, or None after a failed append.
    pub fn len(&self) -> Option<usize> {
        if self.failed {
            None
        } else {
            Some(self.n)
        }
    }
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire;

    #[test]
    fn writer_overflow_has_no_success_length() {
        let mut output = [0; 2];
        let mut writer = Writer::new(&mut output);
        writer.bytes(&[1, 2]);
        assert_eq!(writer.len(), Some(2));
        writer.varint(3);
        assert_eq!(writer.len(), None);
        writer.bytes(&[]);
        assert_eq!(writer.len(), None);
        assert!(!writer.is_empty());
        let mut empty = [];
        let mut writer = Writer::new(&mut empty);
        assert!(writer.is_empty());
        writer.varint(1);
        assert_eq!(writer.len(), None);
        assert!(!writer.is_empty());
    }

    #[test]
    fn invalid_tags_do_not_change_output() {
        for (field, kind) in [(0, 0), (1 << 29, 0), (u32::MAX, 0), (1, 3), (1, 8)] {
            let mut out = [0xaa; 16];
            let mut n = 2;
            assert_eq!(tag(&mut out, &mut n, field, kind), None);
            assert_eq!(n, 2);
            assert_eq!(out, [0xaa; 16]);
        }
        let mut out = [0; 16];
        let mut n = 0;
        varint_field(&mut out, &mut n, wire::MAX_FIELD_NUMBER, 1).unwrap();
        assert_eq!(
            wire::read_field(&out, 0, n).unwrap().number,
            wire::MAX_FIELD_NUMBER
        );
    }

    #[test]
    fn builds_a_message_that_reads_back() {
        let mut out = [0u8; 32];
        let mut n = 0;
        varint_field(&mut out, &mut n, 1, 300).unwrap();
        len_delimited(&mut out, &mut n, 2, &[0xAA, 0xBB]).unwrap();
        tag(&mut out, &mut n, 3, wire::FIXED32).unwrap();
        bytes(&mut out, &mut n, &1.0f32.to_le_bytes()).unwrap();
        assert_eq!(
            &out[..n],
            &[0x08, 0xAC, 0x02, 0x12, 0x02, 0xAA, 0xBB, 0x1D, 0, 0, 0x80, 0x3F]
        );
        let nums: Vec<(u32, u8)> = wire::fields(&out, 0, n)
            .map(|f| (f.number, f.wire))
            .collect();
        assert_eq!(
            nums,
            [(1, wire::VARINT), (2, wire::LEN), (3, wire::FIXED32)]
        );
    }

    #[test]
    fn wide_field_numbers_take_a_wide_tag() {
        let mut out = [0u8; 8];
        let mut n = 0;
        tag(&mut out, &mut n, 26, wire::LEN).unwrap();
        assert_eq!(&out[..n], &[0xD2, 0x01]);
    }

    #[test]
    fn short_buffer_is_none() {
        let mut out = [0u8; 3];
        let mut n = 0;
        assert_eq!(len_delimited(&mut out, &mut n, 2, &[1, 2, 3]), None);
        let mut n = 0;
        assert_eq!(uvarint(&mut [0u8; 1], &mut n, 300), None);
    }
}
