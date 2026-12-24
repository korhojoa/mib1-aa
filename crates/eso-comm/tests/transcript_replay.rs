//! Replay of the two recorded exchanges of the vendor's own agents.
//!
//! A scripted peer plays the service (or broker) side of the transcript
//! byte for byte and compares every byte this crate's client sends with
//! what the vendor client sent at the same place, for the same scenario:
//! same agent id (503), epoch (0), ids and arguments. Nothing had to be
//! adjusted to match: the vendor run used the first proxy id, the first
//! stub id and the first reply-handle counter, which are this crate's
//! defaults too.

mod common;

use std::sync::mpsc;

use common::{collecting_trace, transcript, wait_for_trace, ScriptedPeer, Step, WAIT};
use eso_comm::agent::LocalAgent;
use eso_comm::broker::{BrokerClient, BrokerEvent, ServiceAction, BROKER_UUID};
use eso_comm::dsi::{DsiInterface, Validity};
use eso_comm::keypanel::{self, KeyPanel, KeyPanelEvent, KeyPanelInterface};
use eso_comm::link::{Farewell, Link, LinkEnd, LinkOptions};
use eso_comm::message::{InstanceRef, ProxyError};
use eso_comm::transport::Transport;

/// Turn a transcript into a script for the peer of `client`.
fn script_for(name: &str, client: u16) -> Vec<Step> {
    transcript(name)
        .into_iter()
        .filter_map(|line| match (line.from == client, line.frame) {
            (true, Some(frame)) => Some(Step::Expect(frame)),
            (true, None) => Some(Step::ExpectEnd),
            (false, Some(frame)) => Some(Step::Send(frame)),
            // The peer's own end of stream follows from the script ending.
            (false, None) => None,
        })
        .collect()
}

#[test]
fn two_agents_transcript_is_reproduced_byte_for_byte() {
    let script = script_for("transcript-two-agents.txt", 503);
    // 6 frames and the end of stream from the client, 9 frames from the
    // service.
    assert_eq!(
        script
            .iter()
            .filter(|step| matches!(step, Step::Expect(_)))
            .count(),
        6
    );
    assert_eq!(
        script
            .iter()
            .filter(|step| matches!(step, Step::Send(_)))
            .count(),
        9
    );
    let peer = ScriptedPeer::start(script);

    let agent = LocalAgent::new(503, 0);
    let transport = Transport::tcp(&peer.address, Some(WAIT)).unwrap();
    // INIT, ANNOUNCE_FEATURE, SET_FEATURE.
    let (link, reader) = Link::connect(transport, &agent, LinkOptions::to_peer(507)).unwrap();
    assert_eq!(link.peer().agent_id, 507);
    assert_eq!(link.peer().agent_epoch, 0);
    assert_eq!(link.peer().serializer, 1);
    let reader = std::thread::spawn(move || reader.run());

    // CREATE_RRSTUB, RRSTUB_CREATED, PROXY_ALIVE.
    let (events_tx, events) = mpsc::channel();
    let panel = KeyPanel::attach(&link, keypanel::INSTANCE, events_tx).unwrap();
    assert_eq!(panel.attachment().proxy_id(), 0);
    assert_eq!(panel.attachment().service_stub_id(), 0);
    assert_eq!(panel.attachment().reply_stub_id(), Some(0));
    assert_eq!(
        panel.attachment().reply_instance(),
        Some(InstanceRef::new(keypanel::REPLY_UUID, 0x81F7_0001))
    );

    // setNotification({1, 2, 13}).
    panel.subscribe_input().unwrap();

    // The seven updates, decoded to the values the vendor receiver printed.
    let expected = [
        KeyPanelEvent::Key {
            keyboard_id: 1,
            key_id: 78,
            state: 0,
            validity: Validity(0x81),
        },
        KeyPanelEvent::Encoder {
            keyboard_id: 1,
            key_id: 16,
            increment: 0,
            validity: Validity(0x81),
        },
        KeyPanelEvent::Gesture {
            keyboard_id: 13,
            gesture_id: 0,
            x: 0,
            y: 0,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: Validity(0x81),
        },
        KeyPanelEvent::Gesture {
            keyboard_id: 13,
            gesture_id: keypanel::gesture::PRESS,
            x: 400,
            y: 240,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: Validity(1),
        },
        KeyPanelEvent::Gesture {
            keyboard_id: 13,
            gesture_id: keypanel::gesture::RELEASE,
            x: 400,
            y: 240,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: Validity(1),
        },
        KeyPanelEvent::Key {
            keyboard_id: 1,
            key_id: 78,
            state: 1,
            validity: Validity(1),
        },
        KeyPanelEvent::Encoder {
            keyboard_id: 1,
            key_id: 16,
            increment: -2,
            validity: Validity(1),
        },
    ];
    for (index, expected) in expected.iter().enumerate() {
        let event = events
            .recv_timeout(WAIT)
            .unwrap_or_else(|error| panic!("update {index}: {error}"));
        assert_eq!(&event, expected, "update {index}");
    }
    // The first three confirm the subscription; the others are user input.
    assert!(events.try_recv().is_err());

    // DESTROY_STUB, then the end of the stream without EXIT, as the vendor
    // client does.
    panel.detach().unwrap();
    link.close(Farewell::Silent).unwrap();
    assert!(matches!(reader.join().unwrap(), LinkEnd::LocalClose));

    peer.join().unwrap();
}

