//! The client end to end against the stand-in peers of `common`: broker
//! lookup, then key panel, display management and audio management on a
//! service agent, with every frame the client sends compared to the
//! reference vectors where one exists (the stand-in hands out the stub ids
//! the vectors were made with). Then the ways a link ends.

mod common;

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use common::{
    call_frame, collecting_trace, frame, ints, vector, BrokerSpec, PeerSpec, ServiceSpec, TestPeer,
    WAIT,
};
use eso_comm::agent::LocalAgent;
use eso_comm::audio::{self, AudioEvent, AudioManagement, AudioManagementInterface};
use eso_comm::broker::{BrokerClient, BrokerEvent, InstanceId, LookupError, ServiceAction};
use eso_comm::display::{
    self, DisplayContext, DisplayEvent, DisplayManagement, DisplayManagementInterface,
};
use eso_comm::dsi::{Attributes, DsiInterface, Validity};
use eso_comm::keypanel::{self, KeyPanel, KeyPanelEvent, KeyPanelInterface};
use eso_comm::link::{Farewell, Link, LinkEnd, LinkError, LinkOptions, LinkReader};
use eso_comm::message::{InstanceRef, Message, ProxyError};
use eso_comm::transport::Transport;
use eso_comm::wire::Uuid;

const BROKER_AGENT: u16 = 100;
const SERVICE_AGENT: u16 = 400;
const CLIENT_AGENT: u16 = 503;

/// Stub ids of the `call-*` vectors.
const BROKER_STUB: u16 = 4;
const KEYPANEL_STUB: u16 = 9;
const DISPLAY_STUB: u16 = 3;
const AUDIO_STUB: u16 = 6;

fn keypanel_instance() -> InstanceRef {
    InstanceRef::new(keypanel::REQUEST_UUID, keypanel::INSTANCE)
}

fn display_instance() -> InstanceRef {
    InstanceRef::new(display::REQUEST_UUID, display::INSTANCE)
}

fn audio_instance() -> InstanceRef {
    InstanceRef::new(audio::REQUEST_UUID, audio::INSTANCE)
}

/// A key-panel service: answers the array subscription with one confirming
/// update per attribute (validity 0x81), as the specification expects of
/// the unit's service.
fn keypanel_service() -> ServiceSpec {
    ServiceSpec {
        instance: keypanel_instance(),
        stub_id: KEYPANEL_STUB,
        answers_attach: true,
        behaviour: Box::new(|method_id, _args| {
            if method_id == keypanel::method::SET_NOTIFICATION_LIST {
                vec![
                    (keypanel::method::UPDATE_KEY, ints(&[1, 0, 0, 0x81])),
                    (keypanel::method::UPDATE_ENCODER, ints(&[1, 16, 0, 0x81])),
                    (
                        keypanel::method::UPDATE_GESTURE,
                        ints(&[13, 0, 0, 0, 0, 0, 0, 0x81]),
                    ),
                ]
            } else {
                Vec::new()
            }
        }),
    }
}

/// A display manager: confirms a switch with `activeContext` and echoes the
/// session, answers `getExtents`, `lockDisplay` and `unlockDisplay`.
fn display_service() -> ServiceSpec {
    ServiceSpec {
        instance: display_instance(),
        stub_id: DISPLAY_STUB,
        answers_attach: true,
        behaviour: Box::new(|method_id, args| match method_id {
            display::method::SWITCH_CONTEXT => {
                vec![(display::method::ACTIVE_CONTEXT, args.to_vec())]
            }
            display::method::GET_EXTENTS => {
                let mut reply = args.to_vec();
                reply.extend(ints(&[800, 480]));
                vec![(display::method::EXTENTS, reply)]
            }
            display::method::LOCK_DISPLAY => {
                vec![(display::method::LOCK_DISPLAY_RESULT, ints(&[0]))]
            }
            display::method::UNLOCK_DISPLAY => {
                vec![(display::method::UNLOCK_DISPLAY_RESULT, ints(&[0]))]
            }
            _ => Vec::new(),
        }),
    }
}

