//! `DSIDisplayManagement` 2.4.17: display contexts and displayables
//! (specification section 5.2).
//!
//! The display manager composes the screen from "displayables" (the HMI's
//! window is 16, a `MirrorLink` window would be 56). A "context" is a number
//! a client invents and binds to a list of displayables with
//! `declareContexts`; `switchContext` makes one context the composition on
//! a display, and the service answers with `activeContext`.
//!
//! To show an own window full screen, as the specification lays it out:
//! declare the HMI's contexts plus an own one ([`declaration_with_hmi`]),
//! optionally place and unhide the displayable, `switchContext(own, 0,
//! session)` with a non-zero session, wait for [`DisplayEvent::ActiveContext`]
//! with that context. To give the screen back, switch to the HMI context
//! last seen active, or 0.
//!
//! This interface has no notification attributes and no validity flags.
//! Every reply is a plain answer, and no subscription is needed for
//! `activeContext`.
//!
//! Not known from a unit (specification 5.2.7): whether `declareContexts`
//! replaces or adds, whether the provider serves an agent that is not one
//! of its master agents, whether `activeContext` goes to every client or
//! to the caller only, and whether the session id is echoed.

use crate::dsi::{decode_all, AsyncException, Attributes, DsiClient, DsiInterface};
use crate::link::{DeliveryError, LinkError};
use crate::wire::{Reader, Uuid, WireError, WireStruct, Writer};

/// UUID of the request interface (`DSIDisplayManagement.IPL_COMM_UUID`).
pub const REQUEST_UUID: Uuid = Uuid::from_text("0d85c3ca-aa14-5938-88df-8dcafa49fe81");
/// Interface key of the request interface.
pub const REQUEST_INTERFACE_KEY: Uuid = Uuid::from_text("7ac50fa4-e5a7-5fd6-bec7-11facc940593");
/// UUID of the reply interface (`DSIDisplayManagementReply.IPL_COMM_UUID`).
pub const REPLY_UUID: Uuid = Uuid::from_text("f20ac96e-5798-5645-b002-79c3f154460f");
/// Interface key of the reply interface.
pub const REPLY_INTERFACE_KEY: Uuid = Uuid::from_text("1a51aad5-8e25-5ca2-8ac7-8f4ab9e2c206");
/// The instance number the HMI uses.
pub const INSTANCE: u32 = 0;

