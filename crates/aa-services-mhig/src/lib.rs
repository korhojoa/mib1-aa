//! The first-gen MIB High unit's own services, as the receiver needs them.
//!
//! On this unit the touchscreen, the hard keys and the rotary knob do not
//! reach a process through its window. They are notifications of the unit's
//! key-panel service, and what is on the screen is decided by its
//! display-management service; both are spoken to over the unit's
//! inter-process protocol (`eso-comm`). This crate holds
//!
//! * [`KeyPanelMapper`]: key-panel events to Android Auto input events
//!   (pointer down, moves and up for the touchscreen; the mapped keys; the
//!   menu knob as a rotary), and
//! * [`UnitServices`]: the connections. It looks the key panel up at the
//!   unit's broker, attaches beside the unit's own HMI, subscribes, and pushes
//!   every mapped event into the receiver's input queue from the link's
//!   reader thread (so input is event driven end to end). [`UnitServices::show`]
//!   declares a display context that holds the receiver's window and switches
//!   to it; [`UnitServices::hide`] switches back to the context the HMI had.
//!
//! This crate has not controlled a unit. The protocol layer has tests with
//! byte sequences from the unit's own Java implementation, and the mapping
//! below has host tests. It is not known what the services do with a second
//! client: if the key panel notifies it, what range the touch coordinates
//! have, and if the HMI changes the display context back at its next view
//! change. The log shows each of these. See `docs/MHIG-COMM-PROTOCOL.md`
//! section 8.

use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aa_session::input::key as aa_key;
use aa_session::{InputEvent, InputSender, TouchTracker};
use eso_comm::agent::LocalAgent;
use eso_comm::broker::{BrokerClient, InstanceId};
use eso_comm::config;
use eso_comm::display::{
    self, DisplayContext, DisplayEvent, DisplayManagement, DisplayManagementInterface,
};
use eso_comm::dsi::DsiInterface;
use eso_comm::keypanel::{
    self, gesture, key, key_state, KeyPanel, KeyPanelEvent, KeyPanelInterface,
};
use eso_comm::link::{Link, LinkOptions};
use eso_comm::transport::{Endpoint, Transport, ZeroRead};

pub mod audio;
pub mod feed;

/// The width of the picture the receiver advertises to the phone, in pixels.
pub const PICTURE_WIDTH: i32 = 800;
/// The height of the picture the receiver advertises to the phone.
pub const PICTURE_HEIGHT: i32 = 480;

/// How key-panel events become Android Auto input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputMapping {
    /// The keyboard id of the touchscreen whose gestures are used.
    pub touch_keyboard: i32,
    /// The x value the key panel reports at the right edge of the screen,
    /// plus one. The range is NOT known from the firmware; 800 assumes panel
    /// pixels. The first gestures logged on a unit show the real range.
    pub touch_width: i32,
    /// The y value at the bottom edge, plus one (480 assumes panel pixels).
    pub touch_height: i32,
    /// Unit key id to Android key code. A key that is not listed is left to
    /// the unit.
    pub keys: Vec<(i32, u32)>,
    /// The unit key id of the knob whose turns become rotary steps.
    pub rotary_key: i32,
    /// Unit key ids that give the screen back to the unit's HMI while the
    /// phone stays connected: the keys with which the HMI changes its view.
    /// They are not sent to the phone and never held back from the HMI.
    pub leave_keys: Vec<i32>,
}

impl Default for InputMapping {
    /// Touch in panel pixels, and the keys whose meaning inside Android Auto
    /// is not in doubt: the menu knob (turn and push), back, and the track
    /// keys. The keys that make the HMI change its view (media, phone,
    /// navigation, traffic, car, setup, radio, menu) are not forwarded: the
    /// HMI acts on them, and each gives the screen back to it.
    fn default() -> Self {
        InputMapping {
            touch_keyboard: keypanel::keyboard::TOUCHSCREEN_FRONT,
            touch_width: PICTURE_WIDTH,
            touch_height: PICTURE_HEIGHT,
            keys: vec![
                (key::DDS, aa_key::DPAD_CENTER),
                (key::BACK, aa_key::BACK),
                (key::PREV, aa_key::MEDIA_PREVIOUS),
                (key::NEXT, aa_key::MEDIA_NEXT),
            ],
            rotary_key: key::DDS,
            leave_keys: vec![
                key::MED,
                key::TEL,
                key::NAV,
                key::TRAFFIC,
                key::CAR,
                key::SET,
                key::TUN,
                key::MENU,
            ],
        }
    }
}

