//! Layer 3, the handshake: both roles against the `msg-*` vectors with
//! canned bytes (no socket), the refusals, and two links of this crate
//! talking to each other (connector against answerer).

mod common;

use std::io::Cursor;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use common::{frame, vector, ScriptedPeer, Step, WAIT};
use eso_comm::agent::LocalAgent;
use eso_comm::broker::{BROKER_INTERFACE_KEY, BROKER_UUID};
use eso_comm::link::{
    handshake_as_answerer, handshake_as_connector, BrokerGrant, DeliveryError, Farewell,
    HandshakeError, Link, LinkEnd, LinkError, LinkOptions,
};
use eso_comm::message::{FrameError, FrameReader, InstanceRef, Message, ProxyError};
use eso_comm::transport::{Transport, ZeroRead};
use eso_comm::wire::Uuid;

fn stream(cases: &[&str]) -> FrameReader<Cursor<Vec<u8>>> {
    let mut bytes = Vec::new();
    for case in cases {
        bytes.extend(vector(case));
    }
    FrameReader::new(Cursor::new(bytes))
}

#[test]
fn connector_sends_the_vector_bytes_and_takes_the_assigned_identity() {
    // The peer side is the vectors: ANNOUNCE_FEATURE from broker 100
    // (epoch 7), then BROKER_ACK assigning agent 503 epoch 3.
    let mut frames = stream(&["msg-announce-feature", "msg-broker-ack"]);
    let mut written = Vec::new();
    let agent = LocalAgent::new(503, 0);
    let peer = handshake_as_connector(
        &mut frames,
        &mut written,
        &agent,
        &LinkOptions::to_broker(100),
    )
    .unwrap();

    let mut expected = vector("msg-init");
    expected.extend(vector("msg-set-feature"));
    assert_eq!(written, expected);

    assert_eq!(peer.agent_id, 100);
    assert_eq!(peer.agent_epoch, 7);
    assert_eq!(peer.serializer, 1);
    let ack = peer.broker_ack.unwrap();
    assert_eq!(ack.broker, InstanceRef::new(BROKER_UUID, 0));
    assert_eq!(ack.broker_interface_key, BROKER_INTERFACE_KEY);
    assert_eq!((agent.id(), agent.epoch()), (503, 3));
}

#[test]
fn answerer_sends_the_vector_bytes() {
    // The opener side is the vectors: INIT from agent 503, SET_FEATURE 1.
    let mut frames = stream(&["msg-init", "msg-set-feature"]);
    let mut written = Vec::new();
    let broker = LocalAgent::new(100, 7);
    let grant = BrokerGrant {
        broker: InstanceRef::new(BROKER_UUID, 0),
        broker_interface_key: BROKER_INTERFACE_KEY,
        assign: Some((503, 3)),
    };
    let peer =
        handshake_as_answerer(&mut frames, &mut written, &broker, Some(&grant), None).unwrap();

    let mut expected = vector("msg-announce-feature");
    expected.extend(vector("msg-broker-ack"));
    assert_eq!(written, expected);
    assert_eq!((peer.agent_id, peer.agent_epoch), (503, 0));
}

#[test]
fn answerer_without_grant_echoes_nothing_more_and_default_grant_returns_init_values() {
    let mut frames = stream(&["msg-init", "msg-set-feature"]);
    let mut written = Vec::new();
    let agent = LocalAgent::new(100, 7);
    handshake_as_answerer(&mut frames, &mut written, &agent, None, None).unwrap();
    assert_eq!(written, vector("msg-announce-feature"));

    // A passive Java side returns the opener's own INIT values.
    let mut frames = stream(&["msg-init", "msg-set-feature"]);
    let mut written = Vec::new();
    let grant = BrokerGrant {
        broker: InstanceRef::new(BROKER_UUID, 0),
        broker_interface_key: BROKER_INTERFACE_KEY,
        assign: None,
    };
    let peer =
        handshake_as_answerer(&mut frames, &mut written, &agent, Some(&grant), None).unwrap();
    let ack = peer.broker_ack.unwrap();
    assert_eq!((ack.assigned_agent_id, ack.assigned_agent_epoch), (503, 0));
}

fn connector_error(peer_bytes: Vec<u8>, options: &LinkOptions) -> (LinkError, Vec<u8>) {
    let mut frames = FrameReader::new(Cursor::new(peer_bytes));
    let mut written = Vec::new();
    let agent = LocalAgent::new(503, 0);
    let error = handshake_as_connector(&mut frames, &mut written, &agent, options).unwrap_err();
    (error, written)
}

