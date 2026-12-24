//! Layers 4 and 5 against the `call-*` and `note-*` reference vectors.
//!
//! `call-*`: the typed request encoders must give the vendor proxy's bytes
//! for the same arguments (method id and arguments; the stub id is the one
//! the harness set). `note-*`: the reply decoders must read the values the
//! vendor's reply service read from the same frames. Every constant that a
//! vector can check (interface UUIDs, method ids, attribute ids, the
//! gesture and key values in the notes) is checked here.

mod common;

use common::{call_frame, ints, vector, vector_body};
use eso_comm::audio::{self, AudioEvent, AudioRequest};
use eso_comm::broker::{
    self, AgentCall, AgentUpdate, BrokerRequest, InstanceId, ServiceAction, ServiceUpdate,
};
use eso_comm::display::{self, DisplayContext, DisplayEvent, DisplayRequest};
use eso_comm::dsi::{AsyncException, Attributes, DsiInterface, Validity};
use eso_comm::keypanel::{self, KeyPanelEvent, KeyPanelRequest};
use eso_comm::link::DeliveryError;
use eso_comm::message::{Message, ProxyError};
use eso_comm::wire::{Uuid, WireError};

/// Stub ids the harness used when it produced the `call-*` vectors.
const BROKER_STUB: u16 = 4;
const AGENT_STUB: u16 = 2;
const KEYPANEL_STUB: u16 = 9;
const DISPLAY_STUB: u16 = 3;
const AUDIO_STUB: u16 = 6;

fn assert_call(case: &str, stub_id: u16, encoded: Result<(u16, Vec<u8>), WireError>) {
    let (method_id, args) = encoded.unwrap();
    assert_eq!(
        call_frame(stub_id, method_id, &args),
        vector(case),
        "{case}"
    );
}

/// Split a `CALL_METHOD` vector into stub id, method id and arguments.
fn call_parts(case: &str) -> (u16, u16, Vec<u8>) {
    match Message::decode(&vector_body(case)).unwrap() {
        Message::CallMethod {
            stub_id,
            method_id,
            args,
        } => (stub_id, method_id, args),
        other => panic!("{case} is a {}", other.name()),
    }
}

fn keypanel_instance() -> InstanceId {
    keypanel::KeyPanelInterface::instance_id(keypanel::INSTANCE)
}

#[test]
fn interface_uuids_match_the_vectors() {
    // DSIKeyPanel request UUID and key: ser-uuid, ser-struct-broker-instanceid
    // and the broker calls. Reply UUID: msg-create-rrstub-keypanel (checked in
    // message_vectors.rs). Broker and Agent UUIDs and keys: msg-broker-ack,
    // call-broker-announce.
    assert_eq!(vector("ser-uuid"), keypanel::REQUEST_UUID.as_bytes());
    let instance = vector("ser-struct-broker-instanceid");
    assert_eq!(&instance[7..23], keypanel::REQUEST_UUID.as_bytes());
    assert_eq!(
        &instance[33..49],
        keypanel::REQUEST_INTERFACE_KEY.as_bytes()
    );
    let rrstub = vector("msg-create-rrstub-keypanel");
    assert_eq!(&rrstub[9..25], keypanel::REQUEST_UUID.as_bytes());
    assert_eq!(&rrstub[29..45], keypanel::REPLY_UUID.as_bytes());
    let ack = vector("msg-broker-ack");
    assert_eq!(&ack[7..23], broker::BROKER_UUID.as_bytes());
    assert_eq!(&ack[27..43], broker::BROKER_INTERFACE_KEY.as_bytes());
    let announce = vector("call-broker-announce");
    assert_eq!(&announce[16..32], broker::AGENT_UUID.as_bytes());
    assert_eq!(&announce[42..58], broker::AGENT_INTERFACE_KEY.as_bytes());
}

#[test]
fn interface_uuids_without_a_vector_match_the_specification_text() {
    // No vector carries the display or audio UUIDs (their call vectors hold
    // only stub ids), nor any reply interface key. These pin the constants
    // to the text of specification 5.1.1, 5.2.1 and 5.3.1.
    let text = |uuid: Uuid| uuid.to_string();
    assert_eq!(
        text(keypanel::REPLY_INTERFACE_KEY),
        "91ce2fb6-c5e8-57e8-86d0-19732582d5b7"
    );
    assert_eq!(
        text(display::REQUEST_UUID),
        "0d85c3ca-aa14-5938-88df-8dcafa49fe81"
    );
    assert_eq!(
        text(display::REQUEST_INTERFACE_KEY),
        "7ac50fa4-e5a7-5fd6-bec7-11facc940593"
    );
    assert_eq!(
        text(display::REPLY_UUID),
        "f20ac96e-5798-5645-b002-79c3f154460f"
    );
    assert_eq!(
        text(display::REPLY_INTERFACE_KEY),
        "1a51aad5-8e25-5ca2-8ac7-8f4ab9e2c206"
    );
    assert_eq!(
        text(audio::REQUEST_UUID),
        "07302fa7-ae8e-5815-b570-33d89f0cfeaf"
    );
    assert_eq!(
        text(audio::REQUEST_INTERFACE_KEY),
        "9dec172b-a004-5427-a4cc-39f18a58277d"
    );
    assert_eq!(
        text(audio::REPLY_UUID),
        "55183b6f-9e82-5a18-bfde-ed5ae24f6c1c"
    );
    assert_eq!(
        text(audio::REPLY_INTERFACE_KEY),
        "db006bf0-acd2-5747-8415-366ba32075fe"
    );
}