/// An audio manager that grants connection 240 and refuses every other.
fn audio_service() -> ServiceSpec {
    ServiceSpec {
        instance: audio_instance(),
        stub_id: AUDIO_STUB,
        answers_attach: true,
        behaviour: Box::new(|method_id, args| match method_id {
            audio::method::SET_NOTIFICATION_ALL => {
                vec![(audio::method::UPDATE_AM_AVAILABLE, ints(&[3, 1, 0x81]))]
            }
            audio::method::REQUEST_CONNECTION => {
                let connection_and_terminal = args[..8].to_vec();
                if args[..4] == ints(&[240])[..] {
                    vec![(audio::method::START_CONNECTION, connection_and_terminal)]
                } else {
                    let mut reply = connection_and_terminal;
                    reply.extend(ints(&[5]));
                    vec![(audio::method::ERROR_CONNECTION, reply)]
                }
            }
            audio::method::FADE_TO_CONNECTION => {
                vec![(audio::method::FADED_IN, args.to_vec())]
            }
            audio::method::RELEASE_CONNECTION => {
                vec![(audio::method::STOP_CONNECTION, args.to_vec())]
            }
            _ => Vec::new(),
        }),
    }
}

fn service_peer(services: Vec<ServiceSpec>) -> TestPeer {
    TestPeer::start(PeerSpec {
        agent_id: SERVICE_AGENT,
        epoch: 2,
        broker: None,
        services,
    })
}

fn broker_peer() -> TestPeer {
    let directory = HashMap::from([
        (keypanel_instance(), SERVICE_AGENT),
        (display_instance(), SERVICE_AGENT),
        (audio_instance(), SERVICE_AGENT),
    ]);
    TestPeer::start(PeerSpec {
        agent_id: BROKER_AGENT,
        epoch: 7,
        broker: Some(BrokerSpec {
            stub_id: BROKER_STUB,
            assign: Some((CLIENT_AGENT, 3)),
            directory,
        }),
        services: Vec::new(),
    })
}

fn connect(peer: &TestPeer, agent: &LocalAgent, options: LinkOptions) -> (Link, LinkReader) {
    let transport = Transport::tcp(&peer.address, Some(WAIT)).unwrap();
    Link::connect(transport, agent, options).unwrap()
}

fn spawn_reader(reader: LinkReader) -> Receiver<LinkEnd> {
    let (end_tx, end) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = end_tx.send(reader.run());
    });
    end
}

fn next<T>(events: &Receiver<T>) -> T {
    events.recv_timeout(WAIT).expect("an event")
}

/// Skip the three handshake frames a peer recorded.
fn skip_handshake(peer: &TestPeer) {
    assert_eq!(peer.next_received(), vector("msg-init"));
    assert_eq!(peer.next_received(), vector("msg-set-feature"));
}

#[test]
fn broker_lookup_then_the_three_services() {
    let broker_peer = broker_peer();
    let services = service_peer(vec![keypanel_service(), display_service(), audio_service()]);
    let agent = LocalAgent::new(CLIENT_AGENT, 0);

    let (broker_link, broker_end, _broker) = broker_part(&broker_peer, &agent);

    // The service link. INIT now carries the epoch the broker assigned.
    let (link, reader) = connect(&services, &agent, LinkOptions::to_peer(SERVICE_AGENT));
    let service_end = spawn_reader(reader);
    assert_eq!(
        services.next_received(),
        frame(&Message::Init {
            protocol_revision: 5,
            agent_id: CLIENT_AGENT,
            agent_epoch: 3
        })
    );
    assert_eq!(services.next_received(), vector("msg-set-feature"));
    assert_eq!(
        services.next_sent(),
        frame(&Message::AnnounceFeature {
            agent_id: SERVICE_AGENT,
            feature: 1,
            agent_epoch: 2
        })
    );

    let (panel, panel_events) = keypanel_part(&link, &services);
    let (_screen, display_events) = display_part(&link, &services);
    let (_sound, audio_events) = audio_part(&link, &services);

    // Detach and close.
    panel.detach().unwrap();
    assert_eq!(services.next_received(), vector("msg-destroy-stub"));
    link.close(Farewell::Exit).unwrap();
    assert_eq!(services.next_received(), vector("msg-exit"));
    assert!(matches!(next(&service_end), LinkEnd::LocalClose));
    broker_link.close(Farewell::Silent).unwrap();
    assert!(matches!(next(&broker_end), LinkEnd::LocalClose));
    // No event was left over, and the channels are closed with the links.
    assert!(panel_events.recv_timeout(WAIT).is_err());
    assert!(display_events.recv_timeout(WAIT).is_err());
    assert!(audio_events.recv_timeout(WAIT).is_err());
    services.join();
    broker_peer.join();
}

