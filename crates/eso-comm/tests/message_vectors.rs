//! Layer 2, frames and messages, against every `msg-*` reference vector, in
//! both directions: the encoded frame equals the vendor's bytes, and the
//! decoded vector re-encodes to itself. Then the malformed forms: truncated
//! frames, invalid lengths, unknown types, short and overlong bodies.

mod common;

use std::io::{self, Cursor, Read};

use common::{vector, vector_body};
use eso_comm::broker::{BROKER_INTERFACE_KEY, BROKER_UUID};
use eso_comm::keypanel;
use eso_comm::message::{
    hex_prefix, message_type, FrameError, FrameReader, InstanceRef, Message, MessageError,
    ProxyError, NO_ID, PROTOCOL_REVISION, SERIALIZER_BIG_ENDIAN,
};

/// Every `msg-*` vector with the message its MANIFEST line describes.
fn cases() -> Vec<(&'static str, Message)> {
    vec![
        (
            "msg-init",
            Message::Init {
                protocol_revision: PROTOCOL_REVISION,
                agent_id: 503,
                agent_epoch: 0,
            },
        ),
        (
            "msg-announce-feature",
            Message::AnnounceFeature {
                agent_id: 100,
                feature: SERIALIZER_BIG_ENDIAN,
                agent_epoch: 7,
            },
        ),
        ("msg-set-feature", Message::SetFeature { value: 1 }),
        (
            "msg-broker-ack",
            Message::BrokerAck {
                broker_agent_id: 100,
                broker: InstanceRef::new(BROKER_UUID, 0),
                broker_interface_key: BROKER_INTERFACE_KEY,
                assigned_agent_id: 503,
                assigned_agent_epoch: 3,
            },
        ),
        ("msg-drop", Message::Drop),
        ("msg-exit", Message::Exit),
        (
            "msg-create-stub-broker",
            Message::CreateStub {
                agent_id: 503,
                proxy_id: 0,
                instance: InstanceRef::new(BROKER_UUID, 0),
            },
        ),
        (
            "msg-stub-created",
            Message::StubCreated {
                proxy_id: 0,
                stub_id: 4,
            },
        ),
        ("msg-proxy-alive", Message::ProxyAlive { stub_id: 4 }),
        (
            "msg-create-rrstub-keypanel",
            Message::CreateRrStub {
                agent_id: 503,
                proxy_id: 1,
                instance: InstanceRef::new(keypanel::REQUEST_UUID, 0),
                reply_instance: InstanceRef::new(keypanel::REPLY_UUID, 0x81F7_0001),
                reply_stub_id: 0,
            },
        ),
        (
            "msg-rrstub-created",
            Message::RrStubCreated {
                proxy_id: 1,
                stub_id: 9,
                reply_proxy_id: 1,
            },
        ),
        (
            "msg-stub-failed",
            Message::StubFailed {
                proxy_id: 1,
                error_code: 8,
            },
        ),
        ("msg-destroy-stub", Message::DestroyStub { stub_id: 9 }),
    ]
}

#[test]
fn every_message_vector_encodes_and_decodes_exactly() {
    let cases = cases();
    assert_eq!(cases.len(), 13);
    for (case, message) in &cases {
        let bytes = vector(case);
        assert_eq!(&message.encode_frame().unwrap(), &bytes, "{case}: encode");
        let decoded = Message::decode(&vector_body(case)).unwrap();
        assert_eq!(&decoded, message, "{case}: decode");
        assert_eq!(decoded.encode_frame().unwrap(), bytes, "{case}: re-encode");
    }
}

#[test]
fn every_message_type_is_covered_by_a_vector_or_a_call_vector() {
    // The thirteen msg-* vectors are the types 0 to 5 and 7 to 13; type 6,
    // CALL_METHOD, is the subject of the call-* and note-* vectors.
    let mut seen: Vec<u8> = cases().iter().map(|(_, m)| m.type_byte()).collect();
    seen.push(message_type::CALL_METHOD);
    seen.sort_unstable();
    assert_eq!(seen, (0..=13).collect::<Vec<u8>>());
}

