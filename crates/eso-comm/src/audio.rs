//! `DSIAudioManagement` 2.4.20: audio connections (specification section
//! 5.3).
//!
//! An audio "connection" is a source label (`CL_` constant) on a terminal.
//! A client asks for it, the audio manager grants it, the client asks for
//! the fade, and the manager reports it audible. Nothing in the interface
//! carries a client or request id: a connection is named by (label,
//! terminal) only, in requests and in replies.
//!
//! The sequence the HMI runs for one source, which the specification gives
//! (untested on a unit) for a second client too:
//!
//! ```text
//! client   setNotification()                      wait for the manager
//! service  updateAMAvailable(3, sink, flag)       3 = available
//! client   requestConnection(c, 1, 0)
//! service  startConnection(c, 1)                  granted (or errorConnection)
//! client   setVolumelock(c, 1, true)
//! client   fadeToConnection(c, 1)
//! service  fadedIn(c, 1)                          audible
//! client   setVolumelock(c, 1, false)
//! ...
//! service  pauseConnection(c, 1)                  kept, displaced: stop sound
//! service  startConnection(c, 1)                  fade to it again
//! service  stopConnection(c, 1)                   lost
//! client   releaseConnection(c, 1)                to end it
//! ```
//!
//! Not known from a unit (specification 5.3.9): whether the manager routes
//! label 240 at all, whether replies go to every client (the HMI answers a
//! `startConnection` it did not ask for with its own lock and fade), and
//! whether a time limit runs between grant and fade.

use crate::dsi::{decode_all, AsyncException, Attributes, DsiClient, DsiInterface, Validity};
use crate::link::{DeliveryError, LinkError};
use crate::wire::{Uuid, WireError, Writer};

/// UUID of the request interface (`DSIAudioManagement.IPL_COMM_UUID`).
pub const REQUEST_UUID: Uuid = Uuid::from_text("07302fa7-ae8e-5815-b570-33d89f0cfeaf");
/// Interface key of the request interface.
pub const REQUEST_INTERFACE_KEY: Uuid = Uuid::from_text("9dec172b-a004-5427-a4cc-39f18a58277d");
/// UUID of the reply interface (`DSIAudioManagementReply.IPL_COMM_UUID`).
pub const REPLY_UUID: Uuid = Uuid::from_text("55183b6f-9e82-5a18-bfde-ed5ae24f6c1c");
/// Interface key of the reply interface.
pub const REPLY_INTERFACE_KEY: Uuid = Uuid::from_text("db006bf0-acd2-5747-8415-366ba32075fe");
/// The instance number the HMI uses.
pub const INSTANCE: u32 = 0;