/// Turns key-panel events into Android Auto input events.
pub struct KeyPanelMapper {
    mapping: InputMapping,
    touch: TouchTracker,
    /// Gestures seen that the mapping has no use for, by gesture id (for the
    /// log: two-finger gestures are reported by the unit already interpreted,
    /// and their parameters are not understood yet).
    unused_gestures: u64,
}

impl KeyPanelMapper {
    /// A mapper with no pointer down.
    #[must_use]
    pub fn new(mapping: InputMapping) -> Self {
        KeyPanelMapper {
            mapping,
            touch: TouchTracker::new(),
            unused_gestures: 0,
        }
    }

    /// How many gestures arrived that were not turned into input.
    #[must_use]
    pub fn unused_gestures(&self) -> u64 {
        self.unused_gestures
    }

    /// A panel coordinate as a picture coordinate, clamped to the picture.
    fn scale(value: i32, range: i32, picture: i32) -> u32 {
        let range = i64::from(range.max(1));
        let scaled = i64::from(value) * i64::from(picture) / range;
        u32::try_from(scaled.clamp(0, i64::from(picture - 1))).unwrap_or(0)
    }

    /// The Android Auto input events for one key-panel event (none for an
    /// event that is not input, not valid, or only the answer to the
    /// subscription).
    pub fn map(&mut self, event: &KeyPanelEvent) -> Vec<InputEvent> {
        match *event {
            KeyPanelEvent::Gesture {
                keyboard_id,
                gesture_id,
                x,
                y,
                validity,
                ..
            } if keyboard_id == self.mapping.touch_keyboard
                && validity.is_valid()
                && !validity.is_confirmation() =>
            {
                let x = Self::scale(x, self.mapping.touch_width, PICTURE_WIDTH);
                let y = Self::scale(y, self.mapping.touch_height, PICTURE_HEIGHT);
                self.gesture(gesture_id, x, y)
            }
            KeyPanelEvent::Key {
                key_id,
                state,
                validity,
                ..
            } if validity.is_valid() && !validity.is_confirmation() => {
                let pressed = match state {
                    key_state::PRESSED => true,
                    key_state::RELEASED => false,
                    // Long and double presses follow a press the phone has
                    // already been told about.
                    _ => return Vec::new(),
                };
                // A mode key: the HMI acts on it itself (it is never held
                // back) and changes its view, so the screen goes back to it.
                if self.mapping.leave_keys.contains(&key_id) {
                    return if pressed {
                        vec![InputEvent::HideProjection]
                    } else {
                        Vec::new()
                    };
                }
                self.mapping
                    .keys
                    .iter()
                    .find(|(unit_key, _)| *unit_key == key_id)
                    .map(|&(_, keycode)| InputEvent::Key { keycode, pressed })
                    .into_iter()
                    .collect()
            }
            KeyPanelEvent::Encoder {
                key_id,
                increment,
                validity,
                ..
            } if key_id == self.mapping.rotary_key
                && increment != 0
                && validity.is_valid()
                && !validity.is_confirmation() =>
            {
                vec![InputEvent::Rotary { delta: increment }]
            }
            _ => Vec::new(),
        }
    }

    /// One touchscreen gesture at picture position `x`, `y`. The phone does
    /// its own gesture recognition, so only what the finger did is passed on:
    /// press, drag and release.
    ///
    /// A tap needs care. On the second-generation unit, whose key panel is
    /// the same service, a tap on the car was always reported as a press
    /// followed by a tap and NO release (63 of 63 samples). So a
    /// tap while the pointer is down lifts it, like a release; a tap with no
    /// press before it is sent as a press and a release.
    fn gesture(&mut self, gesture_id: i32, x: u32, y: u32) -> Vec<InputEvent> {
        let down = !self.touch.active().is_empty();
        match gesture_id {
            gesture::DRAG if down => self.touch.moved(0, x, y).into_iter().collect(),
            // A press, or a drag with no press seen (the subscription began
            // with the finger already down): the pointer starts here.
            gesture::PRESS | gesture::DRAG => vec![self.touch.down(0, x, y)],
            gesture::RELEASE | gesture::TAP if down => {
                let mut events: Vec<InputEvent> = self.touch.moved(0, x, y).into_iter().collect();
                events.extend(self.touch.up(0));
                events
            }
            gesture::TAP => {
                let mut events = vec![self.touch.down(0, x, y)];
                events.extend(self.touch.up(0));
                events
            }
            _ => {
                self.unused_gestures += 1;
                Vec::new()
            }
        }
    }
}

