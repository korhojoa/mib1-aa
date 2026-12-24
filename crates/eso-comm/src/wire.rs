//! The argument serializer of the comm protocol (specification section 4).
//!
//! Everything is big-endian, with no alignment and no padding. [`Writer`]
//! builds the argument bytes of a method call, [`Reader`] takes them apart
//! again. Both are exact to the `ser-*` reference vectors, which the vendor's
//! own serializer produced.
//!
//! The reader never panics on input from the peer: a short or malformed
//! buffer is a [`WireError`] that says where the read stopped.
//!
//! Why the optional flag looks inverted: the vendor writes `putBool(value ==
//! null)`, so `0x00` means "the value follows" and `0xFF` means "no value".
//! [`Writer::put_optional_flag`] and [`Reader::get_optional_flag`] hide that.

use core::fmt;
use core::str::FromStr;

/// Largest string the 16-bit length field can describe, in UTF-8 bytes.
pub const MAX_STRING_BYTES: usize = 0xFFFF;

/// String encoding byte: UTF-8. The only encoding the vendor writer uses.
pub const STRING_ENCODING_UTF8: u8 = 0;
/// String encoding byte: UTF-16 (length counts 2-byte units).
pub const STRING_ENCODING_UTF16: u8 = 1;
/// String encoding byte: UTF-32 (length counts 4-byte units).
pub const STRING_ENCODING_UTF32: u8 = 2;

/// Flag byte in front of an optional value that is present.
const FLAG_PRESENT: u8 = 0x00;
/// Flag byte the vendor writer uses for an absent value. The reader takes
/// every non-zero byte as "absent".
const FLAG_ABSENT: u8 = 0xFF;

/// Why a buffer could not be written or read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WireError {
    /// The input ended inside a value.
    Truncated {
        /// Offset in the buffer where the value starts.
        offset: usize,
        /// Bytes the value needs.
        needed: usize,
        /// Bytes that were left.
        remaining: usize,
    },
    /// A string names an encoding other than 0, 1 or 2.
    StringEncoding {
        /// Offset of the encoding byte.
        offset: usize,
        /// The byte found there.
        encoding: u8,
    },
    /// A string is longer than the 16-bit length field allows.
    StringTooLong {
        /// Its length in UTF-8 bytes.
        bytes: usize,
    },
    /// An array has more elements than its count field can hold.
    ArrayTooLong {
        /// The element count.
        elements: usize,
    },
    /// An array count is negative, or larger than the bytes that follow it
    /// could possibly hold.
    ArrayCount {
        /// Offset of the count field.
        offset: usize,
        /// The count as read (signed counts are widened).
        count: i64,
        /// Bytes that were left after the count.
        remaining: usize,
    },
    /// Bytes were left over after the last expected value.
    TrailingBytes {
        /// Offset of the first unread byte.
        offset: usize,
        /// How many bytes were not read.
        remaining: usize,
    },
    /// A value that must be present was flagged absent, or a fixed-size blob
    /// had another size.
    Unexpected {
        /// Offset where the value starts.
        offset: usize,
        /// What was expected there.
        what: &'static str,
    },
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WireError::Truncated {
                offset,
                needed,
                remaining,
            } => write!(
                f,
                "input ends inside a value at offset {offset}: {needed} bytes needed, {remaining} left"
            ),
            WireError::StringEncoding { offset, encoding } => {
                write!(f, "string encoding {encoding} at offset {offset} is not 0, 1 or 2")
            }
            WireError::StringTooLong { bytes } => {
                write!(f, "string of {bytes} UTF-8 bytes does not fit the 16-bit length")
            }
            WireError::ArrayTooLong { elements } => {
                write!(f, "array of {elements} elements does not fit its count field")
            }
            WireError::ArrayCount {
                offset,
                count,
                remaining,
            } => write!(
                f,
                "array count {count} at offset {offset} cannot be held by the {remaining} bytes that follow"
            ),
            WireError::TrailingBytes { offset, remaining } => {
                write!(f, "{remaining} bytes left unread from offset {offset}")
            }
            WireError::Unexpected { offset, what } => {
                write!(f, "expected {what} at offset {offset}")
            }
        }
    }
}