/// The broker link: handshake with `BROKER_ACK`, announce, lookups.
fn broker_part(
    broker_peer: &TestPeer,
    agent: &LocalAgent,
) -> (Link, Receiver<LinkEnd>, BrokerClient) {
    let (broker_link, reader) = connect(broker_peer, agent, LinkOptions::to_broker(BROKER_AGENT));
    let broker_end = spawn_reader(reader);
    // The stand-in sent exactly the vector's handshake bytes.
    assert_eq!(broker_peer.next_sent(), vector("msg-announce-feature"));
    assert_eq!(broker_peer.next_sent(), vector("msg-broker-ack"));
    // The broker's assignment is in force.
    assert_eq!((agent.id(), agent.epoch()), (CLIENT_AGENT, 3));
    skip_handshake(broker_peer);

    let (broker_events_tx, broker_events) = mpsc::channel();
    let broker = BrokerClient::start(&broker_link, Some(broker_events_tx)).unwrap();
    assert_eq!(
        broker_peer.next_received(),
        vector("msg-create-stub-broker")
    );
    assert_eq!(broker_peer.next_received(), vector("msg-proxy-alive"));
    assert_eq!(broker_peer.next_received(), vector("call-broker-announce"));

    let home = broker
        .locate(&KeyPanelInterface::instance_id(keypanel::INSTANCE), WAIT)
        .unwrap();
    assert_eq!(home, Ok(SERVICE_AGENT));
    // The stand-in's attach to the Agent instance and the lookup are not
    // ordered against each other; take both and check each.
    let mut after_announce = [broker_peer.next_received(), broker_peer.next_received()];
    after_announce.sort_by_key(Vec::len);
    assert_eq!(
        after_announce[0],
        frame(&Message::StubCreated {
            proxy_id: 0,
            stub_id: 0
        })
    );
    assert_eq!(after_announce[1], vector("call-broker-lookupservice"));
    match next(&broker_events) {
        BrokerEvent::Service(update) => {
            assert_eq!(update.action, ServiceAction::Registered);
            assert_eq!(update.home_agent_id, SERVICE_AGENT);
        }
        other @ BrokerEvent::Agent(_) => panic!("{other:?}"),
    }
    for instance in [
        DisplayManagementInterface::instance_id(display::INSTANCE),
        AudioManagementInterface::instance_id(audio::INSTANCE),
    ] {
        assert_eq!(broker.locate(&instance, WAIT).unwrap(), Ok(SERVICE_AGENT));
    }
    // An instance the broker does not know: the negative answer, at once.
    let unknown = InstanceId::new(Uuid::NIL, 5, Uuid::NIL);
    assert_eq!(
        broker.locate(&unknown, WAIT).unwrap(),
        Err(LookupError::NotRegistered(ProxyError::ServiceNotAvailable))
    );
    assert_eq!(broker.known_home(&unknown.instance_ref()), None);
    // Skip the three lookups the stand-in recorded since.
    for _ in 0..3 {
        assert_eq!(broker_peer.next_received()[7..9], [0, 1]);
    }

    // The optional registrations of the Java agent, through the client:
    // registerService for a hosted instance gives the vector's bytes, and
    // the Agent instance is the one that was announced.
    broker
        .register_service(&KeyPanelInterface::instance_id(keypanel::INSTANCE))
        .unwrap();
    assert_eq!(
        broker_peer.next_received(),
        vector("call-broker-registerservice")
    );
    assert_eq!(
        broker.own_agent_instance(),
        InstanceId::new(
            eso_comm::broker::AGENT_UUID,
            u32::from(CLIENT_AGENT),
            eso_comm::broker::AGENT_INTERFACE_KEY
        )
    );
    (broker_link, broker_end, broker)
}