/// Method ids. Requests and replies share the index space 0 to 24.
pub mod method {
    /// Reply: `asyncException(errorCode, errorMsg, requestType)`.
    pub const ASYNC_EXCEPTION: u16 = 0;
    /// Request: `clearNotification()`.
    pub const CLEAR_NOTIFICATION_ALL: u16 = 1;
    /// Request: `clearNotification(int[] attributes)`.
    pub const CLEAR_NOTIFICATION_LIST: u16 = 2;
    /// Request: `clearNotification(int attribute)`.
    pub const CLEAR_NOTIFICATION_ONE: u16 = 3;
    /// Reply: `errorConnection(connection, terminal, errorCode)`.
    pub const ERROR_CONNECTION: u16 = 4;
    /// Request: `fadeToConnection(connection, terminal)`.
    pub const FADE_TO_CONNECTION: u16 = 5;
    /// Reply: `fadedIn(connection, terminal)`.
    pub const FADED_IN: u16 = 6;
    /// Request: `getActiveConnection(terminal)`.
    pub const GET_ACTIVE_CONNECTION: u16 = 7;
    /// Request: `getActiveEntertainmentConnection(terminal)`.
    pub const GET_ACTIVE_ENTERTAINMENT_CONNECTION: u16 = 8;
    /// Request: `getVolumelock(connection, terminal)`.
    pub const GET_VOLUMELOCK: u16 = 9;
    /// Reply: `pauseConnection(connection, terminal)`.
    pub const PAUSE_CONNECTION: u16 = 10;
    /// Request: `releaseConnection(connection, terminal)`.
    pub const RELEASE_CONNECTION: u16 = 11;
    /// Request: `requestConnection(connection, terminal, group)`.
    pub const REQUEST_CONNECTION: u16 = 12;
    /// Reply: `responseVolumelock(connection, terminal, active)`.
    pub const RESPONSE_VOLUMELOCK: u16 = 13;
    /// Request: `setNotification()`.
    pub const SET_NOTIFICATION_ALL: u16 = 14;
    /// Request: `setNotification(int[] attributes)`.
    pub const SET_NOTIFICATION_LIST: u16 = 15;
    /// Request: `setNotification(int attribute)`.
    pub const SET_NOTIFICATION_ONE: u16 = 16;
    /// Request: `setVolumelock(connection, terminal, active)`.
    pub const SET_VOLUMELOCK: u16 = 17;
    /// Reply: `startConnection(connection, terminal)`.
    pub const START_CONNECTION: u16 = 18;
    /// Reply: `stopConnection(connection, terminal)`.
    pub const STOP_CONNECTION: u16 = 19;
    /// Reply: `updateAMAvailable(aMAvailable, sink, validFlag)`.
    pub const UPDATE_AM_AVAILABLE: u16 = 20;
    /// Reply: `updateActiveConnection(connection, terminal, validFlag)`.
    pub const UPDATE_ACTIVE_CONNECTION: u16 = 21;
    /// Reply: `updateActiveEntertainmentConnection(connection, terminal, validFlag)`.
    pub const UPDATE_ACTIVE_ENTERTAINMENT_CONNECTION: u16 = 22;
    /// Reply: `yyIndication(key, value)`.
    pub const YY_INDICATION: u16 = 23;
    /// Request: `yySet(key, value)`.
    pub const YY_SET: u16 = 24;
}

/// Notification attribute ids (`ATTR_` constants).
pub mod attribute {
    /// Availability of the audio manager; `updateAMAvailable`.
    pub const AM_AVAILABLE: i32 = 1;
    /// The foreground connection; `updateActiveConnection`.
    pub const ACTIVE_CONNECTION: i32 = 2;
    /// The entertainment connection; `updateActiveEntertainmentConnection`.
    pub const ACTIVE_ENTERTAINMENT_CONNECTION: i32 = 3;
}

/// Terminals (`TERMINAL_`). The HMI sends 1 in every request.
pub mod terminal {
    /// `TERMINAL_SINGLE_USER_DEFAULT_TERMINAL`.
    pub const SINGLE_USER_DEFAULT: i32 = 0;
    /// `TERMINAL_FRONT_DRIVER_TERMINAL`: the HMI's value.
    pub const FRONT_DRIVER: i32 = 1;
    /// `TERMINAL_FRONT_PASSENGER_TERMINAL`.
    pub const FRONT_PASSENGER: i32 = 2;
    /// `TERMINAL_RSE_LEFT_TERMINAL`.
    pub const RSE_LEFT: i32 = 3;
    /// `TERMINAL_RSE_RIGHT_TERMINAL`.
    pub const RSE_RIGHT: i32 = 4;
}

/// Groups (`GROUP_`). The HMI sends 0 in every `requestConnection`.
pub mod group {
    /// `GROUP_SINGLE_USER_DEFAULT_GROUP`: the HMI's value.
    pub const SINGLE_USER_DEFAULT: i32 = 0;
    /// `GROUP_INTERNAL_MEDIEN_GROUP`.
    pub const INTERNAL_MEDIA: i32 = 1;
    /// `GROUP_AMFM_GROUP`.
    pub const AMFM: i32 = 2;
    /// `GROUP_TV_GROUP`.
    pub const TV: i32 = 3;
    /// `GROUP_DAB_GROUP`.
    pub const DAB: i32 = 4;
    /// `GROUP_SDARS_GROUP`.
    pub const SDARS: i32 = 5;
    /// `GROUP_CDC_GROUP`.
    pub const CDC: i32 = 6;
    /// `GROUP_DVDC_GROUP`.
    pub const DVDC: i32 = 7;
}