#[test]
fn broker_request_vectors() {
    let own_agent = InstanceId::new(broker::AGENT_UUID, 503, broker::AGENT_INTERFACE_KEY);
    let cases = [
        ("call-broker-announce", BrokerRequest::Announce(own_agent)),
        (
            "call-broker-lookupservice",
            BrokerRequest::LookupService {
                instance: keypanel_instance(),
                caller_id: 503,
            },
        ),
        (
            "call-broker-registerservice",
            BrokerRequest::RegisterService {
                instance: keypanel_instance(),
                home_agent_id: 503,
            },
        ),
        (
            "call-broker-unregisterservice",
            BrokerRequest::UnregisterService {
                instance: keypanel_instance(),
                home_agent_id: 503,
            },
        ),
    ];
    for (case, request) in cases {
        assert_call(case, BROKER_STUB, request.encode());
        let (stub_id, method_id, args) = call_parts(case);
        assert_eq!(stub_id, BROKER_STUB, "{case}");
        assert_eq!(
            BrokerRequest::decode(method_id, &args),
            Ok(request),
            "{case}"
        );
    }
    assert_eq!(
        BrokerRequest::decode(4, &[]),
        Err(DeliveryError::UnknownMethod(4))
    );
}

#[test]
fn agent_call_vectors() {
    let registered = AgentCall::ServiceUpdate(Some(vec![Some(ServiceUpdate {
        action: ServiceAction::Registered,
        reason: ProxyError::NormalOperation,
        instance: Some(keypanel_instance()),
        home_agent_id: 400,
    })]));
    let not_registered = AgentCall::ServiceUpdate(Some(vec![Some(ServiceUpdate {
        action: ServiceAction::NotRegistered,
        reason: ProxyError::ServiceNotAvailable,
        instance: Some(keypanel_instance()),
        home_agent_id: 0,
    })]));
    let agents = AgentCall::AgentUpdate(Some(vec![
        Some(AgentUpdate {
            agent_id: 400,
            agent_epoch: 2,
        }),
        Some(AgentUpdate {
            agent_id: 103,
            agent_epoch: 1,
        }),
    ]));
    let cases = [
        ("call-agent-serviceupdate", registered),
        ("call-agent-serviceupdate-notregistered", not_registered),
        ("call-agent-agentupdate", agents),
    ];
    for (case, call) in cases {
        assert_call(case, AGENT_STUB, call.encode());
        let (stub_id, method_id, args) = call_parts(case);
        assert_eq!(stub_id, AGENT_STUB, "{case}");
        assert_eq!(AgentCall::decode(method_id, &args), Ok(call), "{case}");
    }
    // The Java agent rejects every id but 0 and 2.
    assert_eq!(
        AgentCall::decode(1, &[]),
        Err(DeliveryError::UnknownMethod(1))
    );
    // Null arrays and null elements are part of the layout.
    let nulls = AgentCall::AgentUpdate(Some(vec![None]));
    let (method_id, args) = nulls.encode().unwrap();
    assert_eq!(args, [0x00, 0, 0, 0, 1, 0xFF]);
    assert_eq!(AgentCall::decode(method_id, &args), Ok(nulls));
    assert_eq!(
        AgentCall::decode(2, &[0xFF]),
        Ok(AgentCall::ServiceUpdate(None))
    );
}