impl std::error::Error for WireError {}

/// A 128-bit interface or instance identifier.
///
/// On the wire it is 16 raw bytes in the order of the hex digits of its text
/// form (`ser-uuid` vector); there is no byte swapping of the leading groups.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Uuid([u8; 16]);

/// The text was not 36 characters of `8-4-4-4-12` hex digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UuidParseError;

impl fmt::Display for UuidParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a UUID is 36 characters: 8-4-4-4-12 hex digits")
    }
}

impl std::error::Error for UuidParseError {}

const fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

impl Uuid {
    /// The all-zero UUID. The vendor decoder prints it for the interface key
    /// of messages that carry none.
    pub const NIL: Uuid = Uuid([0; 16]);

    /// Wrap 16 bytes in wire order.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Uuid(bytes)
    }

    /// The 16 bytes in wire order.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    /// Parse the `8-4-4-4-12` text form, usable in constants.
    ///
    /// # Panics
    ///
    /// Panics when the text is malformed. Every use in this crate is a
    /// constant, so a wrong literal stops the build and cannot reach a unit.
    /// For text that arrives at run time use [`str::parse`].
    #[must_use]
    pub const fn from_text(text: &str) -> Self {
        match Self::parse_text(text) {
            Some(uuid) => uuid,
            None => panic!("malformed UUID text"),
        }
    }

    const fn parse_text(text: &str) -> Option<Self> {
        let text = text.as_bytes();
        if text.len() != 36 {
            return None;
        }
        let mut bytes = [0u8; 16];
        let mut at = 0;
        let mut out = 0;
        while at < 36 {
            if at == 8 || at == 13 || at == 18 || at == 23 {
                if text[at] != b'-' {
                    return None;
                }
                at += 1;
            } else {
                let Some(high) = hex_value(text[at]) else {
                    return None;
                };
                let Some(low) = hex_value(text[at + 1]) else {
                    return None;
                };
                bytes[out] = (high << 4) | low;
                out += 1;
                at += 2;
            }
        }
        Some(Uuid(bytes))
    }
}

impl FromStr for Uuid {
    type Err = UuidParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse_text(text).ok_or(UuidParseError)
    }
}

impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, byte) in self.0.iter().enumerate() {
            if matches!(index, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Uuid({self})")
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A fixed-size scalar of section 4.1. Arrays are generic over it.
///
/// Sealed: the set of scalars is the protocol's, not the caller's.
pub trait Primitive: Copy + sealed::Sealed {
    /// Bytes one value takes on the wire.
    const SIZE: usize;

    /// Append the value.
    fn put(self, writer: &mut Writer);

    /// Read one value.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`] when fewer than [`Primitive::SIZE`] bytes are
    /// left.
    fn get(reader: &mut Reader<'_>) -> Result<Self, WireError>;
}

macro_rules! primitive_number {
    ($($type:ty),*) => {$(
        impl sealed::Sealed for $type {}
        impl Primitive for $type {
            const SIZE: usize = core::mem::size_of::<$type>();

            fn put(self, writer: &mut Writer) {
                writer.buf.extend_from_slice(&self.to_be_bytes());
            }

            fn get(reader: &mut Reader<'_>) -> Result<Self, WireError> {
                let bytes = reader.take(Self::SIZE)?;
                let mut raw = [0u8; core::mem::size_of::<$type>()];
                raw.copy_from_slice(bytes);
                Ok(<$type>::from_be_bytes(raw))
            }
        }
    )*};
}

primitive_number!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64);

impl sealed::Sealed for bool {}
impl Primitive for bool {
    const SIZE: usize = 1;

    /// The vendor writer uses `0xFF` for true.
    fn put(self, writer: &mut Writer) {
        writer.buf.push(if self { 0xFF } else { 0x00 });
    }

    /// The vendor reader takes any non-zero byte as true.
    fn get(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(reader.take(1)?[0] != 0)
    }
}

/// A struct of section 4.5: its fields in declaration order, no header, no
/// length. As an argument or array element it is always optional, which
/// [`Writer::put_optional_struct`] and [`Reader::get_optional_struct`] add.
pub trait WireStruct: Sized {
    /// Append the fields.
    ///
    /// # Errors
    ///
    /// A field that cannot be represented (a string or array too long for its
    /// length field).
    fn put_fields(&self, writer: &mut Writer) -> Result<(), WireError>;

    /// Read the fields.
    ///
    /// # Errors
    ///
    /// Any [`WireError`] of a field.
    fn get_fields(reader: &mut Reader<'_>) -> Result<Self, WireError>;
}

/// Builds the argument bytes of one call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    /// An empty writer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The bytes written so far.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf
    }

    /// Finish and take the bytes.
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    /// Append any scalar.
    pub fn put<T: Primitive>(&mut self, value: T) {
        value.put(self);
    }

    /// bool: `0xFF` true, `0x00` false.
    pub fn put_bool(&mut self, value: bool) {
        self.put(value);
    }

    /// int8.
    pub fn put_i8(&mut self, value: i8) {
        self.put(value);
    }

    /// uint8.
    pub fn put_u8(&mut self, value: u8) {
        self.put(value);
    }

    /// int16.
    pub fn put_i16(&mut self, value: i16) {
        self.put(value);
    }

    /// uint16.
    pub fn put_u16(&mut self, value: u16) {
        self.put(value);
    }

    /// int32.
    pub fn put_i32(&mut self, value: i32) {
        self.put(value);
    }

    /// uint32.
    pub fn put_u32(&mut self, value: u32) {
        self.put(value);
    }

    /// int64.
    pub fn put_i64(&mut self, value: i64) {
        self.put(value);
    }

    /// uint64.
    pub fn put_u64(&mut self, value: u64) {
        self.put(value);
    }

    /// float: IEEE 754 bits.
    pub fn put_f32(&mut self, value: f32) {
        self.put(value);
    }

    /// double: IEEE 754 bits.
    pub fn put_f64(&mut self, value: f64) {
        self.put(value);
    }

    /// enum: an int32.
    pub fn put_enum(&mut self, value: i32) {
        self.put(value);
    }

    /// The 16 raw bytes of a UUID.
    pub fn put_uuid(&mut self, uuid: &Uuid) {
        self.buf.extend_from_slice(uuid.as_bytes());
    }

    /// Raw bytes with no count (a fixed array of uint8, or an opaque tail).
    pub fn put_raw(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The flag byte of an optional value: `0x00` when it is present (and
    /// follows), `0xFF` when it is absent (and nothing follows).
    pub fn put_optional_flag(&mut self, present: bool) {
        self.buf
            .push(if present { FLAG_PRESENT } else { FLAG_ABSENT });
    }

    /// A string without optional flag: encoding byte 0 (UTF-8), a 16-bit
    /// length in bytes, the bytes, no terminator.
    ///
    /// # Errors
    ///
    /// [`WireError::StringTooLong`] above 65535 UTF-8 bytes.
    pub fn put_string(&mut self, text: &str) -> Result<(), WireError> {
        let length = u16::try_from(text.len())
            .map_err(|_| WireError::StringTooLong { bytes: text.len() })?;
        self.buf.push(STRING_ENCODING_UTF8);
        self.put_u16(length);
        self.buf.extend_from_slice(text.as_bytes());
        Ok(())
    }

    /// An optional string, the form every string argument of a generated DSI
    /// proxy uses. `None` and `Some("")` differ on the wire.
    ///
    /// # Errors
    ///
    /// [`WireError::StringTooLong`] above 65535 UTF-8 bytes.
    pub fn put_optional_string(&mut self, text: Option<&str>) -> Result<(), WireError> {
        self.put_optional_flag(text.is_some());
        match text {
            Some(text) => self.put_string(text),
            None => Ok(()),
        }
    }

    /// A fixed array: the elements only, no count.
    pub fn put_fixed_array<T: Primitive>(&mut self, items: &[T]) {
        for item in items {
            item.put(self);
        }
    }

    /// A variable array: a uint32 count, then the elements.
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayTooLong`] when the count does not fit 32 bits.
    pub fn put_var_array<T: Primitive>(&mut self, items: &[T]) -> Result<(), WireError> {
        let count = u32::try_from(items.len()).map_err(|_| WireError::ArrayTooLong {
            elements: items.len(),
        })?;
        self.put_u32(count);
        self.put_fixed_array(items);
        Ok(())
    }

    /// An optional variable array: the flag, then (when present) the form of
    /// [`Writer::put_var_array`]. Generated DSI code uses this for every
    /// array argument; an enum array is an int32 array.
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayTooLong`] when the count does not fit 32 bits.
    pub fn put_optional_var_array<T: Primitive>(
        &mut self,
        items: Option<&[T]>,
    ) -> Result<(), WireError> {
        self.put_optional_flag(items.is_some());
        match items {
            Some(items) => self.put_var_array(items),
            None => Ok(()),
        }
    }

    /// An optional array of optional strings: the flag, an int32 count, then
    /// per element a flag and (when present) the string.
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayTooLong`] or [`WireError::StringTooLong`].
    pub fn put_optional_string_var_array(
        &mut self,
        items: Option<&[Option<&str>]>,
    ) -> Result<(), WireError> {
        self.put_optional_flag(items.is_some());
        let Some(items) = items else {
            return Ok(());
        };
        self.put_signed_count(items.len())?;
        for item in items {
            self.put_optional_string(*item)?;
        }
        Ok(())
    }

    /// An optional struct: the flag, then (when present) its fields.
    ///
    /// # Errors
    ///
    /// Whatever the struct's fields report.
    pub fn put_optional_struct<T: WireStruct>(
        &mut self,
        value: Option<&T>,
    ) -> Result<(), WireError> {
        self.put_optional_flag(value.is_some());
        match value {
            Some(value) => value.put_fields(self),
            None => Ok(()),
        }
    }

    /// An optional array of optional structs: the flag, an int32 count, then
    /// per element the form of [`Writer::put_optional_struct`].
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayTooLong`], or whatever a struct's fields report.
    pub fn put_optional_struct_var_array<T: WireStruct>(
        &mut self,
        items: Option<&[Option<T>]>,
    ) -> Result<(), WireError> {
        self.put_optional_flag(items.is_some());
        let Some(items) = items else {
            return Ok(());
        };
        self.put_signed_count(items.len())?;
        for item in items {
            self.put_optional_struct(item.as_ref())?;
        }
        Ok(())
    }

    /// Bit flags of section 4.6: the value masked to `bits` bits, written as
    /// `ceil(bits / 8)` bytes, big-endian. `bits` above 64 is treated as 64.
    /// Not used by the three interfaces of this crate, and no reference
    /// vector covers it.
    pub fn put_flags(&mut self, bits: u32, value: u64) {
        let bits = bits.min(64);
        let masked = if bits == 64 {
            value
        } else {
            value & ((1u64 << bits) - 1)
        };
        let bytes = bits.div_ceil(8) as usize;
        self.buf
            .extend_from_slice(&masked.to_be_bytes()[8 - bytes..]);
    }

    /// The int32 count the string and struct arrays use.
    fn put_signed_count(&mut self, elements: usize) -> Result<(), WireError> {
        let count = i32::try_from(elements).map_err(|_| WireError::ArrayTooLong { elements })?;
        self.put_i32(count);
        Ok(())
    }
}

/// Takes the argument bytes of one call apart.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    buf: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    /// Read from the start of `buf`.
    #[must_use]
    pub fn new(buf: &'a [u8]) -> Self {
        Reader { buf, at: 0 }
    }

    /// Offset of the next unread byte.
    #[must_use]
    pub fn offset(&self) -> usize {
        self.at
    }

    /// Bytes not read yet.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.at
    }

    /// Check that every byte was read. A decoder that stops early has
    /// misunderstood the layout, so the typed decoders of this crate treat
    /// leftover bytes as an error and do not guess.
    ///
    /// # Errors
    ///
    /// [`WireError::TrailingBytes`] when bytes are left.
    pub fn finish(&self) -> Result<(), WireError> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(WireError::TrailingBytes {
                offset: self.at,
                remaining: self.remaining(),
            })
        }
    }

    /// The next `count` bytes, without copying.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`] when fewer are left.
    pub fn take(&mut self, count: usize) -> Result<&'a [u8], WireError> {
        if count > self.remaining() {
            return Err(WireError::Truncated {
                offset: self.at,
                needed: count,
                remaining: self.remaining(),
            });
        }
        let bytes = &self.buf[self.at..self.at + count];
        self.at += count;
        Ok(bytes)
    }

    /// Everything that is left (the argument bytes of a `CALL_METHOD`, which
    /// run to the end of the frame).
    #[must_use]
    pub fn take_rest(&mut self) -> &'a [u8] {
        let bytes = &self.buf[self.at..];
        self.at = self.buf.len();
        bytes
    }

    /// Read any scalar.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get<T: Primitive>(&mut self) -> Result<T, WireError> {
        T::get(self)
    }

    /// bool: any non-zero byte is true.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_bool(&mut self) -> Result<bool, WireError> {
        self.get()
    }

    /// int8.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_i8(&mut self) -> Result<i8, WireError> {
        self.get()
    }

    /// uint8.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_u8(&mut self) -> Result<u8, WireError> {
        self.get()
    }

    /// int16.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_i16(&mut self) -> Result<i16, WireError> {
        self.get()
    }

    /// uint16.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_u16(&mut self) -> Result<u16, WireError> {
        self.get()
    }

    /// int32.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_i32(&mut self) -> Result<i32, WireError> {
        self.get()
    }

    /// uint32.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_u32(&mut self) -> Result<u32, WireError> {
        self.get()
    }

    /// int64.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_i64(&mut self) -> Result<i64, WireError> {
        self.get()
    }

    /// uint64.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_u64(&mut self) -> Result<u64, WireError> {
        self.get()
    }

    /// float.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_f32(&mut self) -> Result<f32, WireError> {
        self.get()
    }

    /// double.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_f64(&mut self) -> Result<f64, WireError> {
        self.get()
    }

    /// enum: an int32.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_enum(&mut self) -> Result<i32, WireError> {
        self.get()
    }

    /// The 16 raw bytes of a UUID.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_uuid(&mut self) -> Result<Uuid, WireError> {
        let bytes = self.take(16)?;
        let mut raw = [0u8; 16];
        raw.copy_from_slice(bytes);
        Ok(Uuid::from_bytes(raw))
    }

    /// The flag byte of an optional value: true when the value is present
    /// and follows. `0x00` is "present"; any other byte is "absent".
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_optional_flag(&mut self) -> Result<bool, WireError> {
        Ok(self.take(1)?[0] == FLAG_PRESENT)
    }

    /// A string without optional flag.
    ///
    /// The length counts code units of the named encoding. For UTF-16 and
    /// UTF-32 the byte order follows the rule the specification infers from
    /// the vendor reader (a byte-order mark decides, else big-endian); the
    /// vendor writer never sends them, and no reference vector covers them.
    /// Ill-formed sequences become U+FFFD, as the vendor reader does, so a
    /// peer's bad text cannot end a link.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`], or [`WireError::StringEncoding`] for an
    /// encoding byte above 2.
    pub fn get_string(&mut self) -> Result<String, WireError> {
        let encoding_offset = self.at;
        let encoding = self.get_u8()?;
        let units = usize::from(self.get_u16()?);
        match encoding {
            STRING_ENCODING_UTF8 => Ok(String::from_utf8_lossy(self.take(units)?).into_owned()),
            STRING_ENCODING_UTF16 => Ok(decode_utf16(self.take(units * 2)?)),
            STRING_ENCODING_UTF32 => Ok(decode_utf32(self.take(units * 4)?)),
            encoding => Err(WireError::StringEncoding {
                offset: encoding_offset,
                encoding,
            }),
        }
    }

    /// An optional string.
    ///
    /// # Errors
    ///
    /// As [`Reader::get_string`].
    pub fn get_optional_string(&mut self) -> Result<Option<String>, WireError> {
        if self.get_optional_flag()? {
            self.get_string().map(Some)
        } else {
            Ok(None)
        }
    }

    /// A fixed array of `count` elements (no count on the wire).
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_fixed_array<T: Primitive>(&mut self, count: usize) -> Result<Vec<T>, WireError> {
        self.check_count(self.at, count as u64, T::SIZE)?;
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(T::get(self)?);
        }
        Ok(items)
    }

    /// A variable array: a uint32 count, then the elements.
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayCount`] when the count is larger than the rest of
    /// the buffer can hold (checked before anything is allocated), or
    /// [`WireError::Truncated`].
    pub fn get_var_array<T: Primitive>(&mut self) -> Result<Vec<T>, WireError> {
        let count_offset = self.at;
        let count = self.get_u32()?;
        self.check_count(count_offset, u64::from(count), T::SIZE)?;
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(T::get(self)?);
        }
        Ok(items)
    }

    /// An optional variable array.
    ///
    /// # Errors
    ///
    /// As [`Reader::get_var_array`].
    pub fn get_optional_var_array<T: Primitive>(&mut self) -> Result<Option<Vec<T>>, WireError> {
        if self.get_optional_flag()? {
            self.get_var_array().map(Some)
        } else {
            Ok(None)
        }
    }

    /// An optional array of optional strings.
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayCount`] or any error of [`Reader::get_string`].
    pub fn get_optional_string_var_array(
        &mut self,
    ) -> Result<Option<Vec<Option<String>>>, WireError> {
        if !self.get_optional_flag()? {
            return Ok(None);
        }
        let count = self.get_signed_count()?;
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(self.get_optional_string()?);
        }
        Ok(Some(items))
    }

    /// An optional struct.
    ///
    /// # Errors
    ///
    /// Whatever the struct's fields report.
    pub fn get_optional_struct<T: WireStruct>(&mut self) -> Result<Option<T>, WireError> {
        if self.get_optional_flag()? {
            T::get_fields(self).map(Some)
        } else {
            Ok(None)
        }
    }

    /// An optional array of optional structs.
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayCount`], or whatever a struct's fields report.
    pub fn get_optional_struct_var_array<T: WireStruct>(
        &mut self,
    ) -> Result<Option<Vec<Option<T>>>, WireError> {
        if !self.get_optional_flag()? {
            return Ok(None);
        }
        let count = self.get_signed_count()?;
        let mut items = Vec::new();
        for _ in 0..count {
            items.push(self.get_optional_struct()?);
        }
        Ok(Some(items))
    }

    /// Bit flags of section 4.6: `ceil(bits / 8)` bytes, big-endian, masked
    /// to `bits` bits. `bits` above 64 is treated as 64.
    ///
    /// # Errors
    ///
    /// [`WireError::Truncated`].
    pub fn get_flags(&mut self, bits: u32) -> Result<u64, WireError> {
        let bits = bits.min(64);
        let bytes = self.take(bits.div_ceil(8) as usize)?;
        let mut raw = [0u8; 8];
        raw[8 - bytes.len()..].copy_from_slice(bytes);
        let value = u64::from_be_bytes(raw);
        Ok(if bits == 64 {
            value
        } else {
            value & ((1u64 << bits) - 1)
        })
    }

    /// The int32 count of a string or struct array. Every element takes at
    /// least its flag byte, which bounds a believable count.
    fn get_signed_count(&mut self) -> Result<u32, WireError> {
        let count_offset = self.at;
        let count = self.get_i32()?;
        let Ok(unsigned) = u32::try_from(count) else {
            return Err(WireError::ArrayCount {
                offset: count_offset,
                count: i64::from(count),
                remaining: self.remaining(),
            });
        };
        self.check_count(count_offset, u64::from(unsigned), 1)?;
        Ok(unsigned)
    }

    /// Refuse a count that the rest of the buffer cannot hold, so that a
    /// corrupted count cannot make the reader allocate or loop for long.
    fn check_count(
        &self,
        count_offset: usize,
        count: u64,
        element_size: usize,
    ) -> Result<(), WireError> {
        let needed = count.saturating_mul(element_size as u64);
        if needed > self.remaining() as u64 {
            return Err(WireError::ArrayCount {
                offset: count_offset,
                count: i64::try_from(count).unwrap_or(i64::MAX),
                remaining: self.remaining(),
            });
        }
        Ok(())
    }
}

/// UTF-16 with the Java `UTF-16` charset rule: a byte-order mark decides and
/// is dropped, else big-endian.
fn decode_utf16(bytes: &[u8]) -> String {
    let (little_endian, body) = match bytes {
        [0xFF, 0xFE, rest @ ..] => (true, rest),
        [0xFE, 0xFF, rest @ ..] => (false, rest),
        _ => (false, bytes),
    };
    // A trailing odd byte cannot occur: the caller takes `units * 2` bytes.
    let (pairs, _) = body.as_chunks::<2>();
    let units = pairs.iter().map(|pair| {
        if little_endian {
            u16::from_le_bytes(*pair)
        } else {
            u16::from_be_bytes(*pair)
        }
    });
    char::decode_utf16(units)
        .map(|unit| unit.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// UTF-32 with the Java `UTF-32` charset rule: a byte-order mark decides and
/// is dropped, else big-endian.
fn decode_utf32(bytes: &[u8]) -> String {
    let (little_endian, body) = match bytes {
        [0xFF, 0xFE, 0x00, 0x00, rest @ ..] => (true, rest),
        [0x00, 0x00, 0xFE, 0xFF, rest @ ..] => (false, rest),
        _ => (false, bytes),
    };
    let (quads, _) = body.as_chunks::<4>();
    quads
        .iter()
        .map(|quad| {
            let scalar = if little_endian {
                u32::from_le_bytes(*quad)
            } else {
                u32::from_be_bytes(*quad)
            };
            char::from_u32(scalar).unwrap_or(char::REPLACEMENT_CHARACTER)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_text_round_trips() {
        let text = "beff9a63-a8c2-503f-8909-dd7157fda6dc";
        let uuid = Uuid::from_text(text);
        assert_eq!(uuid.to_string(), text);
        assert_eq!(text.parse::<Uuid>(), Ok(uuid));
        assert_eq!(uuid.as_bytes()[0], 0xbe);
        assert_eq!(uuid.as_bytes()[15], 0xdc);
    }

    #[test]
    fn uuid_text_with_wrong_shape_is_refused() {
        for bad in [
            "",
            "beff9a63a8c2503f8909dd7157fda6dc",
            "beff9a63-a8c2-503f-8909-dd7157fda6d",
            "beff9a63+a8c2-503f-8909-dd7157fda6dc",
            "geff9a63-a8c2-503f-8909-dd7157fda6dc",
            "beff9a63-a8c2-503f-8909-dd7157fda6dc0",
        ] {
            assert_eq!(bad.parse::<Uuid>(), Err(UuidParseError), "{bad}");
        }
    }

    #[test]
    fn flags_are_masked_and_sized_by_bit_count() {
        let mut writer = Writer::new();
        writer.put_flags(12, 0xFFFF);
        writer.put_flags(8, 0x1A5);
        writer.put_flags(1, 1);
        assert_eq!(writer.as_bytes(), [0x0F, 0xFF, 0xA5, 0x01]);
        let mut reader = Reader::new(writer.as_bytes());
        assert_eq!(reader.get_flags(12), Ok(0x0FFF));
        assert_eq!(reader.get_flags(8), Ok(0xA5));
        assert_eq!(reader.get_flags(1), Ok(1));
        assert_eq!(reader.finish(), Ok(()));
    }

    #[test]
    fn utf16_and_utf32_strings_follow_the_byte_order_mark() {
        // "A" + U+00E4 as UTF-16 big-endian without mark, then little-endian
        // with mark (3 units), then UTF-32 big-endian.
        let big = [1, 0, 2, 0x00, 0x41, 0x00, 0xE4];
        assert_eq!(Reader::new(&big).get_string().unwrap(), "A\u{e4}");
        let little = [1, 0, 3, 0xFF, 0xFE, 0x41, 0x00, 0xE4, 0x00];
        assert_eq!(Reader::new(&little).get_string().unwrap(), "A\u{e4}");
        let wide = [2, 0, 1, 0x00, 0x00, 0x00, 0xE4];
        assert_eq!(Reader::new(&wide).get_string().unwrap(), "\u{e4}");
    }

    #[test]
    fn ill_formed_utf8_becomes_the_replacement_character() {
        let bytes = [0, 0, 2, 0x41, 0xFF];
        assert_eq!(Reader::new(&bytes).get_string().unwrap(), "A\u{fffd}");
    }
}