#[test]
fn broker_link_transcript_is_reproduced_byte_for_byte() {
    let peer = ScriptedPeer::start(script_for("transcript-broker-link.txt", 503));

    let agent = LocalAgent::new(503, 0);
    let (trace, lines) = collecting_trace();
    let transport = Transport::tcp(&peer.address, Some(WAIT)).unwrap();
    // INIT, ANNOUNCE_FEATURE, SET_FEATURE, BROKER_ACK.
    let (link, reader) = Link::connect(
        transport,
        &agent,
        LinkOptions::to_broker(100).with_trace(trace),
    )
    .unwrap();
    let ack = link.peer().broker_ack.expect("BROKER_ACK");
    assert_eq!(ack.broker_agent_id, 100);
    assert_eq!(ack.broker, InstanceRef::new(BROKER_UUID, 0));
    assert_eq!((ack.assigned_agent_id, ack.assigned_agent_epoch), (503, 0));
    assert_eq!(link.peer().agent_epoch, 1);
    assert_eq!((agent.id(), agent.epoch()), (503, 0));
    let reader = std::thread::spawn(move || reader.run());

    // CREATE_STUB for the Broker instance, STUB_CREATED, PROXY_ALIVE,
    // announce.
    let (events_tx, events) = mpsc::channel();
    let broker = BrokerClient::start(&link, Some(events_tx)).unwrap();
    assert_eq!(broker.attachment().proxy_id(), 0);
    assert_eq!(broker.attachment().service_stub_id(), 0);

    // The broker attaches to this agent's Agent instance; the reader thread
    // answers STUB_CREATED. The transcript has that answer before the
    // lookup, so the lookup waits until it is on the wire. (In the vendor
    // agent the two are not ordered either; the recorded order is the
    // harness's.)
    wait_for_trace(&lines, "tx STUB_CREATED");

    // lookupService, then serviceUpdate: DSIKeyPanel instance 0 lives at
    // agent 400.
    let instance = KeyPanelInterface::instance_id(keypanel::INSTANCE);
    let home = broker.locate(&instance, WAIT).unwrap();
    assert_eq!(home, Ok(400));
    assert_eq!(broker.known_home(&instance.instance_ref()), Some(400));
    match events.recv_timeout(WAIT).unwrap() {
        BrokerEvent::Service(update) => {
            assert_eq!(update.action, ServiceAction::Registered);
            assert_eq!(update.reason, ProxyError::NormalOperation);
            assert_eq!(update.instance, Some(instance));
            assert_eq!(update.home_agent_id, 400);
        }
        other @ BrokerEvent::Agent(_) => panic!("{other:?}"),
    }

    // The script is at its end and closes: this side sees the end of the
    // stream without EXIT.
    peer.join().unwrap();
    assert!(matches!(reader.join().unwrap(), LinkEnd::EndOfStream));
    assert!(link.has_ended());

    // One trace line per frame, in wire order, with direction and type.
    let lines = lines.lock().unwrap();
    let frames: Vec<&str> = lines
        .iter()
        .filter(|line| line.starts_with("tx ") || line.starts_with("rx "))
        .map(|line| {
            let end = line.find(" frame=").expect("frame size");
            &line[..end]
        })
        .collect();
    assert_eq!(
        frames[..8],
        [
            "tx INIT",
            "rx ANNOUNCE_FEATURE",
            "tx SET_FEATURE",
            "rx BROKER_ACK",
            "tx CREATE_STUB",
            "rx STUB_CREATED",
            "tx PROXY_ALIVE",
            "tx CALL_METHOD",
        ]
    );
    assert_eq!(frames.len(), 13);
    assert_eq!(
        lines[0],
        "tx INIT frame=10 rev=5 agent=503 epoch=0 | 00 05 01 f7 00 00"
    );
}