#[test]
fn keypanel_request_vectors() {
    let input = [
        keypanel::attribute::KEY,
        keypanel::attribute::ENCODER,
        keypanel::attribute::GESTURE,
    ];
    assert_eq!(input, [1, 2, 13]);
    assert_eq!(keypanel::attribute::INPUT, input);
    let cases = [
        (
            "call-keypanel-setnotification-all",
            KeyPanelRequest::SetNotification(Attributes::All),
        ),
        (
            "call-keypanel-setnotification-one",
            KeyPanelRequest::SetNotification(Attributes::One(keypanel::attribute::KEY)),
        ),
        (
            "call-keypanel-setnotification-array",
            KeyPanelRequest::SetNotification(Attributes::List(&input)),
        ),
        (
            "call-keypanel-clearnotification-array",
            KeyPanelRequest::ClearNotification(Attributes::List(&input)),
        ),
        (
            "call-keypanel-clearnotification-all",
            KeyPanelRequest::ClearNotification(Attributes::All),
        ),
        (
            "call-keypanel-setrecognizerlanguage",
            KeyPanelRequest::SetRecognizerLanguage {
                keyboard_id: 1,
                language: Some("de_DE"),
            },
        ),
    ];
    for (case, request) in cases {
        assert_call(case, KEYPANEL_STUB, request.encode());
    }
    // Method ids as the vectors carry them.
    assert_eq!(call_parts("call-keypanel-setnotification-all").1, 11);
    assert_eq!(call_parts("call-keypanel-setnotification-array").1, 12);
    assert_eq!(call_parts("call-keypanel-setnotification-one").1, 13);
    assert_eq!(call_parts("call-keypanel-clearnotification-all").1, 1);
    assert_eq!(call_parts("call-keypanel-clearnotification-array").1, 2);
    assert_eq!(call_parts("call-keypanel-setrecognizerlanguage").1, 14);
}

#[test]
fn keypanel_requests_without_a_vector_follow_the_specification_bytes() {
    // Specification 5.1.3, the HMI's start sequence: request 9
    // setGenericSetting(13, 109, 255) has the payload 0000000D 0000006D
    // 000000FF.
    let (method_id, args) = KeyPanelRequest::SetGenericSetting {
        keyboard_id: keypanel::keyboard::TOUCHSCREEN_FRONT,
        key: keypanel::generic_setting::TOUCHSCREEN_FEATURES_ACTIVE,
        value: 255,
    }
    .encode()
    .unwrap();
    assert_eq!(method_id, 9);
    assert_eq!(args, [0, 0, 0, 0x0D, 0, 0, 0, 0x6D, 0, 0, 0, 0xFF]);
    // All eight gesture feature bits together are that 255.
    let all = keypanel::gesture_feature::DRAG
        | keypanel::gesture_feature::FLICK
        | keypanel::gesture_feature::ROTATE
        | keypanel::gesture_feature::PRESS2
        | keypanel::gesture_feature::DRAG2
        | keypanel::gesture_feature::FLICK2
        | keypanel::gesture_feature::ZOOM
        | keypanel::gesture_feature::RIGHTCLICK;
    assert_eq!(all, 255);

    let encode = |request: KeyPanelRequest<'_>| request.encode().unwrap();
    assert_eq!(
        encode(KeyPanelRequest::ClearNotification(Attributes::One(13))),
        (3, ints(&[13]))
    );
    assert_eq!(
        encode(KeyPanelRequest::RequestGenericSetting {
            keyboard_id: 13,
            key: 109
        }),
        (6, ints(&[13, 109]))
    );
    assert_eq!(
        encode(KeyPanelRequest::RequestLastKey { keyboard_id: 1 }),
        (7, ints(&[1]))
    );
    assert_eq!(
        encode(KeyPanelRequest::ResetDevice { keyboard_id: 1 }),
        (8, ints(&[1]))
    );
    assert_eq!(
        encode(KeyPanelRequest::SetIllumination {
            keyboard_id: 1,
            key_id: 78,
            illumination_mode: 1
        }),
        (10, ints(&[1, 78, 1]))
    );
    assert_eq!(
        encode(KeyPanelRequest::SetRecognizerMode {
            keyboard_id: 13,
            recognizer_mode: 12
        }),
        (15, ints(&[13, 12]))
    );
    assert_eq!(
        encode(KeyPanelRequest::SetTmDisplayState(true)),
        (16, vec![0xFF])
    );
    assert_eq!(
        encode(KeyPanelRequest::YySet {
            key: Some("k"),
            value: None
        }),
        (26, vec![0x00, 0x00, 0x00, 0x01, b'k', 0xFF])
    );
}

#[test]
fn display_request_vectors() {
    let contexts = [DisplayContext::new(17, &[16, 56])];
    let cases = [
        (
            "call-displaymanagement-declarecontexts",
            DisplayRequest::DeclareContexts(&contexts),
        ),
        (
            "call-displaymanagement-switchcontext",
            DisplayRequest::SwitchContext {
                context_id: 17,
                display_id: 0,
                session_id: 1,
            },
        ),
        (
            "call-displaymanagement-setopacity",
            DisplayRequest::SetOpacity {
                cid: display::displayable::MIRRORLINK,
                display_id: display::display_id::PRIMARY_DEFAULT,
                opacity: 255,
            },
        ),
        (
            "call-displaymanagement-setposition",
            DisplayRequest::SetPosition {
                cid: 56,
                display_id: 0,
                x: 0,
                y: 0,
            },
        ),
        (
            "call-displaymanagement-getextents",
            DisplayRequest::GetExtents { cid: 56 },
        ),
        (
            "call-displaymanagement-lockdisplay",
            DisplayRequest::LockDisplay { display_id: 0 },
        ),
        (
            "call-displaymanagement-unlockdisplay",
            DisplayRequest::UnlockDisplay { display_id: 0 },
        ),
        (
            "call-displaymanagement-setnotification-array",
            DisplayRequest::SetNotification(Attributes::List(&[1])),
        ),
    ];
    for (case, request) in cases {
        assert_call(case, DISPLAY_STUB, request.encode());
    }
    assert_eq!(call_parts("call-displaymanagement-declarecontexts").1, 3);
    assert_eq!(call_parts("call-displaymanagement-getextents").1, 10);
    assert_eq!(call_parts("call-displaymanagement-lockdisplay").1, 12);
    assert_eq!(
        call_parts("call-displaymanagement-setnotification-array").1,
        19
    );
    assert_eq!(call_parts("call-displaymanagement-setopacity").1, 21);
    assert_eq!(call_parts("call-displaymanagement-setposition").1, 22);
    assert_eq!(call_parts("call-displaymanagement-switchcontext").1, 24);
    assert_eq!(call_parts("call-displaymanagement-unlockdisplay").1, 27);
    assert_eq!(display::displayable::HMI, 16);
    assert_eq!(display::displayable::MIRRORLINK, 56);
}