/// How to reach the unit's services.
#[derive(Clone, Debug)]
pub struct UnitConfig {
    /// The agent identity this process uses. The default is the unit's spare
    /// "testclient" identity; whether the broker accepts it from a new
    /// process is not known from the firmware.
    pub agent_id: u16,
    /// The agent epoch (0 for a first start).
    pub agent_epoch: u16,
    /// Where the broker is.
    pub broker: Endpoint,
    /// The broker's agent id.
    pub broker_agent_id: u16,
    /// Endpoints of agents the built-in table does not know, by agent id.
    pub peers: Vec<(u16, Endpoint)>,
    /// How long a connect, a lookup or an attach may take.
    pub wait: Duration,
    /// How a read of 0 bytes on a `/dev/eso` file is treated (not known from
    /// the firmware; see `eso-comm`).
    pub zero_read: ZeroRead,
    /// Key-panel events to input.
    pub mapping: InputMapping,
    /// Attach to the key panel from this process and feed its events into
    /// the input queue. Set to false when the input comes from the HMI's
    /// feed instead ([`feed::HmiFeed`]); the display-context calls work
    /// either way.
    pub key_panel: bool,
    /// The display context to declare for the receiver's window. 17 is the
    /// id the HMI's own code uses for it on other unit variants and is free
    /// on this one.
    pub context_id: i32,
    /// The displayable id of the receiver's window (the one given to the
    /// screen output).
    pub displayable_id: i32,
    /// The HMI's own displayable, kept in the context so its pop-ups stay
    /// drawable. `None` shows the receiver's window alone.
    pub hmi_displayable_id: Option<i32>,
}

impl Default for UnitConfig {
    fn default() -> Self {
        UnitConfig {
            agent_id: config::SPARE_AGENT_TESTCLIENT,
            agent_epoch: config::INITIAL_EPOCH,
            broker: Endpoint::File(config::BROKER_PATH.into()),
            broker_agent_id: config::BROKER_AGENT_ID,
            peers: Vec::new(),
            wait: Duration::from_secs(5),
            zero_read: ZeroRead::EndOfStream,
            mapping: InputMapping::default(),
            key_panel: true,
            context_id: 17,
            displayable_id: 56,
            hmi_displayable_id: Some(16),
        }
    }
}

/// A step of [`UnitServices`] that failed, with what it was doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceError(String);

impl fmt::Display for ServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ServiceError {}

fn failed(what: &str, error: impl fmt::Display) -> ServiceError {
    ServiceError(format!("{what}: {error}"))
}

fn log(args: fmt::Arguments<'_>) {
    aa_session::diagnostic("unit", args);
}

/// The context id that means "none seen yet".
const NO_CONTEXT: i32 = i32::MIN;

/// The receiver's connections to the unit's services.
pub struct UnitServices {
    config: UnitConfig,
    agent: LocalAgent,
    broker_link: Link,
    broker: BrokerClient,
    // Kept so the subscription and its link stay alive (`None` when the
    // input comes from the HMI's feed).
    key_panel: Option<(KeyPanel, Link)>,
    display: Option<(DisplayManagement, Link)>,
    // The last active context that is not the receiver's own: where `hide`
    // returns to. Written by the display link's reader thread.
    hmi_context: Arc<AtomicI32>,
    shown: bool,
}

impl UnitServices {
    /// Connect to the broker and, unless [`UnitConfig::key_panel`] is off,
    /// find and attach the key panel, subscribe to keys, the rotary and
    /// touch, and from then on push every mapped event into `input`. Events
    /// that arrive while no projection runs are dropped by the sender.
    ///
    /// # Errors
    ///
    /// Returns a [`ServiceError`] naming the step that failed.
    pub fn connect(config: UnitConfig, input: InputSender) -> Result<Self, ServiceError> {
        let agent = LocalAgent::new(config.agent_id, config.agent_epoch);
        let broker_link = open_link(
            "broker",
            &config.broker,
            &agent,
            LinkOptions::to_broker(config.broker_agent_id),
            &config,
        )?;
        let broker = BrokerClient::start(&broker_link, None)
            .map_err(|e| failed("announcing to the broker", e))?;
        log(format_args!(
            "announced to the broker as agent {}",
            config.agent_id
        ));

        let key_panel = if config.key_panel {
            Some(attach_key_panel(
                &config,
                &agent,
                &broker_link,
                &broker,
                input,
            )?)
        } else {
            None
        };

        Ok(UnitServices {
            config,
            agent,
            broker_link,
            broker,
            key_panel,
            display: None,
            hmi_context: Arc::new(AtomicI32::new(NO_CONTEXT)),
            shown: false,
        })
    }