/// The key panel: attach, subscribe, confirmations, then input in order.
fn keypanel_part(link: &Link, services: &TestPeer) -> (KeyPanel, Receiver<KeyPanelEvent>) {
    let (panel_events_tx, panel_events) = mpsc::channel();
    let panel = KeyPanel::attach(link, keypanel::INSTANCE, panel_events_tx).unwrap();
    // Proxy 0 is the broker attachment, stub 0 the Agent instance's stub
    // for the broker: ids are per agent, not per link.
    assert_eq!(
        services.next_received(),
        frame(&Message::CreateRrStub {
            agent_id: CLIENT_AGENT,
            proxy_id: 1,
            instance: keypanel_instance(),
            reply_instance: InstanceRef::new(keypanel::REPLY_UUID, 0x81F7_0001),
            reply_stub_id: 1,
        })
    );
    // The stand-in's answer is the vector's RRSTUB_CREATED (proxy 1 ->
    // stub 9, third field 1 as a Java service fills it).
    assert_eq!(services.next_sent(), vector("msg-rrstub-created"));
    assert_eq!(
        services.next_received(),
        frame(&Message::ProxyAlive {
            stub_id: KEYPANEL_STUB
        })
    );
    assert_eq!(panel.attachment().service_stub_id(), KEYPANEL_STUB);
    assert_eq!(panel.attachment().reply_proxy_id(), Some(1));
    assert_eq!(
        panel.reply_instance_id(),
        Some(InstanceId::new(
            keypanel::REPLY_UUID,
            0x81F7_0001,
            keypanel::REPLY_INTERFACE_KEY
        ))
    );

    panel.subscribe_input().unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-keypanel-setnotification-array")
    );
    // The three confirming updates first, flagged as such.
    for _ in 0..3 {
        let validity = match next(&panel_events) {
            KeyPanelEvent::Key { validity, .. }
            | KeyPanelEvent::Encoder { validity, .. }
            | KeyPanelEvent::Gesture { validity, .. } => validity,
            other => panic!("{other:?}"),
        };
        assert!(validity.is_confirmation() && validity.is_valid());
    }
    expect_user_input(services, &panel_events);
    (panel, panel_events)
}

/// User input, delivered in the order the service sends it.
fn expect_user_input(services: &TestPeer, panel_events: &Receiver<KeyPanelEvent>) {
    let gesture = keypanel::method::UPDATE_GESTURE;
    let key = keypanel::method::UPDATE_KEY;
    let encoder = keypanel::method::UPDATE_ENCODER;
    services.emit(
        keypanel_instance(),
        gesture,
        &ints(&[13, 4, 400, 240, 0, 0, 0, 1]),
    );
    services.emit(
        keypanel_instance(),
        gesture,
        &ints(&[13, 5, 410, 236, 10, -4, 0, 1]),
    );
    services.emit(
        keypanel_instance(),
        gesture,
        &ints(&[13, 3, 410, 236, 0, 0, 0, 1]),
    );
    services.emit(keypanel_instance(), key, &ints(&[1, 78, 1, 1]));
    services.emit(keypanel_instance(), key, &ints(&[1, 78, 0, 1]));
    services.emit(keypanel_instance(), encoder, &ints(&[1, 16, -3, 1]));
    let touch = |gesture_id, x, y, par1, par2| KeyPanelEvent::Gesture {
        keyboard_id: keypanel::keyboard::TOUCHSCREEN_FRONT,
        gesture_id,
        x,
        y,
        par1,
        par2,
        par3: 0,
        validity: Validity(1),
    };
    let menu = |state| KeyPanelEvent::Key {
        keyboard_id: keypanel::keyboard::FCC,
        key_id: keypanel::key::MENU,
        state,
        validity: Validity(1),
    };
    assert_eq!(
        next(panel_events),
        touch(keypanel::gesture::PRESS, 400, 240, 0, 0)
    );
    assert_eq!(
        next(panel_events),
        touch(keypanel::gesture::DRAG, 410, 236, 10, -4)
    );
    assert_eq!(
        next(panel_events),
        touch(keypanel::gesture::RELEASE, 410, 236, 0, 0)
    );
    assert_eq!(next(panel_events), menu(keypanel::key_state::PRESSED));
    assert_eq!(next(panel_events), menu(keypanel::key_state::RELEASED));
    assert_eq!(
        next(panel_events),
        KeyPanelEvent::Encoder {
            keyboard_id: 1,
            key_id: keypanel::key::DDS,
            increment: -3,
            validity: Validity(1),
        }
    );
}