#[test]
#[allow(clippy::too_many_lines)] // one table row per request of the interface
fn display_requests_without_a_vector_follow_the_specification_table() {
    // Worked example 2 of specification 5.2.3: switchContext(17, 0,
    // 0x4D314141).
    let (method_id, args) = DisplayRequest::SwitchContext {
        context_id: 17,
        display_id: 0,
        session_id: 0x4D31_4141,
    }
    .encode()
    .unwrap();
    assert_eq!(method_id, 24);
    assert_eq!(args, [0, 0, 0, 0x11, 0, 0, 0, 0, 0x4D, 0x31, 0x41, 0x41]);

    let encode = |request: DisplayRequest<'_>| request.encode().unwrap();
    let simple = [
        (
            DisplayRequest::ClearNotification(Attributes::All),
            0,
            vec![],
        ),
        (
            DisplayRequest::ClearNotification(Attributes::One(1)),
            2,
            ints(&[1]),
        ),
        (
            DisplayRequest::FadeToOpacity {
                cid: 1,
                display_id: 2,
                opacity: 3,
                fading_time: 4,
            },
            4,
            ints(&[1, 2, 3, 4]),
        ),
        (DisplayRequest::GetBrightness { cid: 1 }, 5, ints(&[1])),
        (DisplayRequest::GetColor { cid: 1 }, 6, ints(&[1])),
        (DisplayRequest::GetContrast { cid: 1 }, 7, ints(&[1])),
        (
            DisplayRequest::GetDisplayBrightness { display_id: 1 },
            8,
            ints(&[1]),
        ),
        (
            DisplayRequest::GetDisplayPower { display_id: 1 },
            9,
            ints(&[1]),
        ),
        (DisplayRequest::GetTint { cid: 1 }, 11, ints(&[1])),
        (
            DisplayRequest::SetBrightness { cid: 1, value: 2 },
            13,
            ints(&[1, 2]),
        ),
        (
            DisplayRequest::SetColor { cid: 1, value: 2 },
            14,
            ints(&[1, 2]),
        ),
        (
            DisplayRequest::SetContrast { cid: 1, value: 2 },
            15,
            ints(&[1, 2]),
        ),
        (
            DisplayRequest::SetDisplayBrightness {
                display_id: 1,
                percentage: 2,
            },
            16,
            ints(&[1, 2]),
        ),
        (
            DisplayRequest::SetFramedropMode {
                cid: 1,
                display_id: 2,
                max_fps: 3,
            },
            17,
            ints(&[1, 2, 3]),
        ),
        (DisplayRequest::SetNotification(Attributes::All), 18, vec![]),
        (
            DisplayRequest::SetNotification(Attributes::One(1)),
            20,
            ints(&[1]),
        ),
        (
            DisplayRequest::SetTint { cid: 1, value: 2 },
            23,
            ints(&[1, 2]),
        ),
        (
            DisplayRequest::SwitchDisplayPower {
                display_id: 0,
                state: 1,
            },
            25,
            ints(&[0, 1]),
        ),
        (
            DisplayRequest::SetCropping {
                display_id: 1,
                cid: 2,
                cropping: display::Cropping {
                    src_x: 3,
                    src_y: 4,
                    src_width: 5,
                    src_height: 6,
                    tgt_x: 7,
                    tgt_y: 8,
                    tgt_width: 9,
                    tgt_height: 10,
                },
            },
            29,
            ints(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
        ),
    ];
    for (request, method_id, args) in simple {
        assert_eq!(encode(request), (method_id, args), "{request:?}");
    }
    assert_eq!(
        encode(DisplayRequest::TakeScreenshot {
            display_id: 0,
            file_name: Some("a")
        }),
        (26, vec![0, 0, 0, 0, 0x00, 0x00, 0x00, 0x01, b'a'])
    );
    assert_eq!(
        encode(DisplayRequest::YySet {
            key: None,
            value: None
        }),
        (28, vec![0xFF, 0xFF])
    );
}

#[test]
fn the_high_eu_declaration_lists_fifteen_contexts_then_the_own_one() {
    let own = [DisplayContext::new(
        display::FREE_CONTEXT_ON_HIGH_EU,
        &[display::displayable::MIRRORLINK],
    )];
    let all = display::declaration_with_hmi(&own);
    assert_eq!(all.len(), 16);
    let ids: Vec<i32> = all.iter().map(|context| context.id).collect();
    assert_eq!(ids, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 18, 19, 20, 21, 22, 17]);
    assert_eq!(all[4], DisplayContext::new(4, &[16, 52, 19]));
    assert_eq!(all[14], DisplayContext::new(22, &[16, 23, 39]));
    // Every HMI context holds the HMI's own window first.
    assert!(all[..15]
        .iter()
        .all(|context| context.displayables.as_ref().unwrap()[0] == display::displayable::HMI));
    // Under 400 bytes, as the frame bound's reasoning assumes.
    let (_, args) = DisplayRequest::DeclareContexts(&all).encode().unwrap();
    assert!(args.len() < 400, "{}", args.len());
}