/// Values of `updateAMAvailable` (`AMAVAILABLE_`). The HMI sends no request
/// before it has seen 3.
pub mod am_available {
    /// The audio manager is starting.
    pub const INITIALIZING: i32 = 1;
    /// The audio manager takes requests.
    pub const AVAILABLE: i32 = 3;
    /// The audio manager is gone.
    pub const UNAVAILABLE: i32 = 4;
}

/// Error codes of `errorConnection` (`ERRORCODE_RR_`).
pub mod connection_error {
    /// Internal error.
    pub const INTERNAL: i32 = 0;
    /// Registration missing.
    pub const REGISTRATION_MISSING: i32 = 1;
    /// Request not possible.
    pub const REQUEST_NOT_POSSIBLE: i32 = 2;
    /// Resource not available.
    pub const RESOURCE_NOT_AVAILABLE: i32 = 3;
    /// Amplifier error.
    pub const AMPLIFIER: i32 = 4;
    /// The label or terminal is not in the routing table.
    pub const INVALID_SRC_SNK_ID: i32 = 5;
    /// A granted connection was not faded to in time (by its name).
    pub const MISSING_AUDIBLE_TIMEOUT: i32 = 6;
    /// The mixer is starting.
    pub const STARTING_MIXER: i32 = 7;
    /// Not implemented.
    pub const NOT_IMPLEMENTED: i32 = 8;
}

/// Connection labels (`CL_`): the ones a projection receiver can use, and
/// the HMI's own that it may meet. The full list of about 130 is in
/// specification 5.3.5.
pub mod connection {
    /// `CL_UNDEFINED`.
    pub const UNDEFINED: i32 = 0;
    /// `CL_FCT_AMP_MUTE_STANDBY`: the HMI holds it while system sound is
    /// not audible.
    pub const MUTE_STANDBY: i32 = 3;
    /// `CL_FCT_AMP_MUTE_USER`: user mute, a connection of its own.
    pub const MUTE_USER: i32 = 8;
    /// `CL_FCT_AMP_ENT_SUPPRESSION`.
    pub const ENT_SUPPRESSION: i32 = 9;
    /// `CL_ENT_AMP_MEDIA_MFP`: the HMI's media player sources.
    pub const MEDIA_MFP: i32 = 20;
    /// `CL_ENT_AMP_MEDIA_BTDEVICE`: Bluetooth audio.
    pub const MEDIA_BTDEVICE: i32 = 21;
    /// `CL_ENT_AMP_MIRRORLINK`: `MirrorLink` entertainment. Not in the HMI's
    /// entertainment set, so the HMI forwards a release of it.
    pub const MIRRORLINK: i32 = 240;
    /// `CL_ANN_AMP_MIRRORLINK_PHONE`.
    pub const MIRRORLINK_PHONE: i32 = 241;
    /// `CL_ANN_AMP_MIRRORLINK_NAV`.
    pub const MIRRORLINK_NAV: i32 = 242;
    /// `CL_ANN_AMP_MIRRORLINK_SDS`: voice.
    pub const MIRRORLINK_SDS: i32 = 243;
    /// `CL_ANN_AMP_MIRRORLINK_ANNOUNCEMENT`.
    pub const MIRRORLINK_ANNOUNCEMENT: i32 = 244;
}