/// Method ids. Requests are 0 to 29, replies 30 to 44.
pub mod method {
    /// Request: `clearNotification()`.
    pub const CLEAR_NOTIFICATION_ALL: u16 = 0;
    /// Request: `clearNotification(int[] attributes)`.
    pub const CLEAR_NOTIFICATION_LIST: u16 = 1;
    /// Request: `clearNotification(int attribute)`.
    pub const CLEAR_NOTIFICATION_ONE: u16 = 2;
    /// Request: `declareContexts(DisplayContext[] contextList)`.
    pub const DECLARE_CONTEXTS: u16 = 3;
    /// Request: `fadeToOpacity(cid, displayID, opacity, fadingTime)`.
    pub const FADE_TO_OPACITY: u16 = 4;
    /// Request: `getBrightness(cid)`.
    pub const GET_BRIGHTNESS: u16 = 5;
    /// Request: `getColor(cid)`.
    pub const GET_COLOR: u16 = 6;
    /// Request: `getContrast(cid)`.
    pub const GET_CONTRAST: u16 = 7;
    /// Request: `getDisplayBrightness(displayID)`.
    pub const GET_DISPLAY_BRIGHTNESS: u16 = 8;
    /// Request: `getDisplayPower(displayID)`.
    pub const GET_DISPLAY_POWER: u16 = 9;
    /// Request: `getExtents(cid)`.
    pub const GET_EXTENTS: u16 = 10;
    /// Request: `getTint(cid)`.
    pub const GET_TINT: u16 = 11;
    /// Request: `lockDisplay(displayID)`.
    pub const LOCK_DISPLAY: u16 = 12;
    /// Request: `setBrightness(cid, value)`.
    pub const SET_BRIGHTNESS: u16 = 13;
    /// Request: `setColor(cid, value)`.
    pub const SET_COLOR: u16 = 14;
    /// Request: `setContrast(cid, value)`.
    pub const SET_CONTRAST: u16 = 15;
    /// Request: `setDisplayBrightness(displayID, percentage)`.
    pub const SET_DISPLAY_BRIGHTNESS: u16 = 16;
    /// Request: `setFramedropMode(cid, displayID, maxfps)`.
    pub const SET_FRAMEDROP_MODE: u16 = 17;
    /// Request: `setNotification()`.
    pub const SET_NOTIFICATION_ALL: u16 = 18;
    /// Request: `setNotification(int[] attributes)`.
    pub const SET_NOTIFICATION_LIST: u16 = 19;
    /// Request: `setNotification(int attribute)`.
    pub const SET_NOTIFICATION_ONE: u16 = 20;
    /// Request: `setOpacity(cid, displayID, opacity)`.
    pub const SET_OPACITY: u16 = 21;
    /// Request: `setPosition(cid, displayID, xPos, yPos)`.
    pub const SET_POSITION: u16 = 22;
    /// Request: `setTint(cid, value)`.
    pub const SET_TINT: u16 = 23;
    /// Request: `switchContext(contextID, displayID, sessionID)`.
    pub const SWITCH_CONTEXT: u16 = 24;
    /// Request: `switchDisplayPower(displayID, state)`.
    pub const SWITCH_DISPLAY_POWER: u16 = 25;
    /// Request: `takeScreenshot(displayID, fileName)`.
    pub const TAKE_SCREENSHOT: u16 = 26;
    /// Request: `unlockDisplay(displayID)`.
    pub const UNLOCK_DISPLAY: u16 = 27;
    /// Request: `yySet(key, value)`.
    pub const YY_SET: u16 = 28;
    /// Request: `setCropping(displayID, cid, src and target rectangles)`.
    pub const SET_CROPPING: u16 = 29;
    /// Reply: `activeContext(contextID, displayID, sessionID)`.
    pub const ACTIVE_CONTEXT: u16 = 30;
    /// Reply: `asyncException(errorCode, errorMsg, requestType)`.
    pub const ASYNC_EXCEPTION: u16 = 31;
    /// Reply: `fadeComplete(cid, displayID)`.
    pub const FADE_COMPLETE: u16 = 32;
    /// Reply: `fadeStarted(cid, displayID)`.
    pub const FADE_STARTED: u16 = 33;
    /// Reply: `getBrightness(cid, brightness)`.
    pub const BRIGHTNESS: u16 = 34;
    /// Reply: `getColor(cid, color)`.
    pub const COLOR: u16 = 35;
    /// Reply: `getContrast(cid, contrast)`.
    pub const CONTRAST: u16 = 36;
    /// Reply: `getDisplayBrightness(displayID, percentage)`.
    pub const DISPLAY_BRIGHTNESS: u16 = 37;
    /// Reply: `getDisplayPower(displayID, state)`.
    pub const DISPLAY_POWER: u16 = 38;
    /// Reply: `getExtents(cid, width, height)`.
    pub const EXTENTS: u16 = 39;
    /// Reply: `getTint(cid, tint)`.
    pub const TINT: u16 = 40;
    /// Reply: `lockDisplayResult(resultCode)`.
    pub const LOCK_DISPLAY_RESULT: u16 = 41;
    /// Reply: `setCroppingResult(...)`.
    pub const SET_CROPPING_RESULT: u16 = 42;
    /// Reply: `unlockDisplayResult(result)`.
    pub const UNLOCK_DISPLAY_RESULT: u16 = 43;
    /// Reply: `yyIndication(key, value)`.
    pub const YY_INDICATION: u16 = 44;
}

/// Displayable ids (`DISPLAYABLE_`): the ones a client of this crate meets.
/// The full list of 55 is in specification 5.2.5.
pub mod displayable {
    /// `DISPLAYABLE_INVALID`.
    pub const INVALID: i32 = -1;
    /// The HMI's own window.
    pub const HMI: i32 = 16;
    /// The rear-view camera.
    pub const REAR_VIEW_CAM: i32 = 17;
    /// The browser.
    pub const BROWSER: i32 = 18;
    /// The map viewer.
    pub const MAPVIEWER: i32 = 19;
    /// The 3D intersection view.
    pub const MAP_3D_INTERSECTION_VIEW: i32 = 22;
    /// The junction view.
    pub const MAP_JUNCTION_VIEW: i32 = 23;
    /// The AMI video.
    pub const AMI: i32 = 27;
    /// Google Earth.
    pub const GOOGLE_EARTH: i32 = 39;
    /// The first digital video player.
    pub const DIGITAL_VIDEOPLAYER_1: i32 = 43;
    /// The map-in-map view.
    pub const MAP_IN_MAP: i32 = 50;
    /// Street view.
    pub const STREETVIEW: i32 = 51;
    /// The cruising-range map.
    pub const CRUISING_RANGE: i32 = 52;
    /// `MirrorLink`; the displayable mib1-aa's window takes (a window whose
    /// caption is "56"). Whether the manager of a High EU unit knows it is
    /// not verified.
    pub const MIRRORLINK: i32 = 56;
}