#[test]
fn drop_in_place_of_an_answer_abandons_the_connection() {
    let (error, _) = connector_error(vector("msg-drop"), &LinkOptions::to_peer(100));
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::Dropped)
    ));
    // Also in place of BROKER_ACK.
    let mut bytes = vector("msg-announce-feature");
    bytes.extend(vector("msg-drop"));
    let (error, _) = connector_error(bytes, &LinkOptions::to_broker(100));
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::Dropped)
    ));
}

#[test]
fn connector_refuses_the_wrong_peer_before_set_feature() {
    let (error, written) =
        connector_error(vector("msg-announce-feature"), &LinkOptions::to_peer(400));
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::WrongPeer {
            expected: 400,
            announced: 100
        })
    ));
    assert_eq!(written, vector("msg-init"));
    // Without an expected peer, whoever answers is taken.
    let mut frames = stream(&["msg-announce-feature"]);
    let mut written = Vec::new();
    let peer = handshake_as_connector(
        &mut frames,
        &mut written,
        &LocalAgent::new(503, 0),
        &LinkOptions::default(),
    )
    .unwrap();
    assert_eq!(peer.agent_id, 100);
    assert_eq!(peer.broker_ack, None);
}

#[test]
fn little_endian_peer_is_refused_unless_the_caller_allows_it() {
    let announce = frame(&Message::AnnounceFeature {
        agent_id: 100,
        feature: 0,
        agent_epoch: 0,
    });
    let (error, written) = connector_error(announce.clone(), &LinkOptions::to_peer(100));
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::Serializer(0))
    ));
    assert_eq!(written, vector("msg-init"));

    // The vendor connector echoes the byte without comparing.
    let options = LinkOptions {
        require_big_endian_peer: false,
        ..LinkOptions::to_peer(100)
    };
    let mut frames = FrameReader::new(Cursor::new(announce));
    let mut written = Vec::new();
    let peer = handshake_as_connector(
        &mut frames,
        &mut written,
        &LocalAgent::new(503, 0),
        &options,
    )
    .unwrap();
    assert_eq!(peer.serializer, 0);
    let mut expected = vector("msg-init");
    expected.extend(frame(&Message::SetFeature { value: 0 }));
    assert_eq!(written, expected);
}

#[test]
fn unexpected_handshake_messages_are_errors() {
    let (error, _) = connector_error(vector("msg-exit"), &LinkOptions::to_peer(100));
    match error {
        LinkError::Handshake(HandshakeError::Unexpected { expected, got }) => {
            assert_eq!(expected, "ANNOUNCE_FEATURE");
            assert_eq!(got, "EXIT");
        }
        other => panic!("{other:?}"),
    }
    // BROKER_ACK for an instance that is not the broker interface.
    let mut bytes = vector("msg-announce-feature");
    bytes.extend(frame(&Message::BrokerAck {
        broker_agent_id: 100,
        broker: InstanceRef::new(Uuid::NIL, 0),
        broker_interface_key: BROKER_INTERFACE_KEY,
        assigned_agent_id: 503,
        assigned_agent_epoch: 1,
    }));
    let (error, _) = connector_error(bytes, &LinkOptions::to_broker(100));
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::NotTheBroker(uuid)) if uuid == Uuid::NIL
    ));
    // A zero-length frame in front of the answer is skipped.
    let mut bytes = vec![0, 0, 0, 0];
    bytes.extend(vector("msg-announce-feature"));
    let mut frames = FrameReader::new(Cursor::new(bytes));
    let mut written = Vec::new();
    assert!(handshake_as_connector(
        &mut frames,
        &mut written,
        &LocalAgent::new(503, 0),
        &LinkOptions::to_peer(100)
    )
    .is_ok());
}

#[test]
fn handshake_on_a_stream_that_ends_or_breaks_is_an_error() {
    let (error, _) = connector_error(Vec::new(), &LinkOptions::to_peer(100));
    assert!(matches!(error, LinkError::Frame(FrameError::EndOfStream)));
    let announce = vector("msg-announce-feature");
    let (error, _) = connector_error(announce[..7].to_vec(), &LinkOptions::to_peer(100));
    assert!(matches!(
        error,
        LinkError::Frame(FrameError::Truncated {
            expected: 6,
            got: 3
        })
    ));
    // An ANNOUNCE_FEATURE that is one byte short does not decode.
    let (error, _) = connector_error(vec![0, 0, 0, 5, 1, 0, 100, 1, 0], &LinkOptions::default());
    assert!(matches!(error, LinkError::Message(_)));
}