#[test]
fn audio_request_vectors() {
    let connection = audio::connection::MIRRORLINK;
    let terminal = audio::terminal::FRONT_DRIVER;
    assert_eq!((connection, terminal), (240, 1));
    let cases = [
        (
            "call-audiomanagement-requestconnection",
            AudioRequest::RequestConnection {
                connection,
                terminal,
                group: audio::group::SINGLE_USER_DEFAULT,
            },
        ),
        (
            "call-audiomanagement-setvolumelock",
            AudioRequest::SetVolumelock {
                connection,
                terminal,
                active: true,
            },
        ),
        (
            "call-audiomanagement-fadetoconnection",
            AudioRequest::FadeToConnection {
                connection,
                terminal,
            },
        ),
        (
            "call-audiomanagement-releaseconnection",
            AudioRequest::ReleaseConnection {
                connection,
                terminal,
            },
        ),
        (
            "call-audiomanagement-setnotification-all",
            AudioRequest::SetNotification(Attributes::All),
        ),
    ];
    for (case, request) in cases {
        assert_call(case, AUDIO_STUB, request.encode());
    }
    assert_eq!(call_parts("call-audiomanagement-fadetoconnection").1, 5);
    assert_eq!(call_parts("call-audiomanagement-releaseconnection").1, 11);
    assert_eq!(call_parts("call-audiomanagement-requestconnection").1, 12);
    assert_eq!(call_parts("call-audiomanagement-setnotification-all").1, 14);
    assert_eq!(call_parts("call-audiomanagement-setvolumelock").1, 17);
}

#[test]
fn audio_requests_without_a_vector_follow_the_specification_bytes() {
    // The byte examples of specification 5.3.2.
    let encode = |request: AudioRequest<'_>| request.encode().unwrap();
    assert_eq!(
        encode(AudioRequest::SetVolumelock {
            connection: 240,
            terminal: 1,
            active: false
        }),
        (0x11, vec![0, 0, 0, 0xF0, 0, 0, 0, 1, 0x00])
    );
    assert_eq!(
        encode(AudioRequest::ReleaseConnection {
            connection: 241,
            terminal: 1
        }),
        (0x0B, vec![0, 0, 0, 0xF1, 0, 0, 0, 1])
    );
    assert_eq!(
        encode(AudioRequest::SetNotification(Attributes::List(&[1, 2, 3]))),
        (
            0x0F,
            vec![0x00, 0, 0, 0, 3, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3]
        )
    );
    assert_eq!(
        [
            audio::attribute::AM_AVAILABLE,
            audio::attribute::ACTIVE_CONNECTION,
            audio::attribute::ACTIVE_ENTERTAINMENT_CONNECTION
        ],
        [1, 2, 3]
    );
    assert_eq!(
        encode(AudioRequest::SetNotification(Attributes::One(1))),
        (16, ints(&[1]))
    );
    assert_eq!(
        encode(AudioRequest::ClearNotification(Attributes::All)),
        (1, vec![])
    );
    assert_eq!(
        encode(AudioRequest::ClearNotification(Attributes::List(&[2]))),
        (2, vec![0x00, 0, 0, 0, 1, 0, 0, 0, 2])
    );
    assert_eq!(
        encode(AudioRequest::ClearNotification(Attributes::One(3))),
        (3, ints(&[3]))
    );
    assert_eq!(
        encode(AudioRequest::GetActiveConnection { terminal: 1 }),
        (7, ints(&[1]))
    );
    assert_eq!(
        encode(AudioRequest::GetActiveEntertainmentConnection { terminal: 1 }),
        (8, ints(&[1]))
    );
    assert_eq!(
        encode(AudioRequest::GetVolumelock {
            connection: 240,
            terminal: 1
        }),
        (9, ints(&[240, 1]))
    );
    assert_eq!(
        encode(AudioRequest::YySet {
            key: None,
            value: Some("")
        }),
        (24, vec![0xFF, 0x00, 0x00, 0x00, 0x00])
    );
}