/// Display ids (`DISPLAYID_`). The HMI sends 0 in every request.
pub mod display_id {
    /// The main display.
    pub const PRIMARY_DEFAULT: i32 = 0;
    /// A second display.
    pub const SECONDARY: i32 = 1;
    /// Rear seat, left.
    pub const RSE_LEFT: i32 = 2;
    /// Rear seat, right.
    pub const RSE_RIGHT: i32 = 3;
}

/// Result codes of `lockDisplayResult`, `unlockDisplayResult` and
/// `setCroppingResult` (`RESULTCODE_`).
pub mod result_code {
    /// Done.
    pub const OK: i32 = 0;
    /// Not operable.
    pub const NOT_OPERABLE: i32 = 1;
    /// Error.
    pub const ERROR: i32 = 2;
    /// Not supported.
    pub const NOT_SUPPORTED: i32 = 3;
    /// A value was out of range.
    pub const INVALID_RANGE: i32 = 4;
}

/// The `requestType` values of `asyncException` (`RT_`).
pub mod request_type {
    /// `RT_DECLARECONTEXTS`.
    pub const DECLARE_CONTEXTS: i32 = 1000;
    /// `RT_SWITCHCONTEXT`.
    pub const SWITCH_CONTEXT: i32 = 1001;
    /// `RT_SETOPACITY`.
    pub const SET_OPACITY: i32 = 1002;
    /// `RT_FADETOOPACITY`.
    pub const FADE_TO_OPACITY: i32 = 1003;
    /// `RT_SETPOSITION`.
    pub const SET_POSITION: i32 = 1004;
    /// `RT_GETEXTENTS`.
    pub const GET_EXTENTS: i32 = 1005;
    /// `RT_TAKESCREENSHOT`.
    pub const TAKE_SCREENSHOT: i32 = 1006;
    /// `RT_LOCKDISPLAY`.
    pub const LOCK_DISPLAY: i32 = 1007;
    /// `RT_UNLOCKDISPLAY`.
    pub const UNLOCK_DISPLAY: i32 = 1008;
    /// `RT_SWITCHDISPLAYPOWER`.
    pub const SWITCH_DISPLAY_POWER: i32 = 1009;
    /// `RT_GETDISPLAYPOWER`.
    pub const GET_DISPLAY_POWER: i32 = 1010;
    /// `RT_SETDISPLAYBRIGHTNESS`.
    pub const SET_DISPLAY_BRIGHTNESS: i32 = 1011;
    /// `RT_SETBRIGHTNESS`.
    pub const SET_BRIGHTNESS: i32 = 1012;
    /// `RT_GETBRIGHTNESS`.
    pub const GET_BRIGHTNESS: i32 = 1013;
    /// `RT_SETCONTRAST`.
    pub const SET_CONTRAST: i32 = 1014;
    /// `RT_GETCONTRAST`.
    pub const GET_CONTRAST: i32 = 1015;
    /// `RT_SETCOLOR`.
    pub const SET_COLOR: i32 = 1016;
    /// `RT_GETCOLOR`.
    pub const GET_COLOR: i32 = 1017;
    /// `RT_SETTINT`.
    pub const SET_TINT: i32 = 1018;
    /// `RT_GETTINT`.
    pub const GET_TINT: i32 = 1019;
    /// `RT_SETFRAMEDROPMODE`.
    pub const SET_FRAMEDROP_MODE: i32 = 1021;
    /// `RT_GETDISPLAYBRIGHTNESS`.
    pub const GET_DISPLAY_BRIGHTNESS: i32 = 1022;
    /// `RT_SETCROPPING`.
    pub const SET_CROPPING: i32 = 1023;
}

/// The session number the HMI sends in every `switchContext`.
pub const SESSION_DEFAULT: i32 = 0;

/// The HMI's context for its own window alone (`DC_HMI`).
pub const HMI_CONTEXT: i32 = 0;