/// Display management: declare, switch, and the plain requests.
fn display_part(link: &Link, services: &TestPeer) -> (DisplayManagement, Receiver<DisplayEvent>) {
    let (display_events_tx, display_events) = mpsc::channel();
    let screen = DisplayManagement::attach(link, display::INSTANCE, display_events_tx).unwrap();
    assert_eq!(
        services.next_received(),
        frame(&Message::CreateRrStub {
            agent_id: CLIENT_AGENT,
            proxy_id: 2,
            instance: display_instance(),
            reply_instance: InstanceRef::new(display::REPLY_UUID, 0x81F7_0001),
            reply_stub_id: 2,
        })
    );
    assert_eq!(
        services.next_received(),
        frame(&Message::ProxyAlive {
            stub_id: DISPLAY_STUB
        })
    );
    screen
        .declare_contexts(&[DisplayContext::new(17, &[16, 56])])
        .unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-declarecontexts")
    );
    screen.switch_context(17, 0, 1).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-switchcontext")
    );
    assert_eq!(
        next(&display_events),
        DisplayEvent::ActiveContext {
            context_id: 17,
            display_id: 0,
            session_id: 1
        }
    );
    screen.set_opacity(56, 0, 255).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-setopacity")
    );
    screen.set_position(56, 0, 0, 0).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-setposition")
    );
    screen.get_extents(56).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-getextents")
    );
    assert_eq!(
        next(&display_events),
        DisplayEvent::Extents {
            cid: 56,
            width: 800,
            height: 480
        }
    );
    screen.lock_display(0).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-lockdisplay")
    );
    assert_eq!(next(&display_events), DisplayEvent::LockDisplayResult(0));
    screen.unlock_display(0).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-displaymanagement-unlockdisplay")
    );
    assert_eq!(next(&display_events), DisplayEvent::UnlockDisplayResult(0));
    // Back to the HMI's own context; the session comes back with it.
    screen
        .switch_context(display::HMI_CONTEXT, 0, 0x4D31_4141)
        .unwrap();
    services.next_received();
    assert_eq!(
        next(&display_events),
        DisplayEvent::ActiveContext {
            context_id: 0,
            display_id: 0,
            session_id: 0x4D31_4141
        }
    );
    (screen, display_events)
}