#[test]
fn call_method_without_arguments_is_five_bytes() {
    let message = Message::CallMethod {
        stub_id: 9,
        method_id: keypanel::method::SET_NOTIFICATION_ALL,
        args: Vec::new(),
    };
    let frame = message.encode_frame().unwrap();
    assert_eq!(frame, vector("call-keypanel-setnotification-all"));
    assert_eq!(&frame[..4], [0, 0, 0, 5]);
    assert_eq!(Message::decode(&frame[4..]), Ok(message));
}

#[test]
fn frame_reader_returns_each_vector_body() {
    // All thirteen vectors back to back in one stream: one read of the
    // transport may hold several frames.
    let mut stream = Vec::new();
    for (case, _) in cases() {
        stream.extend(vector(case));
    }
    let mut frames = FrameReader::new(Cursor::new(stream));
    for (case, message) in cases() {
        let body = frames.read_frame().unwrap();
        assert_eq!(body, vector_body(case), "{case}");
        assert_eq!(Message::decode(&body).unwrap(), message, "{case}");
    }
    assert!(matches!(frames.read_frame(), Err(FrameError::EndOfStream)));
}

/// Hands out one byte per read: a frame arrives in many partial reads.
struct OneByteAtATime(Cursor<Vec<u8>>);

impl Read for OneByteAtATime {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let end = buf.len().min(1);
        self.0.read(&mut buf[..end])
    }
}

#[test]
fn frame_reader_reassembles_partial_reads() {
    let mut stream = vector("msg-broker-ack");
    stream.extend(vector("msg-exit"));
    let mut frames = FrameReader::new(OneByteAtATime(Cursor::new(stream)));
    assert_eq!(frames.read_frame().unwrap(), vector_body("msg-broker-ack"));
    assert_eq!(frames.read_frame().unwrap(), vector_body("msg-exit"));
    assert!(matches!(frames.read_frame(), Err(FrameError::EndOfStream)));
}

#[test]
fn zero_length_frame_is_returned_empty_for_the_caller_to_skip() {
    let mut stream = vec![0, 0, 0, 0];
    stream.extend(vector("msg-exit"));
    let mut frames = FrameReader::new(Cursor::new(stream));
    assert_eq!(frames.read_frame().unwrap(), Vec::<u8>::new());
    assert_eq!(frames.read_frame().unwrap(), vector_body("msg-exit"));
}

#[test]
fn truncated_frames_are_errors() {
    let whole = vector("msg-broker-ack");
    for cut in 1..whole.len() {
        let mut frames = FrameReader::new(Cursor::new(whole[..cut].to_vec()));
        match frames.read_frame() {
            Err(FrameError::Truncated { expected, got }) => {
                if cut < 4 {
                    assert_eq!((expected, got), (4, cut));
                } else {
                    assert_eq!((expected, got), (whole.len() - 4, cut - 4));
                }
            }
            other => panic!("cut at {cut}: {other:?}"),
        }
    }
}

#[test]
fn length_with_bit_31_set_is_a_transport_error() {
    let mut frames = FrameReader::new(Cursor::new(vec![0x80, 0, 0, 1, 8]));
    assert!(matches!(
        frames.read_frame(),
        Err(FrameError::NegativeLength(0x8000_0001))
    ));
    let mut frames = FrameReader::new(Cursor::new(vec![0xFF, 0xFF, 0xFF, 0xFF]));
    assert!(matches!(
        frames.read_frame(),
        Err(FrameError::NegativeLength(0xFFFF_FFFF))
    ));
}

#[test]
fn oversize_length_is_refused_without_reading_the_body() {
    // 0x7FFFFFFF is a valid positive length; the bound refuses it before
    // anything is allocated.
    let mut frames = FrameReader::new(Cursor::new(vec![0x7F, 0xFF, 0xFF, 0xFF, 1, 2, 3]));
    assert!(matches!(
        frames.read_frame(),
        Err(FrameError::Oversize {
            length: 0x7FFF_FFFF,
            ..
        })
    ));
    let mut frames = FrameReader::with_max_len(Cursor::new(vector("msg-broker-ack")), 16);
    assert!(matches!(
        frames.read_frame(),
        Err(FrameError::Oversize {
            length: 43,
            max: 16
        })
    ));
    // Exactly at the bound is accepted.
    let mut frames = FrameReader::with_max_len(Cursor::new(vector("msg-broker-ack")), 43);
    assert_eq!(frames.read_frame().unwrap().len(), 43);
}