/// The context id the specification proposes for an own context on a High
/// EU unit: 17 is not declared there, and the HMI already treats 17 as a
/// context of its own layer.
pub const FREE_CONTEXT_ON_HIGH_EU: i32 = 17;

/// The fifteen contexts the HMI of a High EU unit declares at power-on, in
/// its array order, each with its displayables as the HMI builds them
/// (specification 5.2.5; context ids and displayable numbers read from the
/// HMI's code). The order of the displayables on the HMI's own wire is not
/// settled (as built, or sorted); no meaning of that order is known.
pub const HIGH_EU_HMI_CONTEXTS: [(i32, &[i32]); 15] = [
    (0, &[16]),
    (1, &[16, 19]),
    (2, &[16, 27]),
    (3, &[16, 17]),
    (4, &[16, 52, 19]),
    (5, &[16, 50, 19]),
    (6, &[16, 22, 19]),
    (7, &[16, 23, 19]),
    (8, &[16, 43]),
    (9, &[16, 18]),
    (18, &[16, 51]),
    (19, &[16, 39]),
    (20, &[16, 50, 39]),
    (21, &[16, 22, 39]),
    (22, &[16, 23, 39]),
];

/// One context: an id the client chooses and the displayables that make up
/// the composition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayContext {
    /// The context id.
    pub id: i32,
    /// The displayables. `None` is a null list on the wire, which a client
    /// has no reason to send; it exists so that decoding is faithful.
    pub displayables: Option<Vec<i32>>,
}

impl DisplayContext {
    /// A context with a displayable list.
    #[must_use]
    pub fn new(id: i32, displayables: &[i32]) -> Self {
        DisplayContext {
            id,
            displayables: Some(displayables.to_vec()),
        }
    }
}

impl WireStruct for DisplayContext {
    fn put_fields(&self, writer: &mut Writer) -> Result<(), WireError> {
        writer.put_i32(self.id);
        writer.put_optional_var_array(self.displayables.as_deref())
    }

    fn get_fields(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(DisplayContext {
            id: reader.get_i32()?,
            displayables: reader.get_optional_var_array()?,
        })
    }
}

/// The context list for a `declareContexts` that is right whether the
/// service replaces its table or adds to it: the HMI's fifteen High EU
/// contexts exactly as the HMI declares them, followed by `own`.
#[must_use]
pub fn declaration_with_hmi(own: &[DisplayContext]) -> Vec<DisplayContext> {
    HIGH_EU_HMI_CONTEXTS
        .iter()
        .map(|(id, displayables)| DisplayContext::new(*id, displayables))
        .chain(own.iter().cloned())
        .collect()
}

/// The source and target rectangles of `setCropping`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cropping {
    /// Source left edge.
    pub src_x: i32,
    /// Source top edge.
    pub src_y: i32,
    /// Source width.
    pub src_width: i32,
    /// Source height.
    pub src_height: i32,
    /// Target left edge.
    pub tgt_x: i32,
    /// Target top edge.
    pub tgt_y: i32,
    /// Target width.
    pub tgt_width: i32,
    /// Target height.
    pub tgt_height: i32,
}

impl Cropping {
    fn put(&self, writer: &mut Writer) {
        for value in [
            self.src_x,
            self.src_y,
            self.src_width,
            self.src_height,
            self.tgt_x,
            self.tgt_y,
            self.tgt_width,
            self.tgt_height,
        ] {
            writer.put_i32(value);
        }
    }

    fn get(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(Cropping {
            src_x: reader.get_i32()?,
            src_y: reader.get_i32()?,
            src_width: reader.get_i32()?,
            src_height: reader.get_i32()?,
            tgt_x: reader.get_i32()?,
            tgt_y: reader.get_i32()?,
            tgt_width: reader.get_i32()?,
            tgt_height: reader.get_i32()?,
        })
    }
}

