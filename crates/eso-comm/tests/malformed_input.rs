//! What a link does with input a correct peer would not send. The rule of
//! the specification: a message of unknown type and a call that cannot be
//! dispatched are ignored (here with a trace line), and the link goes on; a
//! stream that is out of step (invalid length, end inside a frame) ends
//! the link with an error. Nothing panics.

mod common;

use std::sync::mpsc::{self, Receiver};

use common::{
    call_frame, collecting_trace, frame, ints, vector, wait_for_trace, PeerSpec, ServiceSpec,
    TestPeer, WAIT,
};
use eso_comm::agent::LocalAgent;
use eso_comm::keypanel::{self, KeyPanel, KeyPanelEvent};
use eso_comm::link::{Farewell, Link, LinkEnd, LinkOptions};
use eso_comm::message::{FrameError, InstanceRef, Message};
use eso_comm::transport::Transport;
use eso_comm::wire::Uuid;

struct Session {
    peer: TestPeer,
    link: Link,
    end: Receiver<LinkEnd>,
    panel: KeyPanel,
    events: Receiver<KeyPanelEvent>,
    trace: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

fn keypanel_instance() -> InstanceRef {
    InstanceRef::new(keypanel::REQUEST_UUID, keypanel::INSTANCE)
}

/// A client attached to a key-panel stand-in (service stub 9; the client's
/// reply stub is 0), with a collecting trace.
fn session(max_frame_len: usize) -> Session {
    let peer = TestPeer::start(PeerSpec {
        agent_id: 400,
        epoch: 0,
        broker: None,
        services: vec![ServiceSpec {
            instance: keypanel_instance(),
            stub_id: 9,
            answers_attach: true,
            behaviour: Box::new(|_, _| Vec::new()),
        }],
    });
    let (trace, lines) = collecting_trace();
    let options = LinkOptions {
        max_frame_len,
        ..LinkOptions::to_peer(400).with_trace(trace)
    };
    let transport = Transport::tcp(&peer.address, Some(WAIT)).unwrap();
    let (link, reader) = Link::connect(transport, &LocalAgent::new(503, 0), options).unwrap();
    let (end_tx, end) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = end_tx.send(reader.run());
    });
    let (events_tx, events) = mpsc::channel();
    let panel = KeyPanel::attach(&link, keypanel::INSTANCE, events_tx).unwrap();
    assert_eq!(panel.attachment().reply_stub_id(), Some(0));
    Session {
        peer,
        link,
        end,
        panel,
        events,
        trace: lines,
    }
}

/// A valid key update to reply stub 0, used as the "still alive" probe
/// after each malformed input.
fn key_update(state: i32) -> Vec<u8> {
    call_frame(0, keypanel::method::UPDATE_KEY, &ints(&[1, 78, state, 1]))
}

fn expect_key(session: &Session, expected_state: i32) {
    match session.events.recv_timeout(WAIT).expect("a key event") {
        KeyPanelEvent::Key { state, .. } => assert_eq!(state, expected_state),
        other => panic!("{other:?}"),
    }
}

fn finish(session: Session) {
    session.link.close(Farewell::Silent).unwrap();
    assert!(matches!(
        session.end.recv_timeout(WAIT).unwrap(),
        LinkEnd::LocalClose
    ));
    drop(session.panel);
    session.peer.join();
}

#[test]
fn unknown_message_type_is_ignored_with_a_trace_line() {
    let session = session(1 << 20);
    session.peer.send_raw(&[0, 0, 0, 4, 14, 1, 2, 3]);
    session.peer.send_raw(&[0, 0, 0, 1, 200]);
    session.peer.send_raw(&key_update(1));
    expect_key(&session, 1);
    wait_for_trace(
        &session.trace,
        "rx UNKNOWN frame=8 type=14 body=3 | 0e 01 02 03",
    );
    wait_for_trace(&session.trace, "note rx message of unknown type 14 ignored");
    wait_for_trace(
        &session.trace,
        "note rx message of unknown type 200 ignored",
    );
    finish(session);
}