#[test]
fn transport_errors_are_passed_on() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::ConnectionReset, "reset"))
        }
    }
    let mut frames = FrameReader::new(Broken);
    match frames.read_frame() {
        Err(FrameError::Io(error)) => assert_eq!(error.kind(), io::ErrorKind::ConnectionReset),
        other => panic!("{other:?}"),
    }
}

#[test]
fn unknown_message_type_decodes_as_unknown_and_round_trips() {
    for type_byte in [14u8, 15, 99, 255] {
        let body = [type_byte, 1, 2, 3];
        let message = Message::decode(&body).unwrap();
        assert_eq!(
            message,
            Message::Unknown {
                type_byte,
                body: vec![1, 2, 3]
            }
        );
        assert_eq!(message.encode_body(), body);
        assert_eq!(message.name(), "UNKNOWN");
    }
}

#[test]
fn empty_body_is_an_error() {
    assert_eq!(Message::decode(&[]), Err(MessageError::Empty));
}

#[test]
fn short_bodies_of_every_fixed_type_are_errors() {
    for (case, _) in cases() {
        let body = vector_body(case);
        // Cut 0 leaves no type byte; every other cut leaves a short body.
        for cut in 1..body.len() {
            let result = Message::decode(&body[..cut]);
            assert!(
                matches!(result, Err(MessageError::Body { type_byte, .. }) if type_byte == body[0]),
                "{case} cut at {cut}: {result:?}"
            );
        }
    }
    // CALL_METHOD needs its two ids.
    assert!(Message::decode(&[6, 0, 9, 0]).is_err());
    assert!(Message::decode(&[6]).is_err());
}

#[test]
fn bodies_with_extra_bytes_are_errors() {
    for (case, _) in cases() {
        let mut body = vector_body(case);
        body.push(0);
        assert!(
            matches!(Message::decode(&body), Err(MessageError::Body { .. })),
            "{case} with one extra byte decoded"
        );
    }
}

#[test]
fn proxy_error_codes_follow_the_specification_list() {
    let names = [
        ProxyError::NormalOperation,
        ProxyError::DuplicateInstanceId,
        ProxyError::InvalidInstanceId,
        ProxyError::ConnectionLost,
        ProxyError::InterfaceKeyMismatch,
        ProxyError::OutOfMemory,
        ProxyError::ServiceNotAvailable,
        ProxyError::FactoryNotFound,
        ProxyError::IdPoolExhausted,
        ProxyError::ObjectIsDead,
        ProxyError::ProxyIsInvalid,
        ProxyError::InvalidAgentId,
        ProxyError::AgentInShutdown,
        ProxyError::InternalError,
    ];
    for (code, name) in (0i32..).zip(names) {
        assert_eq!(ProxyError::from_code(code), name);
        assert_eq!(name.code(), code);
    }
    assert_eq!(ProxyError::from_code(77), ProxyError::Other(77));
    assert_eq!(ProxyError::Other(77).code(), 77);
    // The vector's STUB_FAILED carries 8.
    assert_eq!(ProxyError::from_code(8), ProxyError::IdPoolExhausted);
}

#[test]
fn summaries_and_hex_prefix_feed_the_trace() {
    assert_eq!(
        Message::CallMethod {
            stub_id: 9,
            method_id: 12,
            args: vec![0; 17]
        }
        .summary(),
        "stub=9 method=12 args=17"
    );
    assert_eq!(Message::Exit.summary(), "");
    assert_eq!(hex_prefix(&[0x06, 0x00, 0x09], 16), "06 00 09");
    assert_eq!(hex_prefix(&[1, 2, 3, 4], 2), "01 02 ..");
    assert_eq!(NO_ID, 0xFFFF);
}
