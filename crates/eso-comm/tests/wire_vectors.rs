//! Layer 1, the serializer, against every `ser-*` reference vector: what
//! the writer produces equals the vendor's bytes, the reader gets the
//! vendor's value back with no byte left, and every truncated form of a
//! vector is an error, never a panic.

// The readers are passed to `check` as closures. Clippy proposes the method
// path (`Reader::get_bool`) instead, which does not compile here: the path
// is bound to one lifetime of the `Reader`, and `check` needs a reader for
// any lifetime.
#![allow(clippy::redundant_closure_for_method_calls)]

mod common;

use std::fmt::Debug;

use common::vector;
use eso_comm::broker::InstanceId;
use eso_comm::display::DisplayContext;
use eso_comm::keypanel;
use eso_comm::wire::{Reader, Uuid, WireError, Writer};

/// Check one vector in both directions, and all its strict prefixes.
fn check<T: PartialEq + Debug>(
    case: &str,
    write: impl Fn(&mut Writer),
    read: impl Fn(&mut Reader<'_>) -> Result<T, WireError>,
    expected: &T,
) {
    let bytes = vector(case);

    let mut writer = Writer::new();
    write(&mut writer);
    assert_eq!(writer.as_bytes(), bytes, "{case}: encoded bytes");

    let mut reader = Reader::new(&bytes);
    let value = read(&mut reader).unwrap_or_else(|error| panic!("{case}: {error}"));
    assert_eq!(&value, expected, "{case}: decoded value");
    assert_eq!(reader.finish(), Ok(()), "{case}: bytes left over");

    for cut in 0..bytes.len() {
        let mut reader = Reader::new(&bytes[..cut]);
        assert!(
            read(&mut reader).is_err(),
            "{case}: the first {cut} of {} bytes decoded",
            bytes.len()
        );
    }
}

#[test]
fn bool_vectors() {
    check(
        "ser-bool-true",
        |w| w.put_bool(true),
        |r| r.get_bool(),
        &true,
    );
    check(
        "ser-bool-false",
        |w| w.put_bool(false),
        |r| r.get_bool(),
        &false,
    );
    // The reader takes any non-zero byte as true.
    assert_eq!(Reader::new(&[0x01]).get_bool(), Ok(true));
}

#[test]
fn integer_vectors() {
    check("ser-int8", |w| w.put_i8(-2), |r| r.get_i8(), &-2);
    check("ser-uint8", |w| w.put_u8(200), |r| r.get_u8(), &200);
    check("ser-int16", |w| w.put_i16(-2), |r| r.get_i16(), &-2);
    check(
        "ser-uint16",
        |w| w.put_u16(0xBEEF),
        |r| r.get_u16(),
        &0xBEEF,
    );
    check(
        "ser-int32",
        |w| w.put_i32(0x1234_5678),
        |r| r.get_i32(),
        &0x1234_5678,
    );
    check("ser-int32-neg", |w| w.put_i32(-2), |r| r.get_i32(), &-2);
    check(
        "ser-uint32",
        |w| w.put_u32(0xDEAD_BEEF),
        |r| r.get_u32(),
        &0xDEAD_BEEF,
    );
    check(
        "ser-int64",
        |w| w.put_i64(0x0102_0304_0506_0708),
        |r| r.get_i64(),
        &0x0102_0304_0506_0708,
    );
    // No vector exists for uint64; it shares the int64 bytes.
    let mut writer = Writer::new();
    writer.put_u64(0x0102_0304_0506_0708);
    assert_eq!(writer.as_bytes(), vector("ser-int64"));
    assert_eq!(
        Reader::new(&vector("ser-int64")).get_u64(),
        Ok(0x0102_0304_0506_0708)
    );
}

#[test]
fn float_double_and_enum_vectors() {
    check("ser-float", |w| w.put_f32(1.5), |r| r.get_f32(), &1.5);
    check("ser-double", |w| w.put_f64(-2.25), |r| r.get_f64(), &-2.25);
    check("ser-enum", |w| w.put_enum(3), |r| r.get_enum(), &3);
}

#[test]
fn string_vectors() {
    check(
        "ser-string-ascii",
        |w| w.put_string("Hello").unwrap(),
        |r| r.get_string(),
        &"Hello".to_owned(),
    );
    // "A" then a with diaeresis: two characters, three UTF-8 bytes; the
    // length field counts bytes.
    check(
        "ser-string-nonascii",
        |w| w.put_string("A\u{e4}").unwrap(),
        |r| r.get_string(),
        &"A\u{e4}".to_owned(),
    );
    check(
        "ser-optstring-present",
        |w| w.put_optional_string(Some("Hello")).unwrap(),
        |r| r.get_optional_string(),
        &Some("Hello".to_owned()),
    );
    check(
        "ser-optstring-empty",
        |w| w.put_optional_string(Some("")).unwrap(),
        |r| r.get_optional_string(),
        &Some(String::new()),
    );
    check(
        "ser-optstring-null",
        |w| w.put_optional_string(None).unwrap(),
        |r| r.get_optional_string(),
        &None,
    );
}

#[test]
fn string_limits_and_bad_encodings_are_errors() {
    let long = "x".repeat(0x1_0000);
    assert_eq!(
        Writer::new().put_string(&long),
        Err(WireError::StringTooLong { bytes: 0x1_0000 })
    );
    let longest = "x".repeat(0xFFFF);
    let mut writer = Writer::new();
    writer.put_string(&longest).unwrap();
    assert_eq!(Reader::new(writer.as_bytes()).get_string(), Ok(longest));

    assert_eq!(
        Reader::new(&[3, 0, 0]).get_string(),
        Err(WireError::StringEncoding {
            offset: 0,
            encoding: 3
        })
    );
    // The length says 5 bytes, 2 follow.
    assert_eq!(
        Reader::new(&[0, 0, 5, b'H', b'e']).get_string(),
        Err(WireError::Truncated {
            offset: 3,
            needed: 5,
            remaining: 2
        })
    );
}

#[test]
fn int32_array_vectors() {
    check(
        "ser-int32-vararray",
        |w| w.put_var_array(&[1i32, 2, 3]).unwrap(),
        |r| r.get_var_array::<i32>(),
        &vec![1, 2, 3],
    );
    check(
        "ser-optint32-vararray",
        |w| w.put_optional_var_array(Some(&[1i32, 2, 3][..])).unwrap(),
        |r| r.get_optional_var_array::<i32>(),
        &Some(vec![1, 2, 3]),
    );
    check(
        "ser-optint32-vararray-empty",
        |w| w.put_optional_var_array::<i32>(Some(&[])).unwrap(),
        |r| r.get_optional_var_array::<i32>(),
        &Some(vec![]),
    );
    check(
        "ser-optint32-vararray-null",
        |w| w.put_optional_var_array::<i32>(None).unwrap(),
        |r| r.get_optional_var_array::<i32>(),
        &None,
    );
}

#[test]
fn other_array_vectors() {
    check(
        "ser-optstring-vararray",
        |w| {
            w.put_optional_string_var_array(Some(&[Some("a"), None, Some("bc")]))
                .unwrap();
        },
        |r| r.get_optional_string_var_array(),
        &Some(vec![Some("a".to_owned()), None, Some("bc".to_owned())]),
    );
    check(
        "ser-uint8-vararray",
        |w| w.put_optional_var_array(Some(&[1u8, 2, 255][..])).unwrap(),
        |r| r.get_optional_var_array::<u8>(),
        &Some(vec![1, 2, 255]),
    );
    check(
        "ser-bool-vararray",
        |w| w.put_optional_var_array(Some(&[true, false][..])).unwrap(),
        |r| r.get_optional_var_array::<bool>(),
        &Some(vec![true, false]),
    );
}

#[test]
fn fixed_arrays_have_no_count() {
    // No vector: the generated code of the three interfaces has no fixed
    // array. The layout (elements only) is from specification 4.4.
    let mut writer = Writer::new();
    writer.put_fixed_array(&[1i16, -1]);
    assert_eq!(writer.as_bytes(), [0x00, 0x01, 0xFF, 0xFF]);
    assert_eq!(
        Reader::new(writer.as_bytes()).get_fixed_array::<i16>(2),
        Ok(vec![1, -1])
    );
    assert!(Reader::new(writer.as_bytes())
        .get_fixed_array::<i16>(3)
        .is_err());
}

#[test]
fn array_counts_beyond_the_input_are_refused_before_allocation() {
    // A count of 0xFFFFFFFF int32 with 4 bytes of data.
    let bytes = [0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 1];
    assert_eq!(
        Reader::new(&bytes).get_var_array::<i32>(),
        Err(WireError::ArrayCount {
            offset: 0,
            count: 0xFFFF_FFFF,
            remaining: 4
        })
    );
    // A negative count in a string array.
    let bytes = [0x00, 0xFF, 0xFF, 0xFF, 0xFF];
    assert_eq!(
        Reader::new(&bytes).get_optional_string_var_array(),
        Err(WireError::ArrayCount {
            offset: 1,
            count: -1,
            remaining: 0
        })
    );
    // A struct array that claims a million elements.
    let bytes = [0x00, 0x00, 0x0F, 0x42, 0x40, 0xFF];
    assert!(matches!(
        Reader::new(&bytes).get_optional_struct_var_array::<DisplayContext>(),
        Err(WireError::ArrayCount { .. })
    ));
}

#[test]
fn display_context_struct_vectors() {
    let context = DisplayContext::new(17, &[16, 56]);
    check(
        "ser-struct-displaycontext",
        |w| w.put_optional_struct(Some(&context)).unwrap(),
        |r| r.get_optional_struct::<DisplayContext>(),
        &Some(context.clone()),
    );
    check(
        "ser-struct-displaycontext-null",
        |w| w.put_optional_struct::<DisplayContext>(None).unwrap(),
        |r| r.get_optional_struct::<DisplayContext>(),
        &None,
    );
    let list = vec![
        Some(DisplayContext::new(17, &[16, 56])),
        Some(DisplayContext::new(1, &[16])),
    ];
    check(
        "ser-struct-displaycontext-vararray",
        |w| w.put_optional_struct_var_array(Some(&list[..])).unwrap(),
        |r| r.get_optional_struct_var_array::<DisplayContext>(),
        &Some(list.clone()),
    );
}

#[test]
fn broker_instance_id_struct_vector() {
    let instance = InstanceId::new(keypanel::REQUEST_UUID, 0, keypanel::REQUEST_INTERFACE_KEY);
    check(
        "ser-struct-broker-instanceid",
        |w| w.put_optional_struct(Some(&instance)).unwrap(),
        |r| r.get_optional_struct::<InstanceId>(),
        &Some(instance),
    );
    assert_eq!(vector("ser-struct-broker-instanceid").len(), 49);
}

#[test]
fn instance_id_without_key_decodes_and_keeps_the_gap() {
    // No vector covers an absent key; the two absent forms follow from the
    // struct rules. Flag bytes: struct, id blob, id array, then count 16.
    let mut bytes = vec![0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10];
    bytes.extend_from_slice(keypanel::REQUEST_UUID.as_bytes());
    bytes.extend_from_slice(&[0, 0, 0, 7]);
    let expected = InstanceId {
        uuid: keypanel::REQUEST_UUID,
        handle: 7,
        interface_key: None,
    };

    let mut null_blob = bytes.clone();
    null_blob.push(0xFF);
    let mut reader = Reader::new(&null_blob);
    assert_eq!(
        reader.get_optional_struct::<InstanceId>(),
        Ok(Some(expected))
    );
    assert_eq!(reader.finish(), Ok(()));

    let mut null_array = bytes.clone();
    null_array.extend_from_slice(&[0x00, 0xFF]);
    let mut reader = Reader::new(&null_array);
    assert_eq!(
        reader.get_optional_struct::<InstanceId>(),
        Ok(Some(expected))
    );
    assert_eq!(reader.finish(), Ok(()));

    // The writer sends the null-blob form.
    let mut writer = Writer::new();
    writer.put_optional_struct(Some(&expected)).unwrap();
    assert_eq!(writer.as_bytes(), null_blob);

    // A UUID blob that is not 16 bytes is refused.
    let short = [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xAA, 0xBB];
    assert!(matches!(
        Reader::new(&short).get_optional_struct::<InstanceId>(),
        Err(WireError::Unexpected { .. })
    ));
}

#[test]
fn uuid_vector() {
    check(
        "ser-uuid",
        |w| w.put_uuid(&keypanel::REQUEST_UUID),
        |r| r.get_uuid(),
        &Uuid::from_text("beff9a63-a8c2-503f-8909-dd7157fda6dc"),
    );
}

#[test]
fn leftover_bytes_are_reported() {
    let mut reader = Reader::new(&[0, 0, 0, 1, 9, 9]);
    assert_eq!(reader.get_i32(), Ok(1));
    assert_eq!(
        reader.finish(),
        Err(WireError::TrailingBytes {
            offset: 4,
            remaining: 2
        })
    );
}