    /// Attach to display management (once) and return the client.
    fn display(&mut self) -> Result<&DisplayManagement, ServiceError> {
        if self.display.is_none() {
            let link = service_link(
                "display management",
                &DisplayManagementInterface::instance_id(display::INSTANCE),
                &self.config,
                &self.agent,
                &self.broker_link,
                &self.broker,
                self.key_panel.as_ref().map(|(_, link)| link),
            )?;
            let own = self.config.context_id;
            let hmi_context = Arc::clone(&self.hmi_context);
            let client = DisplayManagement::attach_with(&link, display::INSTANCE, move |event| {
                if let DisplayEvent::ActiveContext { context_id, .. } = event {
                    log(format_args!("display: active context is now {context_id}"));
                    if context_id != own {
                        hmi_context.store(context_id, Ordering::Release);
                    }
                }
            })
            .map_err(|e| failed("attaching to display management", e))?;
            self.display = Some((client, link));
        }
        match &self.display {
            Some((client, _)) => Ok(client),
            None => Err(ServiceError(String::from(
                "display management is not attached",
            ))),
        }
    }

    /// Bring the receiver's window to the front: declare a context that
    /// holds it (with the HMI's contexts repeated, so the declaration is
    /// right whether the service replaces its table or adds to it) and
    /// switch the main display to it.
    ///
    /// # Errors
    ///
    /// Returns a [`ServiceError`] naming the step that failed.
    pub fn show(&mut self) -> Result<(), ServiceError> {
        let mut displayables = Vec::new();
        displayables.extend(self.config.hmi_displayable_id);
        displayables.push(self.config.displayable_id);
        let context = DisplayContext::new(self.config.context_id, &displayables);
        let context_id = self.config.context_id;
        let display = self.display()?;
        display
            .declare_contexts(&display::declaration_with_hmi(&[context]))
            .map_err(|e| failed("declaring the display context", e))?;
        // Display 0 and session 0 are what the HMI itself always passes.
        display
            .switch_context(context_id, 0, 0)
            .map_err(|e| failed("switching the display context", e))?;
        log(format_args!(
            "display: declared context {context_id} with displayables {displayables:?} and asked for it"
        ));
        self.shown = true;
        Ok(())
    }

    /// Give the screen back: switch to the context the HMI last had (context
    /// 0 if none was seen).
    ///
    /// # Errors
    ///
    /// Returns a [`ServiceError`] if the request cannot be sent.
    pub fn hide(&mut self) -> Result<(), ServiceError> {
        if !self.shown {
            return Ok(());
        }
        let seen = self.hmi_context.load(Ordering::Acquire);
        let back = if seen == NO_CONTEXT { 0 } else { seen };
        self.display()?
            .switch_context(back, 0, 0)
            .map_err(|e| failed("switching the display context back", e))?;
        log(format_args!("display: asked for context {back} again"));
        self.shown = false;
        Ok(())
    }
}

impl Drop for UnitServices {
    fn drop(&mut self) {
        if let Err(e) = self.hide() {
            log(format_args!("{e}"));
        }
    }
}

/// Find and attach the key panel beside the HMI, subscribe, and push every
/// mapped event into `input` from the link's reader thread.
fn attach_key_panel(
    config: &UnitConfig,
    agent: &LocalAgent,
    broker_link: &Link,
    broker: &BrokerClient,
    input: InputSender,
) -> Result<(KeyPanel, Link), ServiceError> {
    let link = service_link(
        "key panel",
        &KeyPanelInterface::instance_id(keypanel::INSTANCE),
        config,
        agent,
        broker_link,
        broker,
        None,
    )?;
    let mut mapper = KeyPanelMapper::new(config.mapping.clone());
    let mut logged = 0u32;
    let key_panel = KeyPanel::attach_with(&link, keypanel::INSTANCE, move |event| {
        // The first events are logged in full: they show, on the first run
        // on a unit, that a second client is notified at all and what range
        // the touch coordinates have.
        if logged < 40 {
            logged += 1;
            log(format_args!("key panel: {event:?}"));
        }
        for mapped in mapper.map(&event) {
            input.send(mapped);
        }
    })
    .map_err(|e| failed("attaching to the key panel", e))?;
    key_panel
        .subscribe_input()
        .map_err(|e| failed("subscribing to key, rotary and touch events", e))?;
    log(format_args!("key panel: attached and subscribed"));
    Ok((key_panel, link))
}