/// A request to the display manager. `cid` is a displayable id.
///
/// Everything but the `Get...` requests and the notification requests
/// changes what the unit shows or how; see each variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayRequest<'a> {
    /// Methods 0, 1, 2. The interface has no attributes; the provider logs
    /// an error for any.
    ClearNotification(Attributes<'a>),
    /// Method 3: define (or redefine) contexts. Whether contexts that are
    /// not in the list survive is not known; see [`declaration_with_hmi`].
    DeclareContexts(&'a [DisplayContext]),
    /// Method 4. The provider logs it as not implemented.
    FadeToOpacity {
        /// The displayable.
        cid: i32,
        /// The display.
        display_id: i32,
        /// Target opacity.
        opacity: i32,
        /// Fading time.
        fading_time: i32,
    },
    /// Method 5; answered by reply 34.
    GetBrightness {
        /// The displayable.
        cid: i32,
    },
    /// Method 6; answered by reply 35.
    GetColor {
        /// The displayable.
        cid: i32,
    },
    /// Method 7; answered by reply 36.
    GetContrast {
        /// The displayable.
        cid: i32,
    },
    /// Method 8; answered by reply 37.
    GetDisplayBrightness {
        /// The display.
        display_id: i32,
    },
    /// Method 9; answered by reply 38.
    GetDisplayPower {
        /// The display.
        display_id: i32,
    },
    /// Method 10; answered by reply 39. Changes nothing: the
    /// specification's first request to prove a connection.
    GetExtents {
        /// The displayable.
        cid: i32,
    },
    /// Method 11; answered by reply 40.
    GetTint {
        /// The displayable.
        cid: i32,
    },
    /// Method 12: keep the last composed picture on screen (inferred);
    /// answered by reply 41.
    LockDisplay {
        /// The display.
        display_id: i32,
    },
    /// Method 13.
    SetBrightness {
        /// The displayable.
        cid: i32,
        /// The value.
        value: i32,
    },
    /// Method 14.
    SetColor {
        /// The displayable.
        cid: i32,
        /// The value.
        value: i32,
    },
    /// Method 15.
    SetContrast {
        /// The displayable.
        cid: i32,
        /// The value.
        value: i32,
    },
    /// Method 16.
    SetDisplayBrightness {
        /// The display.
        display_id: i32,
        /// Brightness in percent.
        percentage: i32,
    },
    /// Method 17.
    SetFramedropMode {
        /// The displayable.
        cid: i32,
        /// The display.
        display_id: i32,
        /// Frame rate limit.
        max_fps: i32,
    },
    /// Methods 18, 19, 20. See `ClearNotification`.
    SetNotification(Attributes<'a>),
    /// Method 21. The HMI sends a percentage, 0 to 100 (inferred: 100 is
    /// opaque).
    SetOpacity {
        /// The displayable.
        cid: i32,
        /// The display.
        display_id: i32,
        /// Opacity in percent.
        opacity: i32,
    },
    /// Method 22: position of the displayable's window in display pixels.
    SetPosition {
        /// The displayable.
        cid: i32,
        /// The display.
        display_id: i32,
        /// Left edge.
        x: i32,
        /// Top edge.
        y: i32,
    },
    /// Method 23.
    SetTint {
        /// The displayable.
        cid: i32,
        /// The value.
        value: i32,
    },
    /// Method 24: make a declared context the composition of a display;
    /// answered by reply 30, or by `asyncException` with request type 1001.
    SwitchContext {
        /// The context.
        context_id: i32,
        /// The display.
        display_id: i32,
        /// An opaque number expected back in `activeContext` (the echo is
        /// inferred). The HMI always sends 0.
        session_id: i32,
    },
    /// Method 25: display power, 0 off, 1 on.
    SwitchDisplayPower {
        /// The display.
        display_id: i32,
        /// The state.
        state: i32,
    },
    /// Method 26: write a screenshot to a file on the unit.
    TakeScreenshot {
        /// The display.
        display_id: i32,
        /// The file to write.
        file_name: Option<&'a str>,
    },
    /// Method 27; answered by reply 43.
    UnlockDisplay {
        /// The display.
        display_id: i32,
    },
    /// Method 28.
    YySet {
        /// The key.
        key: Option<&'a str>,
        /// The value.
        value: Option<&'a str>,
    },
    /// Method 29. Note the argument order on the wire: display first, then
    /// displayable, unlike every other request that takes both.
    SetCropping {
        /// The display.
        display_id: i32,
        /// The displayable.
        cid: i32,
        /// The rectangles.
        cropping: Cropping,
    },
}

impl DisplayRequest<'_> {
    /// The method id and the argument bytes.
    ///
    /// # Errors
    ///
    /// [`WireError`] for a string or array too long for its length field.
    #[allow(clippy::too_many_lines)] // one arm per request of the interface
    pub fn encode(&self) -> Result<(u16, Vec<u8>), WireError> {
        let mut writer = Writer::new();
        let mut ints = |method_id: u16, values: &[i32]| {
            for value in values {
                writer.put_i32(*value);
            }
            method_id
        };
        let method_id = match *self {
            DisplayRequest::ClearNotification(attributes) => {
                return attributes.encode(
                    method::CLEAR_NOTIFICATION_ALL,
                    method::CLEAR_NOTIFICATION_LIST,
                    method::CLEAR_NOTIFICATION_ONE,
                )
            }
            DisplayRequest::SetNotification(attributes) => {
                return attributes.encode(
                    method::SET_NOTIFICATION_ALL,
                    method::SET_NOTIFICATION_LIST,
                    method::SET_NOTIFICATION_ONE,
                )
            }
            DisplayRequest::DeclareContexts(contexts) => {
                let elements: Vec<Option<DisplayContext>> =
                    contexts.iter().cloned().map(Some).collect();
                writer.put_optional_struct_var_array(Some(elements.as_slice()))?;
                method::DECLARE_CONTEXTS
            }
            DisplayRequest::FadeToOpacity {
                cid,
                display_id,
                opacity,
                fading_time,
            } => ints(
                method::FADE_TO_OPACITY,
                &[cid, display_id, opacity, fading_time],
            ),
            DisplayRequest::GetBrightness { cid } => ints(method::GET_BRIGHTNESS, &[cid]),
            DisplayRequest::GetColor { cid } => ints(method::GET_COLOR, &[cid]),
            DisplayRequest::GetContrast { cid } => ints(method::GET_CONTRAST, &[cid]),
            DisplayRequest::GetDisplayBrightness { display_id } => {
                ints(method::GET_DISPLAY_BRIGHTNESS, &[display_id])
            }
            DisplayRequest::GetDisplayPower { display_id } => {
                ints(method::GET_DISPLAY_POWER, &[display_id])
            }
            DisplayRequest::GetExtents { cid } => ints(method::GET_EXTENTS, &[cid]),
            DisplayRequest::GetTint { cid } => ints(method::GET_TINT, &[cid]),
            DisplayRequest::LockDisplay { display_id } => ints(method::LOCK_DISPLAY, &[display_id]),
            DisplayRequest::SetBrightness { cid, value } => {
                ints(method::SET_BRIGHTNESS, &[cid, value])
            }
            DisplayRequest::SetColor { cid, value } => ints(method::SET_COLOR, &[cid, value]),
            DisplayRequest::SetContrast { cid, value } => ints(method::SET_CONTRAST, &[cid, value]),
            DisplayRequest::SetDisplayBrightness {
                display_id,
                percentage,
            } => ints(method::SET_DISPLAY_BRIGHTNESS, &[display_id, percentage]),
            DisplayRequest::SetFramedropMode {
                cid,
                display_id,
                max_fps,
            } => ints(method::SET_FRAMEDROP_MODE, &[cid, display_id, max_fps]),
            DisplayRequest::SetOpacity {
                cid,
                display_id,
                opacity,
            } => ints(method::SET_OPACITY, &[cid, display_id, opacity]),
            DisplayRequest::SetPosition {
                cid,
                display_id,
                x,
                y,
            } => ints(method::SET_POSITION, &[cid, display_id, x, y]),
            DisplayRequest::SetTint { cid, value } => ints(method::SET_TINT, &[cid, value]),
            DisplayRequest::SwitchContext {
                context_id,
                display_id,
                session_id,
            } => ints(
                method::SWITCH_CONTEXT,
                &[context_id, display_id, session_id],
            ),
            DisplayRequest::SwitchDisplayPower { display_id, state } => {
                ints(method::SWITCH_DISPLAY_POWER, &[display_id, state])
            }
            DisplayRequest::TakeScreenshot {
                display_id,
                file_name,
            } => {
                writer.put_i32(display_id);
                writer.put_optional_string(file_name)?;
                method::TAKE_SCREENSHOT
            }
            DisplayRequest::UnlockDisplay { display_id } => {
                ints(method::UNLOCK_DISPLAY, &[display_id])
            }
            DisplayRequest::YySet { key, value } => {
                writer.put_optional_string(key)?;
                writer.put_optional_string(value)?;
                method::YY_SET
            }
            DisplayRequest::SetCropping {
                display_id,
                cid,
                cropping,
            } => {
                writer.put_i32(display_id);
                writer.put_i32(cid);
                cropping.put(&mut writer);
                method::SET_CROPPING
            }
        };
        Ok((method_id, writer.into_bytes()))
    }
}

/// What the display manager tells a client: one variant per reply method.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayEvent {
    /// `activeContext` (30): a context switch is done. The HMI takes every
    /// one it receives as the new state, whoever asked for the switch.
    ActiveContext {
        /// The context now active.
        context_id: i32,
        /// The display.
        display_id: i32,
        /// The session number of the `switchContext` (inferred echo).
        session_id: i32,
    },
    /// `asyncException` (31).
    AsyncException(AsyncException),
    /// `fadeComplete` (32).
    FadeComplete {
        /// The displayable.
        cid: i32,
        /// The display.
        display_id: i32,
    },
    /// `fadeStarted` (33).
    FadeStarted {
        /// The displayable.
        cid: i32,
        /// The display.
        display_id: i32,
    },
    /// `getBrightness` (34).
    Brightness {
        /// The displayable.
        cid: i32,
        /// Its brightness.
        brightness: i32,
    },
    /// `getColor` (35).
    Color {
        /// The displayable.
        cid: i32,
        /// Its colour value.
        color: i32,
    },
    /// `getContrast` (36).
    Contrast {
        /// The displayable.
        cid: i32,
        /// Its contrast.
        contrast: i32,
    },
    /// `getDisplayBrightness` (37).
    DisplayBrightness {
        /// The display.
        display_id: i32,
        /// Brightness in percent.
        percentage: i32,
    },
    /// `getDisplayPower` (38).
    DisplayPower {
        /// The display.
        display_id: i32,
        /// -1 unknown, 0 off, 1 on.
        state: i32,
    },
    /// `getExtents` (39): the pixel size of a displayable's window.
    Extents {
        /// The displayable.
        cid: i32,
        /// Width in pixels.
        width: i32,
        /// Height in pixels.
        height: i32,
    },
    /// `getTint` (40).
    Tint {
        /// The displayable.
        cid: i32,
        /// Its tint.
        tint: i32,
    },
    /// `lockDisplayResult` (41), a [`result_code`].
    LockDisplayResult(i32),
    /// `setCroppingResult` (42).
    SetCroppingResult {
        /// The display.
        display_id: i32,
        /// The displayable.
        cid: i32,
        /// The rectangles of the request.
        cropping: Cropping,
        /// A [`result_code`].
        result: i32,
    },
    /// `unlockDisplayResult` (43), a [`result_code`].
    UnlockDisplayResult(i32),
    /// `yyIndication` (44).
    YyIndication {
        /// The key.
        key: Option<String>,
        /// The value.
        value: Option<String>,
    },
}