#[test]
fn unknown_method_id_on_the_reply_stub_is_dropped_with_a_trace_line() {
    let session = session(1 << 20);
    // 27 is past the reply table; 12 is a request id, not a reply.
    session.peer.send_raw(&call_frame(0, 27, &ints(&[1, 2, 3])));
    session.peer.send_raw(&call_frame(0, 12, &[]));
    session.peer.send_raw(&key_update(1));
    expect_key(&session, 1);
    wait_for_trace(
        &session.trace,
        "note CALL_METHOD stub=0 method=27 dropped: method id 27 is not received by this interface",
    );
    wait_for_trace(&session.trace, "note CALL_METHOD stub=0 method=12 dropped");
    // Nothing but the key event reached the channel.
    assert!(session.events.try_recv().is_err());
    finish(session);
}

#[test]
fn malformed_arguments_are_dropped_with_a_trace_line() {
    let session = session(1 << 20);
    // updateKey with 3 of its 4 int32, then with 5.
    session.peer.send_raw(&call_frame(
        0,
        keypanel::method::UPDATE_KEY,
        &ints(&[1, 78, 1]),
    ));
    session.peer.send_raw(&call_frame(
        0,
        keypanel::method::UPDATE_KEY,
        &ints(&[1, 78, 1, 1, 9]),
    ));
    // asyncException whose string claims more bytes than the frame has.
    let mut bad_text = ints(&[4]);
    bad_text.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF, b'x']);
    session
        .peer
        .send_raw(&call_frame(0, keypanel::method::ASYNC_EXCEPTION, &bad_text));
    session.peer.send_raw(&key_update(0));
    expect_key(&session, 0);
    wait_for_trace(
        &session.trace,
        "note CALL_METHOD stub=0 method=21 dropped: malformed arguments: input ends inside a value at offset 12",
    );
    wait_for_trace(
        &session.trace,
        "malformed arguments: 4 bytes left unread from offset 16",
    );
    wait_for_trace(
        &session.trace,
        "note CALL_METHOD stub=0 method=0 dropped: malformed arguments",
    );
    assert!(session.events.try_recv().is_err());
    finish(session);
}

#[test]
fn call_to_an_unknown_stub_is_dropped() {
    let session = session(1 << 20);
    session.peer.send_raw(&call_frame(
        77,
        keypanel::method::UPDATE_KEY,
        &ints(&[1, 78, 1, 1]),
    ));
    session.peer.send_raw(&key_update(1));
    expect_key(&session, 1);
    wait_for_trace(
        &session.trace,
        "note CALL_METHOD to unknown stub 77 dropped",
    );
    assert!(session.events.try_recv().is_err());
    finish(session);
}

#[test]
fn short_and_overlong_known_messages_are_skipped() {
    let session = session(1 << 20);
    // CALL_METHOD with one id only; STUB_CREATED with a byte too many;
    // a frame of length 0 (skipped as the vendor receiver does).
    session.peer.send_raw(&[0, 0, 0, 3, 6, 0, 0]);
    session.peer.send_raw(&[0, 0, 0, 6, 4, 0, 0, 0, 4, 0]);
    session.peer.send_raw(&[0, 0, 0, 0]);
    session.peer.send_raw(&key_update(1));
    expect_key(&session, 1);
    wait_for_trace(&session.trace, "rx UNDECODED frame=7 | 06 00 00");
    wait_for_trace(&session.trace, "note rx message skipped: message type 6:");
    wait_for_trace(&session.trace, "note rx message skipped: message type 4:");
    wait_for_trace(&session.trace, "note rx zero-length frame skipped");
    finish(session);
}