#[test]
fn answerer_stops_without_a_word_on_another_protocol_revision() {
    let init = frame(&Message::Init {
        protocol_revision: 4,
        agent_id: 503,
        agent_epoch: 0,
    });
    let mut frames = FrameReader::new(Cursor::new(init));
    let mut written = Vec::new();
    let error = handshake_as_answerer(
        &mut frames,
        &mut written,
        &LocalAgent::new(100, 0),
        None,
        None,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::ProtocolRevision(4))
    ));
    assert!(written.is_empty());

    // SET_FEATURE must return this side's serializer id.
    let mut bytes = vector("msg-init");
    bytes.extend(frame(&Message::SetFeature { value: 0 }));
    let mut frames = FrameReader::new(Cursor::new(bytes));
    let error = handshake_as_answerer(
        &mut frames,
        &mut Vec::new(),
        &LocalAgent::new(100, 0),
        None,
        None,
    )
    .unwrap_err();
    assert!(matches!(
        error,
        LinkError::Handshake(HandshakeError::FeatureNotEchoed(0))
    ));
}

#[test]
fn file_transport_opens_read_write_and_treats_a_zero_read_as_the_end() {
    // The null device stands in for a resource-manager file whose read
    // returns 0: the write of INIT succeeds, the read ends the stream.
    let transport = Transport::file("/dev/null".as_ref(), ZeroRead::EndOfStream).unwrap();
    assert_eq!(transport.description(), "file:/dev/null");
    let error = Link::connect(
        transport,
        &LocalAgent::new(503, 0),
        LinkOptions::to_peer(100),
    )
    .unwrap_err();
    assert!(matches!(error, LinkError::Frame(FrameError::EndOfStream)));
}

/// Two links of this crate over TCP loopback: agent 503 connects, agent 400
/// answers and hosts an instance without reply interface.
#[test]
fn connector_and_answerer_of_this_crate_talk_to_each_other() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let instance = InstanceRef::new(Uuid::from_text("00000000-1111-2222-3333-444444444444"), 7);

    let (calls_tx, calls) = mpsc::channel::<(u16, Vec<u8>)>();
    let service = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let agent = LocalAgent::new(400, 2);
        let transport = Transport::from_tcp_stream(stream).unwrap();
        let (link, reader) = Link::accept(transport, &agent, None, LinkOptions::default()).unwrap();
        assert_eq!((link.peer().agent_id, link.peer().agent_epoch), (503, 0));
        link.host_service(
            instance,
            Box::new(move |method_id, args| {
                if method_id == 99 {
                    return Err(DeliveryError::UnknownMethod(method_id));
                }
                calls_tx
                    .send((method_id, args.to_vec()))
                    .map_err(|_| DeliveryError::ReceiverGone)
            }),
        )
        .unwrap();
        reader.run()
    });

    let agent = LocalAgent::new(503, 0);
    let transport = Transport::tcp(&address, Some(WAIT)).unwrap();
    let (link, reader) = Link::connect(transport, &agent, LinkOptions::to_peer(400)).unwrap();
    assert_eq!((link.peer().agent_id, link.peer().agent_epoch), (400, 2));
    let reader = std::thread::spawn(move || reader.run());

    // The answerer may still be registering its instance when the attach
    // arrives; an attach that is refused for that reason is simply repeated.
    let deadline = std::time::Instant::now() + WAIT;
    let attachment = loop {
        match link.attach(instance) {
            Ok(attachment) => break attachment,
            Err(LinkError::StubFailed { error, .. }) => {
                assert_eq!(error, ProxyError::IdPoolExhausted);
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            Err(other) => panic!("{other}"),
        }
    };
    // The refused attempts gave their proxy id back.
    assert_eq!(attachment.proxy_id(), 0);
    assert_eq!(attachment.reply_stub_id(), None);

    attachment.call(5, &[1, 2, 3]).unwrap();
    attachment.call(99, &[]).unwrap();
    attachment.call(6, &[]).unwrap();
    assert_eq!(calls.recv_timeout(WAIT).unwrap(), (5, vec![1, 2, 3]));
    // Method 99 was refused by the sink and dropped; 6 still arrives.
    assert_eq!(calls.recv_timeout(WAIT).unwrap(), (6, vec![]));

    // An instance nobody hosts is refused with the Java agent's code 8.
    let missing = InstanceRef::new(Uuid::NIL, 0);
    assert!(matches!(
        link.attach(missing),
        Err(LinkError::StubFailed {
            error: ProxyError::IdPoolExhausted,
            ..
        })
    ));
    // A stub with reply interface is refused too: the answerer hosts none.
    let refused = link.attach_with_reply(instance, Uuid::NIL, Box::new(|_, _| Ok(())));
    assert!(matches!(refused, Err(LinkError::StubFailed { .. })));

    attachment.detach().unwrap();
    link.close(Farewell::Exit).unwrap();
    assert!(matches!(reader.join().unwrap(), LinkEnd::LocalClose));
    // The answerer saw EXIT.
    assert!(matches!(service.join().unwrap(), LinkEnd::PeerExit));
    // After the end nothing can be sent or attached.
    assert!(matches!(link.attach(instance), Err(LinkError::Closed)));
    assert!(link.has_ended());
}