/// Audio management: request to audible, release, and a refusal.
fn audio_part(link: &Link, services: &TestPeer) -> (AudioManagement, Receiver<AudioEvent>) {
    let (audio_events_tx, audio_events) = mpsc::channel();
    let sound = AudioManagement::attach(link, audio::INSTANCE, audio_events_tx).unwrap();
    services.next_received(); // CREATE_RRSTUB
    assert_eq!(
        services.next_received(),
        frame(&Message::ProxyAlive {
            stub_id: AUDIO_STUB
        })
    );
    let connection = audio::connection::MIRRORLINK;
    let terminal = audio::terminal::FRONT_DRIVER;
    sound.set_notification(Attributes::All).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-audiomanagement-setnotification-all")
    );
    match next(&audio_events) {
        AudioEvent::AmAvailable {
            available,
            validity,
            ..
        } => {
            assert_eq!(available, audio::am_available::AVAILABLE);
            assert!(validity.is_confirmation());
        }
        other => panic!("{other:?}"),
    }
    sound
        .request_connection(connection, terminal, audio::group::SINGLE_USER_DEFAULT)
        .unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-audiomanagement-requestconnection")
    );
    assert_eq!(
        next(&audio_events),
        AudioEvent::StartConnection {
            connection,
            terminal
        }
    );
    sound.set_volumelock(connection, terminal, true).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-audiomanagement-setvolumelock")
    );
    sound.fade_to_connection(connection, terminal).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-audiomanagement-fadetoconnection")
    );
    assert_eq!(
        next(&audio_events),
        AudioEvent::FadedIn {
            connection,
            terminal
        }
    );
    sound.set_volumelock(connection, terminal, false).unwrap();
    assert_eq!(
        services.next_received(),
        call_frame(AUDIO_STUB, 17, &[0, 0, 0, 0xF0, 0, 0, 0, 1, 0x00])
    );
    sound.release_connection(connection, terminal).unwrap();
    assert_eq!(
        services.next_received(),
        vector("call-audiomanagement-releaseconnection")
    );
    assert_eq!(
        next(&audio_events),
        AudioEvent::StopConnection {
            connection,
            terminal
        }
    );
    sound
        .request_connection(audio::connection::MIRRORLINK_PHONE, terminal, 0)
        .unwrap();
    services.next_received();
    assert_eq!(
        next(&audio_events),
        AudioEvent::ErrorConnection {
            connection: 241,
            terminal,
            error_code: audio::connection_error::INVALID_SRC_SNK_ID
        }
    );
    (sound, audio_events)
}