#[test]
fn messages_out_of_place_are_answered_or_ignored() {
    let session = session(1 << 20);
    // Handshake messages after the handshake, DROP, an answer nobody waits
    // for, PROXY_ALIVE and DESTROY_STUB for stubs the peer does not own.
    session.peer.send_raw(&vector("msg-init"));
    session.peer.send_raw(&vector("msg-announce-feature"));
    session.peer.send_raw(&vector("msg-set-feature"));
    session.peer.send_raw(&vector("msg-broker-ack"));
    session.peer.send_raw(&vector("msg-drop"));
    session.peer.send_raw(&vector("msg-stub-created"));
    session.peer.send_raw(&vector("msg-stub-failed"));
    session
        .peer
        .send_raw(&frame(&Message::ProxyAlive { stub_id: 55 }));
    // DESTROY_STUB for the client's own reply stub must not remove it.
    session
        .peer
        .send_raw(&frame(&Message::DestroyStub { stub_id: 0 }));
    // CREATE_STUB and CREATE_RRSTUB for instances the client does not host.
    session.peer.send_raw(&frame(&Message::CreateStub {
        agent_id: 400,
        proxy_id: 3,
        instance: InstanceRef::new(Uuid::NIL, 0),
    }));
    session.peer.send_raw(&vector("msg-create-rrstub-keypanel"));
    session.peer.send_raw(&key_update(1));
    expect_key(&session, 1);

    for needle in [
        "note rx INIT after the handshake ignored",
        "note rx ANNOUNCE_FEATURE after the handshake ignored",
        "note rx SET_FEATURE after the handshake ignored",
        "note rx BROKER_ACK after the handshake ignored",
        "note rx DROP after the handshake ignored",
        "note answer for proxy 0, which waits for none, ignored",
        "note answer for proxy 1, which waits for none, ignored",
        "note PROXY_ALIVE for unknown stub 55 ignored",
        "note DESTROY_STUB for stub 0, which the peer did not create, ignored",
        "refused: no such instance on this side",
        "note CREATE_RRSTUB refused",
    ] {
        wait_for_trace(&session.trace, needle);
    }
    // The two refusals went out as STUB_FAILED with code 8, after the
    // client's own frames (handshake, CREATE_RRSTUB, PROXY_ALIVE).
    let mut refusals = Vec::new();
    while refusals.len() < 2 {
        let received = session.peer.next_received();
        if received[4] == 11 {
            refusals.push(received);
        }
    }
    assert_eq!(
        refusals[0],
        frame(&Message::StubFailed {
            proxy_id: 3,
            error_code: 8
        })
    );
    assert_eq!(refusals[1], vector("msg-stub-failed"));
    finish(session);
}

#[test]
fn length_with_bit_31_set_ends_the_link_with_an_error() {
    let session = session(1 << 20);
    session.peer.send_raw(&[0x80, 0, 0, 5, 6, 0, 0, 0, 21]);
    match session.end.recv_timeout(WAIT).unwrap() {
        LinkEnd::Failed(FrameError::NegativeLength(0x8000_0005)) => {}
        other => panic!("{other}"),
    }
    assert!(session.link.has_ended());
    assert!(session.panel.subscribe_input().is_err());
    assert!(matches!(
        session.events.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
}

#[test]
fn oversize_length_ends_the_link_with_an_error() {
    // A link with a 64-byte bound: a key update (21 bytes) passes, a frame
    // that announces 65 bytes does not.
    let session = session(64);
    session.peer.send_raw(&key_update(1));
    expect_key(&session, 1);
    session.peer.send_raw(&[0, 0, 0, 65, 6, 0, 0]);
    match session.end.recv_timeout(WAIT).unwrap() {
        LinkEnd::Failed(FrameError::Oversize {
            length: 65,
            max: 64,
        }) => {}
        other => panic!("{other}"),
    }
    assert!(session.link.has_ended());
}

#[test]
fn truncated_frame_ends_the_link_with_an_error() {
    let session = session(1 << 20);
    let whole = key_update(1);
    // The header and half the message, then the peer closes.
    session.peer.send_raw(&whole[..12]);
    session.peer.close();
    match session.end.recv_timeout(WAIT).unwrap() {
        LinkEnd::Failed(FrameError::Truncated {
            expected: 21,
            got: 8,
        }) => {}
        other => panic!("{other}"),
    }
    // A header cut short is the same kind of end.
    let session = self::session(1 << 20);
    session.peer.send_raw(&[0, 0]);
    session.peer.close();
    match session.end.recv_timeout(WAIT).unwrap() {
        LinkEnd::Failed(FrameError::Truncated {
            expected: 4,
            got: 2,
        }) => {}
        other => panic!("{other}"),
    }
}