#[test]
fn keypanel_note_vectors() {
    let decode = |case: &str, reply_stub: u16| {
        let (stub_id, method_id, args) = call_parts(case);
        assert_eq!(stub_id, reply_stub, "{case}");
        KeyPanelEvent::decode(method_id, &args).unwrap_or_else(|error| panic!("{case}: {error}"))
    };
    assert_eq!(
        decode("note-keypanel-updategesture", 0),
        KeyPanelEvent::Gesture {
            keyboard_id: keypanel::keyboard::TOUCHSCREEN_FRONT,
            gesture_id: keypanel::gesture::PRESS,
            x: 400,
            y: 240,
            par1: 5,
            par2: 6,
            par3: 7,
            validity: Validity(1),
        }
    );
    assert_eq!(
        decode("note-keypanel-updategesture-release", 0),
        KeyPanelEvent::Gesture {
            keyboard_id: 13,
            gesture_id: keypanel::gesture::RELEASE,
            x: 400,
            y: 240,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: Validity(1),
        }
    );
    let confirm = decode("note-keypanel-updategesture-confirm", 0);
    assert_eq!(
        confirm,
        KeyPanelEvent::Gesture {
            keyboard_id: 13,
            gesture_id: keypanel::gesture::UNKNOWN,
            x: 0,
            y: 0,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: Validity(0x81),
        }
    );
    if let KeyPanelEvent::Gesture { validity, .. } = confirm {
        assert!(validity.is_confirmation());
        assert!(validity.is_valid());
    }
    assert_eq!(
        decode("note-keypanel-updatekey", 0),
        KeyPanelEvent::Key {
            keyboard_id: keypanel::keyboard::FCC,
            key_id: keypanel::key::MENU,
            state: keypanel::key_state::PRESSED,
            validity: Validity(1),
        }
    );
    assert_eq!(
        decode("note-keypanel-updateencoder", 0),
        KeyPanelEvent::Encoder {
            keyboard_id: 1,
            key_id: keypanel::key::DDS,
            increment: -3,
            validity: Validity(1),
        }
    );
    assert_eq!(
        decode("note-keypanel-asyncexception", 0),
        KeyPanelEvent::AsyncException(AsyncException {
            error_code: 4,
            error_msg: Some("bad request".to_owned()),
            request_type: 12,
        })
    );
    // The values the vectors carry for the constants.
    assert_eq!(keypanel::gesture::PRESS, 4);
    assert_eq!(keypanel::gesture::RELEASE, 3);
    assert_eq!(keypanel::key::MENU, 78);
    assert_eq!(keypanel::key::DDS, 16);
    assert_eq!(keypanel::key_state::PRESSED, 1);
    assert_eq!(call_parts("note-keypanel-updategesture").1, 20);
    assert_eq!(call_parts("note-keypanel-updatekey").1, 21);
    assert_eq!(call_parts("note-keypanel-updateencoder").1, 19);
    assert_eq!(call_parts("note-keypanel-asyncexception").1, 0);
    // The helper the stand-in services use builds the same argument bytes.
    assert_eq!(
        call_parts("note-keypanel-updategesture").2,
        ints(&[13, 4, 400, 240, 5, 6, 7, 1])
    );
    assert_eq!(
        call_parts("note-keypanel-updateencoder").2,
        ints(&[1, 16, -3, 1])
    );
}

#[test]
fn keypanel_replies_without_a_vector_decode_by_the_specification_table() {
    let decode = |method_id: u16, args: &[u8]| KeyPanelEvent::decode(method_id, args);
    assert_eq!(
        decode(4, &ints(&[13, 109, 255])),
        Ok(KeyPanelEvent::GenericSettingResponse {
            keyboard_id: 13,
            key: 109,
            value: 255
        })
    );
    assert_eq!(
        decode(5, &ints(&[1, 78, 0])),
        Ok(KeyPanelEvent::LastKey {
            keyboard_id: 1,
            key_id: 78,
            state: 0
        })
    );
    let mut text = ints(&[13]);
    text.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, b'a']);
    text.extend(ints(&[1]));
    assert_eq!(
        decode(17, &text),
        Ok(KeyPanelEvent::CharacterEvent {
            keyboard_id: 13,
            recognized_characters: Some("a".to_owned()),
            validity: Validity(1)
        })
    );
    assert_eq!(
        decode(23, &text),
        Ok(KeyPanelEvent::RecognizerLanguage {
            keyboard_id: 13,
            language: Some("a".to_owned()),
            validity: Validity(1)
        })
    );
    assert_eq!(
        decode(18, &ints(&[1, 1])),
        Ok(KeyPanelEvent::DisplayTurnMechStatus {
            status: 1,
            validity: Validity(1)
        })
    );
    // Payload sizes the specification states: proximity 12, key 16.
    assert_eq!(
        decode(22, &ints(&[13, 5, 0x81])),
        Ok(KeyPanelEvent::Proximity {
            keyboard_id: 13,
            distance: 5,
            validity: Validity(0x81)
        })
    );
    assert_eq!(
        decode(24, &ints(&[13, 12, 1])),
        Ok(KeyPanelEvent::RecognizerMode {
            keyboard_id: 13,
            recognizer_mode: 12,
            validity: Validity(1)
        })
    );
    assert_eq!(
        decode(25, &[0xFF, 0xFF]),
        Ok(KeyPanelEvent::YyIndication {
            key: None,
            value: None
        })
    );
}