#[test]
fn peer_closing_mid_stream_ends_the_reader_and_fails_what_waits() {
    let mut silent = display_service();
    silent.answers_attach = false;
    let services = service_peer(vec![keypanel_service(), silent]);
    let agent = LocalAgent::new(CLIENT_AGENT, 0);
    let options = LinkOptions {
        // Far above the test's own bound: the attach below must be ended by
        // the link, not by its timeout.
        attach_timeout: WAIT * 6,
        ..LinkOptions::to_peer(SERVICE_AGENT)
    };
    let (link, reader) = connect(&services, &agent, options);
    let end = spawn_reader(reader);

    let (panel_events_tx, panel_events) = mpsc::channel();
    let panel = KeyPanel::attach(&link, keypanel::INSTANCE, panel_events_tx).unwrap();
    panel.subscribe_input().unwrap();
    for _ in 0..3 {
        next(&panel_events);
    }

    // An attach that the peer never answers, on a thread of its own.
    let waiting_link = link.clone();
    let (attach_result_tx, attach_result) = mpsc::channel();
    std::thread::spawn(move || {
        let (events_tx, _events) = mpsc::channel();
        let started = Instant::now();
        let result = DisplayManagement::attach(&waiting_link, display::INSTANCE, events_tx);
        let _ = attach_result_tx.send((result.map(|_| ()), started.elapsed()));
    });
    // Wait until the peer has the CREATE_RRSTUB, then cut the connection.
    loop {
        let received = services.next_received();
        if received[4] == 12 && received[9..25] == display::REQUEST_UUID.as_bytes()[..] {
            break;
        }
    }
    services.close();

    // The reader ends with a clear reason.
    let ended = next(&end);
    assert!(matches!(ended, LinkEnd::EndOfStream), "{ended}");
    assert!(!ended.is_orderly());
    assert_eq!(ended.to_string(), "the peer closed the stream without EXIT");
    // The waiting attach fails with "closed", long before its timeout.
    let (result, waited) = attach_result.recv_timeout(WAIT).unwrap();
    assert!(matches!(result, Err(LinkError::Closed)), "{result:?}");
    assert!(waited < WAIT, "{waited:?}");
    // Calls fail, new attaches fail, the event channel is disconnected.
    assert!(matches!(panel.subscribe_input(), Err(LinkError::Closed)));
    let (events_tx, _events) = mpsc::channel();
    assert!(matches!(
        KeyPanel::attach(&link, keypanel::INSTANCE, events_tx),
        Err(LinkError::Closed)
    ));
    assert!(matches!(
        panel_events.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
    assert!(matches!(panel.detach(), Err(LinkError::Closed)));
    assert!(link.has_ended());
    // The ids went back to the agent: a new link starts at 0 again.
    let again = service_peer(vec![keypanel_service()]);
    let (link, reader) = connect(&again, &agent, LinkOptions::to_peer(SERVICE_AGENT));
    let _end = spawn_reader(reader);
    let (events_tx, _events) = mpsc::channel();
    let panel = KeyPanel::attach(&link, keypanel::INSTANCE, events_tx).unwrap();
    assert_eq!(panel.attachment().proxy_id(), 0);
    assert_eq!(panel.attachment().reply_stub_id(), Some(0));
    // The reply counter does not go back: it is per process and interface.
    assert_eq!(
        panel.attachment().reply_instance(),
        Some(InstanceRef::new(keypanel::REPLY_UUID, 0x81F7_0002))
    );
    link.close(Farewell::Silent).unwrap();
}

#[test]
fn peer_closing_inside_a_frame_is_reported_as_a_broken_stream() {
    let services = service_peer(vec![keypanel_service()]);
    let agent = LocalAgent::new(CLIENT_AGENT, 0);
    let (link, reader) = connect(&services, &agent, LinkOptions::to_peer(SERVICE_AGENT));
    let end = spawn_reader(reader);
    // A header that promises 37 bytes, 5 of them, then the close.
    services.send_raw(&[0, 0, 0, 0x25, 6, 0, 0, 0, 0x14]);
    services.close();
    let ended = next(&end);
    assert!(
        matches!(
            ended,
            LinkEnd::Failed(eso_comm::message::FrameError::Truncated {
                expected: 37,
                got: 5
            })
        ),
        "{ended}"
    );
    assert!(link.has_ended());
}

#[test]
fn exit_from_the_peer_is_an_orderly_end() {
    let services = service_peer(vec![keypanel_service()]);
    let agent = LocalAgent::new(CLIENT_AGENT, 0);
    let (link, reader) = connect(&services, &agent, LinkOptions::to_peer(SERVICE_AGENT));
    let end = spawn_reader(reader);
    services.send_raw(&vector("msg-exit"));
    let ended = next(&end);
    assert!(matches!(ended, LinkEnd::PeerExit));
    assert!(ended.is_orderly());
    assert!(link.has_ended());
    // Closing an ended link is harmless.
    link.close(Farewell::Exit).unwrap();
}

#[test]
fn refused_stub_is_reported_and_its_ids_are_reused() {
    // The peer hosts nothing: STUB_FAILED code 8 for every attach.
    let services = service_peer(Vec::new());
    let agent = LocalAgent::new(CLIENT_AGENT, 0);
    let (link, reader) = connect(&services, &agent, LinkOptions::to_peer(SERVICE_AGENT));
    let _end = spawn_reader(reader);
    for _ in 0..3 {
        let (events_tx, events) = mpsc::channel();
        match KeyPanel::attach(&link, keypanel::INSTANCE, events_tx) {
            Err(LinkError::StubFailed { proxy_id, error }) => {
                assert_eq!(proxy_id, 0);
                assert_eq!(error, ProxyError::IdPoolExhausted);
            }
            other => panic!("{other:?}"),
        }
        // The sink of the failed attach is gone.
        assert!(matches!(
            events.recv_timeout(WAIT),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }
    link.close(Farewell::Silent).unwrap();
}

#[test]
fn attach_that_gets_no_answer_times_out_and_a_late_answer_is_cleaned_up() {
    use common::{ScriptedPeer, Step};

    let (go_tx, go) = mpsc::channel();
    let create = |proxy_id: u16, reply_stub_id: u16, counter: u32| {
        frame(&Message::CreateRrStub {
            agent_id: CLIENT_AGENT,
            proxy_id,
            instance: keypanel_instance(),
            reply_instance: InstanceRef::new(keypanel::REPLY_UUID, 0x81F7_0000 | counter),
            reply_stub_id,
        })
    };
    let peer = ScriptedPeer::start(vec![
        Step::Expect(vector("msg-init")),
        Step::Send(frame(&Message::AnnounceFeature {
            agent_id: SERVICE_AGENT,
            feature: 1,
            agent_epoch: 0,
        })),
        Step::Expect(vector("msg-set-feature")),
        // First attach: proxy 0, reply stub 0. No answer until the test
        // says so.
        Step::Expect(create(0, 0, 1)),
        Step::WaitFor(go),
        // Second attach while the first is abandoned: its ids are NOT
        // reused, so this is proxy 1 and reply stub 1.
        Step::Expect(create(1, 1, 2)),
        // The late answer to the first attach, and a call to its reply
        // stub, which must be dropped.
        Step::Send(frame(&Message::RrStubCreated {
            proxy_id: 0,
            stub_id: 7,
            reply_proxy_id: 0,
        })),
        Step::Send(call_frame(0, 21, &ints(&[1, 78, 1, 1]))),
        // The client gives the unwanted stub back.
        Step::Expect(frame(&Message::DestroyStub { stub_id: 7 })),
        // The answer to the second attach.
        Step::Send(frame(&Message::RrStubCreated {
            proxy_id: 1,
            stub_id: 8,
            reply_proxy_id: 1,
        })),
        Step::Expect(frame(&Message::ProxyAlive { stub_id: 8 })),
        // Third attach: the late answer freed proxy 0 and reply stub 0.
        Step::Expect(create(0, 0, 3)),
        Step::Send(frame(&Message::StubFailed {
            proxy_id: 0,
            error_code: 8,
        })),
        Step::ExpectEnd,
    ]);

    // The bound of every attach of this link. The first attach waits it
    // out on purpose; the others are answered by the script within a local
    // round trip, far inside it.
    let attach_timeout = Duration::from_millis(500);
    let agent = LocalAgent::new(CLIENT_AGENT, 0);
    let (trace, lines) = collecting_trace();
    let options = LinkOptions {
        attach_timeout,
        ..LinkOptions::to_peer(SERVICE_AGENT).with_trace(trace)
    };
    let transport = Transport::tcp(&peer.address, Some(WAIT)).unwrap();
    let (link, reader) = Link::connect(transport, &agent, options).unwrap();
    let end = spawn_reader(reader);

    let (first_tx, first_events) = mpsc::channel();
    match KeyPanel::attach(&link, keypanel::INSTANCE, first_tx) {
        Err(LinkError::AttachTimeout { proxy_id, waited }) => {
            assert_eq!(proxy_id, 0);
            assert_eq!(waited, attach_timeout);
        }
        other => panic!("{other:?}"),
    }
    // Nothing reached the abandoned attachment's channel, and it is closed.
    assert!(matches!(
        first_events.recv_timeout(WAIT),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));

    // The script goes on once the second request is on its way.
    go_tx.send(()).unwrap();
    let (second_tx, second_events) = mpsc::channel();
    let panel = KeyPanel::attach(&link, keypanel::INSTANCE, second_tx).unwrap();
    assert_eq!(panel.attachment().proxy_id(), 1);
    assert_eq!(panel.attachment().reply_stub_id(), Some(1));
    assert_eq!(panel.attachment().service_stub_id(), 8);
    // The call to the abandoned reply stub 0 went nowhere.
    assert!(second_events.try_recv().is_err());
    common::wait_for_trace(&lines, "late answer for proxy 0: stub 7 released again");
    common::wait_for_trace(&lines, "CALL_METHOD to unknown stub 0 dropped");

    // After the late answer the first ids are free again: the next attach
    // uses proxy 0 and reply stub 0 (the script checks the bytes).
    let (third_tx, _third_events) = mpsc::channel();
    assert!(matches!(
        KeyPanel::attach(&link, keypanel::INSTANCE, third_tx),
        Err(LinkError::StubFailed { proxy_id: 0, .. })
    ));

    link.close(Farewell::Silent).unwrap();
    assert!(matches!(next(&end), LinkEnd::LocalClose));
    peer.join().unwrap();
}