/// The `requestType` values of `asyncException` (`RT_`).
pub mod request_type {
    /// `RT_FADETOCONNECTION`.
    pub const FADE_TO_CONNECTION: i32 = 1000;
    /// `RT_RELEASECONNECTION`.
    pub const RELEASE_CONNECTION: i32 = 1001;
    /// `RT_GETACTIVECONNECTION`.
    pub const GET_ACTIVE_CONNECTION: i32 = 1002;
    /// `RT_GETACTIVEENTERTAINMENTCONNECTION`.
    pub const GET_ACTIVE_ENTERTAINMENT_CONNECTION: i32 = 1003;
    /// `RT_REQUESTCONNECTION`.
    pub const REQUEST_CONNECTION: i32 = 1004;
    /// `RT_SETVOLUMELOCK`.
    pub const SET_VOLUMELOCK: i32 = 1005;
    /// `RT_GETVOLUMELOCK`.
    pub const GET_VOLUMELOCK: i32 = 1006;
}

/// A request to the audio manager.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioRequest<'a> {
    /// Methods 1, 2, 3.
    ClearNotification(Attributes<'a>),
    /// Method 5: the source is ready, fade to it. CHANGES what is audible.
    FadeToConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// Method 7. The HMI never sends it.
    GetActiveConnection {
        /// The terminal.
        terminal: i32,
    },
    /// Method 8. The HMI never sends it.
    GetActiveEntertainmentConnection {
        /// The terminal.
        terminal: i32,
    },
    /// Method 9; answered by `responseVolumelock`. The HMI never sends it.
    GetVolumelock {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// Method 11: give a connection up. CHANGES the routing.
    ReleaseConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// Method 12: ask for a connection. CHANGES the routing when granted.
    RequestConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
        /// The group.
        group: i32,
    },
    /// Methods 14, 15, 16.
    SetNotification(Attributes<'a>),
    /// Method 17: lock or unlock the volume of a connection.
    SetVolumelock {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
        /// Lock (true) or unlock.
        active: bool,
    },
    /// Method 24.
    YySet {
        /// The key.
        key: Option<&'a str>,
        /// The value.
        value: Option<&'a str>,
    },
}

impl AudioRequest<'_> {
    /// The method id and the argument bytes.
    ///
    /// # Errors
    ///
    /// [`WireError`] for a string or array too long for its length field.
    pub fn encode(&self) -> Result<(u16, Vec<u8>), WireError> {
        let mut writer = Writer::new();
        let method_id = match *self {
            AudioRequest::ClearNotification(attributes) => {
                return attributes.encode(
                    method::CLEAR_NOTIFICATION_ALL,
                    method::CLEAR_NOTIFICATION_LIST,
                    method::CLEAR_NOTIFICATION_ONE,
                )
            }
            AudioRequest::SetNotification(attributes) => {
                return attributes.encode(
                    method::SET_NOTIFICATION_ALL,
                    method::SET_NOTIFICATION_LIST,
                    method::SET_NOTIFICATION_ONE,
                )
            }
            AudioRequest::FadeToConnection {
                connection,
                terminal,
            } => {
                writer.put_i32(connection);
                writer.put_i32(terminal);
                method::FADE_TO_CONNECTION
            }
            AudioRequest::GetActiveConnection { terminal } => {
                writer.put_i32(terminal);
                method::GET_ACTIVE_CONNECTION
            }
            AudioRequest::GetActiveEntertainmentConnection { terminal } => {
                writer.put_i32(terminal);
                method::GET_ACTIVE_ENTERTAINMENT_CONNECTION
            }
            AudioRequest::GetVolumelock {
                connection,
                terminal,
            } => {
                writer.put_i32(connection);
                writer.put_i32(terminal);
                method::GET_VOLUMELOCK
            }
            AudioRequest::ReleaseConnection {
                connection,
                terminal,
            } => {
                writer.put_i32(connection);
                writer.put_i32(terminal);
                method::RELEASE_CONNECTION
            }
            AudioRequest::RequestConnection {
                connection,
                terminal,
                group,
            } => {
                writer.put_i32(connection);
                writer.put_i32(terminal);
                writer.put_i32(group);
                method::REQUEST_CONNECTION
            }
            AudioRequest::SetVolumelock {
                connection,
                terminal,
                active,
            } => {
                writer.put_i32(connection);
                writer.put_i32(terminal);
                writer.put_bool(active);
                method::SET_VOLUMELOCK
            }
            AudioRequest::YySet { key, value } => {
                writer.put_optional_string(key)?;
                writer.put_optional_string(value)?;
                method::YY_SET
            }
        };
        Ok((method_id, writer.into_bytes()))
    }
}