#[test]
fn keypanel_reply_decoder_rejects_what_the_vendor_decoder_rejects() {
    // Request ids 1 to 3, 6 to 16, and everything above 25.
    for method_id in (1..=3).chain(6..=16).chain(26..=40) {
        assert_eq!(
            KeyPanelEvent::decode(method_id, &[]),
            Err(DeliveryError::UnknownMethod(method_id)),
            "method {method_id}"
        );
    }
    // A gesture is 32 bytes: every shorter form is malformed, and so is a
    // longer one (the layout would not be the one of this unit).
    let gesture = ints(&[13, 4, 400, 240, 5, 6, 7, 1]);
    assert_eq!(gesture.len(), 32);
    for cut in 0..gesture.len() {
        assert!(matches!(
            KeyPanelEvent::decode(20, &gesture[..cut]),
            Err(DeliveryError::Malformed(WireError::Truncated { .. }))
        ));
    }
    let mut long = gesture.clone();
    long.extend_from_slice(&[0, 0, 0, 0]);
    assert_eq!(
        KeyPanelEvent::decode(20, &long),
        Err(DeliveryError::Malformed(WireError::TrailingBytes {
            offset: 32,
            remaining: 4
        }))
    );
}

#[test]
fn display_note_vectors() {
    let decode = |case: &str| {
        let (stub_id, method_id, args) = call_parts(case);
        assert_eq!(stub_id, 1, "{case}");
        DisplayEvent::decode(method_id, &args).unwrap_or_else(|error| panic!("{case}: {error}"))
    };
    assert_eq!(
        decode("note-displaymanagement-activecontext"),
        DisplayEvent::ActiveContext {
            context_id: 17,
            display_id: 0,
            session_id: 1
        }
    );
    assert_eq!(
        decode("note-displaymanagement-getextents"),
        DisplayEvent::Extents {
            cid: 56,
            width: 800,
            height: 480
        }
    );
    assert_eq!(
        decode("note-displaymanagement-lockdisplayresult"),
        DisplayEvent::LockDisplayResult(display::result_code::OK)
    );
    assert_eq!(
        decode("note-displaymanagement-unlockdisplayresult"),
        DisplayEvent::UnlockDisplayResult(0)
    );
    assert_eq!(call_parts("note-displaymanagement-activecontext").1, 30);
    assert_eq!(call_parts("note-displaymanagement-getextents").1, 39);
    assert_eq!(call_parts("note-displaymanagement-lockdisplayresult").1, 41);
    assert_eq!(
        call_parts("note-displaymanagement-unlockdisplayresult").1,
        43
    );
}

#[test]
fn display_replies_without_a_vector_decode_by_the_specification_table() {
    let decode = |method_id: u16, args: &[u8]| DisplayEvent::decode(method_id, args);
    let mut exception = ints(&[2]);
    exception.push(0xFF);
    exception.extend(ints(&[display::request_type::SWITCH_CONTEXT]));
    assert_eq!(
        decode(31, &exception),
        Ok(DisplayEvent::AsyncException(AsyncException {
            error_code: 2,
            error_msg: None,
            request_type: 1001
        }))
    );
    let pairs: [(u16, DisplayEvent); 8] = [
        (
            32,
            DisplayEvent::FadeComplete {
                cid: 1,
                display_id: 2,
            },
        ),
        (
            33,
            DisplayEvent::FadeStarted {
                cid: 1,
                display_id: 2,
            },
        ),
        (
            34,
            DisplayEvent::Brightness {
                cid: 1,
                brightness: 2,
            },
        ),
        (35, DisplayEvent::Color { cid: 1, color: 2 }),
        (
            36,
            DisplayEvent::Contrast {
                cid: 1,
                contrast: 2,
            },
        ),
        (
            37,
            DisplayEvent::DisplayBrightness {
                display_id: 1,
                percentage: 2,
            },
        ),
        (
            38,
            DisplayEvent::DisplayPower {
                display_id: 1,
                state: 2,
            },
        ),
        (40, DisplayEvent::Tint { cid: 1, tint: 2 }),
    ];
    for (method_id, event) in pairs {
        assert_eq!(decode(method_id, &ints(&[1, 2])), Ok(event));
    }
    assert_eq!(
        decode(42, &ints(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0])),
        Ok(DisplayEvent::SetCroppingResult {
            display_id: 1,
            cid: 2,
            cropping: display::Cropping {
                src_x: 3,
                src_y: 4,
                src_width: 5,
                src_height: 6,
                tgt_x: 7,
                tgt_y: 8,
                tgt_width: 9,
                tgt_height: 10,
            },
            result: 0
        })
    );
    assert_eq!(
        decode(44, &[0xFF, 0x00, 0x00, 0x00, 0x00]),
        Ok(DisplayEvent::YyIndication {
            key: None,
            value: Some(String::new())
        })
    );
    // Requests 0 to 29 and everything above 44 are not replies.
    for method_id in (0..=29).chain(45..=60) {
        assert_eq!(
            decode(method_id, &[]),
            Err(DeliveryError::UnknownMethod(method_id))
        );
    }
}