/// Open a link to `endpoint` and run its reader on a thread of its own. The
/// reader's end is logged.
fn open_link(
    name: &'static str,
    endpoint: &Endpoint,
    agent: &LocalAgent,
    options: LinkOptions,
    config: &UnitConfig,
) -> Result<Link, ServiceError> {
    let mut options = options;
    options.attach_timeout = config.wait;
    let transport = Transport::open(endpoint, Some(config.wait), config.zero_read)
        .map_err(|e| failed(&format!("{name}: opening {endpoint}"), e))?;
    let (link, reader) = Link::connect(transport, agent, options)
        .map_err(|e| failed(&format!("{name}: handshake on {endpoint}"), e))?;
    let peer = link.peer();
    log(format_args!(
        "{name}: connected to agent {} at {endpoint}",
        peer.agent_id
    ));
    std::thread::Builder::new()
        .name(format!("unit {name}"))
        .spawn(move || {
            let end = reader.run();
            log(format_args!("{name}: link ended: {end}"));
        })
        .map_err(|e| failed(&format!("{name}: starting the reader thread"), e))?;
    Ok(link)
}

/// The link to the agent that hosts `instance`: ask the broker where it is,
/// then connect there (or reuse the broker's link when the broker's own agent
/// hosts it; there is one connection per peer agent).
fn service_link(
    name: &'static str,
    instance: &InstanceId,
    config: &UnitConfig,
    agent: &LocalAgent,
    broker_link: &Link,
    broker: &BrokerClient,
    existing: Option<&Link>,
) -> Result<Link, ServiceError> {
    let home = broker
        .locate(instance, config.wait)
        .map_err(|e| failed(&format!("{name}: asking the broker"), e))?
        .map_err(|e| failed(&format!("{name}: the broker's answer"), e))?;
    log(format_args!("{name}: hosted by agent {home}"));
    if broker_link.peer().agent_id == home {
        return Ok(broker_link.clone());
    }
    if let Some(link) = existing {
        if link.peer().agent_id == home && !link.has_ended() {
            return Ok(link.clone());
        }
    }
    let endpoint = config
        .peers
        .iter()
        .find(|(id, _)| *id == home)
        .map(|(_, endpoint)| endpoint.clone())
        .or_else(|| config::default_endpoint(home))
        .ok_or_else(|| {
            ServiceError(format!(
                "{name}: no endpoint is known for agent {home}; add it to the peers"
            ))
        })?;
    open_link(name, &endpoint, agent, LinkOptions::to_peer(home), config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aa_session::{Pointer, TouchAction};
    use eso_comm::dsi::Validity;

    const VALID: Validity = Validity(1);
    const CONFIRMATION: Validity = Validity(0x81);

    fn touch(gesture_id: i32, x: i32, y: i32, validity: Validity) -> KeyPanelEvent {
        KeyPanelEvent::Gesture {
            keyboard_id: keypanel::keyboard::TOUCHSCREEN_FRONT,
            gesture_id,
            x,
            y,
            par1: 0,
            par2: 0,
            par3: 0,
            validity,
        }
    }

    fn actions(events: &[InputEvent]) -> Vec<(TouchAction, u32, u32)> {
        events
            .iter()
            .map(|event| match event {
                InputEvent::Touch {
                    action, pointers, ..
                } => (*action, pointers[0].x, pointers[0].y),
                other => panic!("not a touch: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn press_drag_release_becomes_down_move_up() {
        let mut mapper = KeyPanelMapper::new(InputMapping::default());
        let mut out = Vec::new();
        out.extend(mapper.map(&touch(gesture::PRESS, 100, 200, VALID)));
        out.extend(mapper.map(&touch(gesture::DRAG, 120, 210, VALID)));
        out.extend(mapper.map(&touch(gesture::DRAG, 120, 210, VALID)));
        out.extend(mapper.map(&touch(gesture::RELEASE, 140, 220, VALID)));
        assert_eq!(
            actions(&out),
            [
                (TouchAction::Down, 100, 200),
                (TouchAction::Move, 120, 210),
                (TouchAction::Move, 140, 220),
                (TouchAction::Up, 140, 220),
            ]
        );
    }

    #[test]
    fn a_tap_without_a_press_is_a_press_and_a_release() {
        let mut mapper = KeyPanelMapper::new(InputMapping::default());
        let out = mapper.map(&touch(gesture::TAP, 43, 439, VALID));
        assert_eq!(
            actions(&out),
            [(TouchAction::Down, 43, 439), (TouchAction::Up, 43, 439)]
        );
        // The form seen on the second-generation car: press, then tap, and no
        // release. The tap must lift the pointer, or it stays down for good.
        let mut out = mapper.map(&touch(gesture::PRESS, 1, 1, VALID));
        out.extend(mapper.map(&touch(gesture::TAP, 1, 1, VALID)));
        assert_eq!(
            actions(&out),
            [(TouchAction::Down, 1, 1), (TouchAction::Up, 1, 1)]
        );
        // A release that follows anyway finds no pointer and adds nothing.
        assert!(mapper.map(&touch(gesture::RELEASE, 1, 1, VALID)).is_empty());
        assert_eq!(mapper.unused_gestures(), 1);
    }

    #[test]
    fn coordinates_are_scaled_and_clamped_to_the_picture() {
        let mapping = InputMapping {
            touch_width: 1600,
            touch_height: 960,
            ..InputMapping::default()
        };
        let mut mapper = KeyPanelMapper::new(mapping);
        let out = mapper.map(&touch(gesture::PRESS, 1599, 5000, VALID));
        let InputEvent::Touch { pointers, .. } = &out[0] else {
            panic!("not a touch");
        };
        assert_eq!(
            pointers[0],
            Pointer {
                id: 0,
                x: 799,
                y: 479
            }
        );
    }

    #[test]
    fn confirmations_invalid_updates_and_other_keyboards_are_not_input() {
        let mut mapper = KeyPanelMapper::new(InputMapping::default());
        assert!(mapper
            .map(&touch(gesture::PRESS, 1, 1, CONFIRMATION))
            .is_empty());
        assert!(mapper
            .map(&touch(gesture::PRESS, 1, 1, Validity(0)))
            .is_empty());
        let rear = KeyPanelEvent::Gesture {
            keyboard_id: keypanel::keyboard::TOUCHSCREEN_REAR_LEFT,
            gesture_id: gesture::PRESS,
            x: 1,
            y: 1,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: VALID,
        };
        assert!(mapper.map(&rear).is_empty());
    }

    #[test]
    fn mapped_keys_and_the_menu_knob_are_forwarded_others_are_not() {
        let mut mapper = KeyPanelMapper::new(InputMapping::default());
        let key_event = |key_id, state| KeyPanelEvent::Key {
            keyboard_id: keypanel::keyboard::FCC,
            key_id,
            state,
            validity: VALID,
        };
        assert_eq!(
            mapper.map(&key_event(key::DDS, key_state::PRESSED)),
            [InputEvent::Key {
                keycode: aa_key::DPAD_CENTER,
                pressed: true
            }]
        );
        assert_eq!(
            mapper.map(&key_event(key::BACK, key_state::RELEASED)),
            [InputEvent::Key {
                keycode: aa_key::BACK,
                pressed: false
            }]
        );
        assert!(mapper
            .map(&key_event(key::DDS, key_state::LONGPRESSED))
            .is_empty());
        // A mode key gives the screen back to the HMI, once, at its press.
        assert_eq!(
            mapper.map(&key_event(key::NAV, key_state::PRESSED)),
            [InputEvent::HideProjection]
        );
        assert!(mapper
            .map(&key_event(key::NAV, key_state::RELEASED))
            .is_empty());
        assert_eq!(
            mapper.map(&key_event(key::MENU, key_state::PRESSED)),
            [InputEvent::HideProjection]
        );
        // A key with no meaning here is left to the unit.
        assert!(mapper
            .map(&key_event(key::EJECT, key_state::PRESSED))
            .is_empty());

        let turn = |key_id, increment| KeyPanelEvent::Encoder {
            keyboard_id: keypanel::keyboard::FCC,
            key_id,
            increment,
            validity: VALID,
        };
        assert_eq!(
            mapper.map(&turn(key::DDS, -2)),
            [InputEvent::Rotary { delta: -2 }]
        );
        assert!(mapper.map(&turn(key::VOL, 1)).is_empty());
    }
}