#[test]
fn sent_frames_of_two_threads_never_interleave() {
    // Two threads send calls with different fill bytes through one link.
    // The peer checks every frame whole; a torn frame would not decode or
    // would mix the fill bytes.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let instance = InstanceRef::new(Uuid::NIL, 1);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_by_service = Arc::clone(&seen);
    let (ready_tx, ready) = mpsc::channel();
    let service = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let transport = Transport::from_tcp_stream(stream).unwrap();
        let (link, reader) = Link::accept(
            transport,
            &LocalAgent::new(400, 0),
            None,
            LinkOptions::default(),
        )
        .unwrap();
        link.host_service(
            instance,
            Box::new(move |method_id, args| {
                assert!(args.iter().all(|byte| u16::from(*byte) == method_id));
                seen_by_service
                    .lock()
                    .unwrap()
                    .push((method_id, args.len()));
                Ok(())
            }),
        )
        .unwrap();
        ready_tx.send(()).unwrap();
        reader.run()
    });

    let transport = Transport::tcp(&address, Some(WAIT)).unwrap();
    let (link, reader) = Link::connect(
        transport,
        &LocalAgent::new(503, 0),
        LinkOptions::to_peer(400),
    )
    .unwrap();
    let reader = std::thread::spawn(move || reader.run());
    ready.recv_timeout(WAIT).unwrap();
    let attachment = Arc::new(link.attach(instance).unwrap());

    let senders: Vec<_> = [1u8, 2u8]
        .into_iter()
        .map(|fill| {
            let attachment = Arc::clone(&attachment);
            std::thread::spawn(move || {
                for round in 0..200usize {
                    let args = vec![fill; 1 + (round * 37) % 900];
                    attachment.call(u16::from(fill), &args).unwrap();
                }
            })
        })
        .collect();
    for sender in senders {
        sender.join().unwrap();
    }
    link.close(Farewell::Exit).unwrap();
    assert!(matches!(reader.join().unwrap(), LinkEnd::LocalClose));
    assert!(matches!(service.join().unwrap(), LinkEnd::PeerExit));

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 400);
    // Per sending thread, the calls arrived in call order.
    for fill in [1u16, 2u16] {
        let lengths: Vec<usize> = seen
            .iter()
            .filter(|(method_id, _)| *method_id == fill)
            .map(|(_, length)| *length)
            .collect();
        let expected: Vec<usize> = (0..200usize).map(|round| 1 + (round * 37) % 900).collect();
        assert_eq!(lengths, expected);
    }
}

#[test]
fn scripted_peer_reports_a_mismatch() {
    // The checker itself: a script that expects other bytes than the
    // client sends must fail, or the replay tests would prove nothing.
    let peer = ScriptedPeer::start(vec![Step::Expect(vec![0, 0, 0, 6, 0, 5, 0x01, 0xF8, 0, 0])]);
    let transport = Transport::tcp(&peer.address, Some(WAIT)).unwrap();
    let result = Link::connect(
        transport,
        &LocalAgent::new(503, 0),
        LinkOptions::to_peer(507),
    );
    assert!(result.is_err());
    let verdict = peer.join().unwrap_err();
    assert!(verdict.contains("client sent"), "{verdict}");
}