#[test]
fn audio_note_vectors() {
    let decode = |case: &str| {
        let (stub_id, method_id, args) = call_parts(case);
        assert_eq!(stub_id, 2, "{case}");
        AudioEvent::decode(method_id, &args).unwrap_or_else(|error| panic!("{case}: {error}"))
    };
    let available = decode("note-audiomanagement-updateamavailable");
    assert_eq!(
        available,
        AudioEvent::AmAvailable {
            available: audio::am_available::AVAILABLE,
            sink: 1,
            validity: Validity(0x81)
        }
    );
    assert_eq!(audio::am_available::AVAILABLE, 3);
    assert_eq!(
        decode("note-audiomanagement-startconnection"),
        AudioEvent::StartConnection {
            connection: 240,
            terminal: 1
        }
    );
    assert_eq!(
        decode("note-audiomanagement-fadedin"),
        AudioEvent::FadedIn {
            connection: 240,
            terminal: 1
        }
    );
    assert_eq!(
        decode("note-audiomanagement-errorconnection"),
        AudioEvent::ErrorConnection {
            connection: 240,
            terminal: 1,
            error_code: audio::connection_error::INVALID_SRC_SNK_ID
        }
    );
    assert_eq!(audio::connection_error::INVALID_SRC_SNK_ID, 5);
    assert_eq!(
        decode("note-audiomanagement-stopconnection"),
        AudioEvent::StopConnection {
            connection: 240,
            terminal: 1
        }
    );
    assert_eq!(call_parts("note-audiomanagement-errorconnection").1, 4);
    assert_eq!(call_parts("note-audiomanagement-fadedin").1, 6);
    assert_eq!(call_parts("note-audiomanagement-startconnection").1, 18);
    assert_eq!(call_parts("note-audiomanagement-stopconnection").1, 19);
    assert_eq!(call_parts("note-audiomanagement-updateamavailable").1, 20);
}

#[test]
fn audio_replies_without_a_vector_decode_by_the_specification_table() {
    let decode = |method_id: u16, args: &[u8]| AudioEvent::decode(method_id, args);
    assert_eq!(
        decode(10, &ints(&[240, 1])),
        Ok(AudioEvent::PauseConnection {
            connection: 240,
            terminal: 1
        })
    );
    let mut lock = ints(&[240, 1]);
    lock.push(0xFF);
    assert_eq!(
        decode(13, &lock),
        Ok(AudioEvent::ResponseVolumelock {
            connection: 240,
            terminal: 1,
            active: true
        })
    );
    assert_eq!(
        decode(21, &ints(&[240, 1, 1])),
        Ok(AudioEvent::ActiveConnection {
            connection: 240,
            terminal: 1,
            validity: Validity(1)
        })
    );
    assert_eq!(
        decode(22, &ints(&[20, 1, 0x81])),
        Ok(AudioEvent::ActiveEntertainmentConnection {
            connection: 20,
            terminal: 1,
            validity: Validity(0x81)
        })
    );
    let mut exception = ints(&[1]);
    exception.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, b'x']);
    exception.extend(ints(&[audio::request_type::REQUEST_CONNECTION]));
    assert_eq!(
        decode(0, &exception),
        Ok(AudioEvent::AsyncException(AsyncException {
            error_code: 1,
            error_msg: Some("x".to_owned()),
            request_type: 1004
        }))
    );
    assert_eq!(
        decode(23, &[0xFF, 0xFF]),
        Ok(AudioEvent::YyIndication {
            key: None,
            value: None
        })
    );
    // Request ids and everything above 23 are not replies.
    for method_id in [1, 2, 3, 5, 7, 8, 9, 11, 12, 14, 15, 16, 17, 24, 25, 100] {
        assert_eq!(
            decode(method_id, &[]),
            Err(DeliveryError::UnknownMethod(method_id))
        );
    }
}