impl DisplayEvent {
    /// Decode one call to the reply stub.
    ///
    /// # Errors
    ///
    /// [`DeliveryError::UnknownMethod`] outside 30 to 44 (the vendor reply
    /// service throws there too); [`DeliveryError::Malformed`] for short or
    /// overlong arguments.
    pub fn decode(method_id: u16, args: &[u8]) -> Result<Self, DeliveryError> {
        let pair = |build: fn(i32, i32) -> DisplayEvent| {
            decode_all(args, |reader| {
                Ok(build(reader.get_i32()?, reader.get_i32()?))
            })
        };
        match method_id {
            method::ACTIVE_CONTEXT => decode_all(args, |reader| {
                Ok(DisplayEvent::ActiveContext {
                    context_id: reader.get_i32()?,
                    display_id: reader.get_i32()?,
                    session_id: reader.get_i32()?,
                })
            }),
            method::ASYNC_EXCEPTION => {
                decode_all(args, AsyncException::get).map(DisplayEvent::AsyncException)
            }
            method::FADE_COMPLETE => {
                pair(|cid, display_id| DisplayEvent::FadeComplete { cid, display_id })
            }
            method::FADE_STARTED => {
                pair(|cid, display_id| DisplayEvent::FadeStarted { cid, display_id })
            }
            method::BRIGHTNESS => {
                pair(|cid, brightness| DisplayEvent::Brightness { cid, brightness })
            }
            method::COLOR => pair(|cid, color| DisplayEvent::Color { cid, color }),
            method::CONTRAST => pair(|cid, contrast| DisplayEvent::Contrast { cid, contrast }),
            method::DISPLAY_BRIGHTNESS => {
                pair(|display_id, percentage| DisplayEvent::DisplayBrightness {
                    display_id,
                    percentage,
                })
            }
            method::DISPLAY_POWER => {
                pair(|display_id, state| DisplayEvent::DisplayPower { display_id, state })
            }
            method::EXTENTS => decode_all(args, |reader| {
                Ok(DisplayEvent::Extents {
                    cid: reader.get_i32()?,
                    width: reader.get_i32()?,
                    height: reader.get_i32()?,
                })
            }),
            method::TINT => pair(|cid, tint| DisplayEvent::Tint { cid, tint }),
            method::LOCK_DISPLAY_RESULT => decode_all(args, |reader| {
                Ok(DisplayEvent::LockDisplayResult(reader.get_i32()?))
            }),
            method::SET_CROPPING_RESULT => decode_all(args, |reader| {
                Ok(DisplayEvent::SetCroppingResult {
                    display_id: reader.get_i32()?,
                    cid: reader.get_i32()?,
                    cropping: Cropping::get(reader)?,
                    result: reader.get_i32()?,
                })
            }),
            method::UNLOCK_DISPLAY_RESULT => decode_all(args, |reader| {
                Ok(DisplayEvent::UnlockDisplayResult(reader.get_i32()?))
            }),
            method::YY_INDICATION => decode_all(args, |reader| {
                Ok(DisplayEvent::YyIndication {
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
pub struct DisplayManagementInterface;

impl DsiInterface for DisplayManagementInterface {
    const NAME: &'static str = "dsi.displaymanagement.DSIDisplayManagement";
    const REQUEST_UUID: Uuid = REQUEST_UUID;
    const REQUEST_INTERFACE_KEY: Uuid = REQUEST_INTERFACE_KEY;
    const REPLY_UUID: Uuid = REPLY_UUID;
    const REPLY_INTERFACE_KEY: Uuid = REPLY_INTERFACE_KEY;
    type Event = DisplayEvent;

    fn decode_event(method_id: u16, args: &[u8]) -> Result<DisplayEvent, DeliveryError> {
        DisplayEvent::decode(method_id, args)
    }
}

/// A client of the display manager.
pub type DisplayManagement = DsiClient<DisplayManagementInterface>;

impl DsiClient<DisplayManagementInterface> {
    /// Send any request.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn request(&self, request: &DisplayRequest<'_>) -> Result<(), LinkError> {
        self.send(request.encode())
    }

    /// `declareContexts`: bind context ids to displayable lists. CHANGES
    /// the display manager's context table.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn declare_contexts(&self, contexts: &[DisplayContext]) -> Result<(), LinkError> {
        self.request(&DisplayRequest::DeclareContexts(contexts))
    }

    /// `switchContext`: CHANGES what the display shows. The answer is
    /// [`DisplayEvent::ActiveContext`].
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn switch_context(
        &self,
        context_id: i32,
        display_id: i32,
        session_id: i32,
    ) -> Result<(), LinkError> {
        self.request(&DisplayRequest::SwitchContext {
            context_id,
            display_id,
            session_id,
        })
    }

    /// `setOpacity`: CHANGES the opacity of a displayable (percent).
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn set_opacity(&self, cid: i32, display_id: i32, opacity: i32) -> Result<(), LinkError> {
        self.request(&DisplayRequest::SetOpacity {
            cid,
            display_id,
            opacity,
        })
    }

    /// `setPosition`: CHANGES the position of a displayable's window.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn set_position(&self, cid: i32, display_id: i32, x: i32, y: i32) -> Result<(), LinkError> {
        self.request(&DisplayRequest::SetPosition {
            cid,
            display_id,
            x,
            y,
        })
    }

    /// `getExtents`: ask for the size of a displayable's window. Changes
    /// nothing. The answer is [`DisplayEvent::Extents`].
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn get_extents(&self, cid: i32) -> Result<(), LinkError> {
        self.request(&DisplayRequest::GetExtents { cid })
    }

    /// `lockDisplay`: CHANGES the display to hold its picture. The answer
    /// is [`DisplayEvent::LockDisplayResult`]. Not needed for a switch
    /// between contexts of the HMI layer.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn lock_display(&self, display_id: i32) -> Result<(), LinkError> {
        self.request(&DisplayRequest::LockDisplay { display_id })
    }

    /// `unlockDisplay`: release a lock. The answer is
    /// [`DisplayEvent::UnlockDisplayResult`].
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn unlock_display(&self, display_id: i32) -> Result<(), LinkError> {
        self.request(&DisplayRequest::UnlockDisplay { display_id })
    }
}