/// What the audio manager tells a client: one variant per reply method.
/// The connection replies need no subscription; the three `...Update`
/// variants are attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    /// `startConnection` (18): the connection is granted and the source may
    /// start; the client then asks for the fade.
    StartConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// `fadedIn` (6): the connection is audible.
    FadedIn {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// `pauseConnection` (10): the connection is kept but displaced by one
    /// of higher priority (inferred); stop producing sound and wait for a
    /// new `startConnection`.
    PauseConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// `stopConnection` (19): the connection is gone.
    StopConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
    },
    /// `errorConnection` (4): the request was refused
    /// ([`connection_error`]).
    ErrorConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
        /// The reason.
        error_code: i32,
    },
    /// `responseVolumelock` (13).
    ResponseVolumelock {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
        /// Whether the volume is locked.
        active: bool,
    },
    /// `updateAMAvailable` (20), attribute 1 ([`am_available`]).
    AmAvailable {
        /// The availability value.
        available: i32,
        /// The sink.
        sink: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateActiveConnection` (21), attribute 2: the foreground
    /// connection.
    ActiveConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateActiveEntertainmentConnection` (22), attribute 3.
    ActiveEntertainmentConnection {
        /// The label.
        connection: i32,
        /// The terminal.
        terminal: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `asyncException` (0).
    AsyncException(AsyncException),
    /// `yyIndication` (23).
    YyIndication {
        /// The key.
        key: Option<String>,
        /// The value.
        value: Option<String>,
    },
}

impl AudioEvent {
    /// Decode one call to the reply stub.
    ///
    /// # Errors
    ///
    /// [`DeliveryError::UnknownMethod`] for the request ids and everything
    /// above 23; [`DeliveryError::Malformed`] for short or overlong
    /// arguments.
    pub fn decode(method_id: u16, args: &[u8]) -> Result<Self, DeliveryError> {
        let pair = |build: fn(i32, i32) -> AudioEvent| {
            decode_all(args, |reader| {
                Ok(build(reader.get_i32()?, reader.get_i32()?))
            })
        };
        let update = |build: fn(i32, i32, Validity) -> AudioEvent| {
            decode_all(args, |reader| {
                Ok(build(
                    reader.get_i32()?,
                    reader.get_i32()?,
                    Validity(reader.get_i32()?),
                ))
            })
        };
        match method_id {
            method::ASYNC_EXCEPTION => {
                decode_all(args, AsyncException::get).map(AudioEvent::AsyncException)
            }
            method::ERROR_CONNECTION => decode_all(args, |reader| {
                Ok(AudioEvent::ErrorConnection {
                    connection: reader.get_i32()?,
                    terminal: reader.get_i32()?,
                    error_code: reader.get_i32()?,
                })
            }),
            method::FADED_IN => pair(|connection, terminal| AudioEvent::FadedIn {
                connection,
                terminal,
            }),
            method::PAUSE_CONNECTION => pair(|connection, terminal| AudioEvent::PauseConnection {
                connection,
                terminal,
            }),
            method::RESPONSE_VOLUMELOCK => decode_all(args, |reader| {
                Ok(AudioEvent::ResponseVolumelock {
                    connection: reader.get_i32()?,
                    terminal: reader.get_i32()?,
                    active: reader.get_bool()?,
                })
            }),
            method::START_CONNECTION => pair(|connection, terminal| AudioEvent::StartConnection {
                connection,
                terminal,
            }),
            method::STOP_CONNECTION => pair(|connection, terminal| AudioEvent::StopConnection {
                connection,
                terminal,
            }),
            method::UPDATE_AM_AVAILABLE => {
                update(|available, sink, validity| AudioEvent::AmAvailable {
                    available,
                    sink,
                    validity,
                })
            }
            method::UPDATE_ACTIVE_CONNECTION => {
                update(
                    |connection, terminal, validity| AudioEvent::ActiveConnection {
                        connection,
                        terminal,
                        validity,
                    },
                )
            }
            method::UPDATE_ACTIVE_ENTERTAINMENT_CONNECTION => update(
                |connection, terminal, validity| AudioEvent::ActiveEntertainmentConnection {
                    connection,
                    terminal,
                    validity,
                },
            ),
            method::YY_INDICATION => decode_all(args, |reader| {
                Ok(AudioEvent::YyIndication {
                    key: reader.get_optional_string()?,
                    value: reader.get_optional_string()?,
                })
            }),
            other => Err(DeliveryError::UnknownMethod(other)),
        }
    }
}

/// The interface marker for [`DsiClient`].
#[derive(Clone, Copy, Debug)]
pub struct AudioManagementInterface;

impl DsiInterface for AudioManagementInterface {
    const NAME: &'static str = "dsi.audio.DSIAudioManagement";
    const REQUEST_UUID: Uuid = REQUEST_UUID;
    const REQUEST_INTERFACE_KEY: Uuid = REQUEST_INTERFACE_KEY;
    const REPLY_UUID: Uuid = REPLY_UUID;
    const REPLY_INTERFACE_KEY: Uuid = REPLY_INTERFACE_KEY;
    type Event = AudioEvent;

    fn decode_event(method_id: u16, args: &[u8]) -> Result<AudioEvent, DeliveryError> {
        AudioEvent::decode(method_id, args)
    }
}

/// A client of the audio manager.
pub type AudioManagement = DsiClient<AudioManagementInterface>;

impl DsiClient<AudioManagementInterface> {
    /// Send any request.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn request(&self, request: &AudioRequest<'_>) -> Result<(), LinkError> {
        self.send(request.encode())
    }

    /// `setNotification` for the given attributes ([`attribute`]). The HMI
    /// sends the no-argument form, or the array form for a subset.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn set_notification(&self, attributes: Attributes<'_>) -> Result<(), LinkError> {
        self.request(&AudioRequest::SetNotification(attributes))
    }

    /// `requestConnection`: ask for a connection. CHANGES the audio routing
    /// when granted. The answer is [`AudioEvent::StartConnection`] or
    /// [`AudioEvent::ErrorConnection`].
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn request_connection(
        &self,
        connection: i32,
        terminal: i32,
        group: i32,
    ) -> Result<(), LinkError> {
        self.request(&AudioRequest::RequestConnection {
            connection,
            terminal,
            group,
        })
    }

    /// `setVolumelock`: lock or unlock the volume of a connection. The HMI
    /// locks before `fadeToConnection` and unlocks after `fadedIn`.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn set_volumelock(
        &self,
        connection: i32,
        terminal: i32,
        active: bool,
    ) -> Result<(), LinkError> {
        self.request(&AudioRequest::SetVolumelock {
            connection,
            terminal,
            active,
        })
    }

    /// `fadeToConnection`: the source is ready; make it audible. The answer
    /// is [`AudioEvent::FadedIn`].
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn fade_to_connection(&self, connection: i32, terminal: i32) -> Result<(), LinkError> {
        self.request(&AudioRequest::FadeToConnection {
            connection,
            terminal,
        })
    }

    /// `releaseConnection`: give the connection up. No reply is awaited by
    /// the HMI; [`AudioEvent::StopConnection`] follows.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn release_connection(&self, connection: i32, terminal: i32) -> Result<(), LinkError> {
        self.request(&AudioRequest::ReleaseConnection {
            connection,
            terminal,
        })
    }
}
