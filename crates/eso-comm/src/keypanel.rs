//! `DSIKeyPanel` 2.4.13: keys, rotary encoders and touch gestures
//! (specification section 5.1).
//!
//! The key-panel service reports what the user does on the face plate, the
//! steering wheel and the touch screen as attribute updates. A client
//! subscribes with `setNotification` and then only listens: no update is
//! acknowledged, and the service cannot know that a client used an event,
//! so the HMI keeps reacting to the same touches and keys.
//!
//! For a listener beside the HMI the specification's minimum is
//! [`DsiClient::subscribe_input`]: the array form of `setNotification` with
//! key, encoder and gesture. The other requests change settings that are
//! per keyboard and not per client; see [`KeyPanelRequest`].
//!
//! Not known from a unit (specification 5.1.6): whether the service keeps
//! subscriptions per client, what the first update after a subscription
//! holds, the real coordinate range, which keyboard and key ids the face
//! plate reports, and the gesture stream of one touch.

use crate::dsi::{decode_all, AsyncException, Attributes, DsiClient, DsiInterface, Validity};
use crate::link::{DeliveryError, LinkError};
use crate::wire::{Uuid, WireError, Writer};

/// UUID of the request interface (`DSIKeyPanel.IPL_COMM_UUID`).
pub const REQUEST_UUID: Uuid = Uuid::from_text("beff9a63-a8c2-503f-8909-dd7157fda6dc");
/// Interface key of the request interface.
pub const REQUEST_INTERFACE_KEY: Uuid = Uuid::from_text("8ca4ecc9-9cce-5625-9341-1d7fb0c51c2a");
/// UUID of the reply interface (`DSIKeyPanelReply.IPL_COMM_UUID`).
pub const REPLY_UUID: Uuid = Uuid::from_text("5ff7918a-abb4-545e-9661-bdbeef142ed1");
/// Interface key of the reply interface.
pub const REPLY_INTERFACE_KEY: Uuid = Uuid::from_text("91ce2fb6-c5e8-57e8-86d0-19732582d5b7");
/// The instance number the HMI uses, and the only one it accepts.
pub const INSTANCE: u32 = 0;

/// Method ids. Requests and replies share the index space 0 to 26.
pub mod method {
    /// Reply: `asyncException(errorCode, errorMsg, requestType)`.
    pub const ASYNC_EXCEPTION: u16 = 0;
    /// Request: `clearNotification()`.
    pub const CLEAR_NOTIFICATION_ALL: u16 = 1;
    /// Request: `clearNotification(int[] attributes)`.
    pub const CLEAR_NOTIFICATION_LIST: u16 = 2;
    /// Request: `clearNotification(int attribute)`.
    pub const CLEAR_NOTIFICATION_ONE: u16 = 3;
    /// Reply: `genericSettingResponse(keyboardID, key, value)`.
    pub const GENERIC_SETTING_RESPONSE: u16 = 4;
    /// Reply: `lastKey(keyboardID, keyID, keyState)`.
    pub const LAST_KEY: u16 = 5;
    /// Request: `requestGenericSetting(keyboardID, key)`.
    pub const REQUEST_GENERIC_SETTING: u16 = 6;
    /// Request: `requestLastKey(keyboardID)`.
    pub const REQUEST_LAST_KEY: u16 = 7;
    /// Request: `resetDevice(keyboardID)`.
    pub const RESET_DEVICE: u16 = 8;
    /// Request: `setGenericSetting(keyboardID, key, value)`.
    pub const SET_GENERIC_SETTING: u16 = 9;
    /// Request: `setIllumination(keyboardID, keyID, illuminationMode)`.
    pub const SET_ILLUMINATION: u16 = 10;
    /// Request: `setNotification()`.
    pub const SET_NOTIFICATION_ALL: u16 = 11;
    /// Request: `setNotification(int[] attributes)`.
    pub const SET_NOTIFICATION_LIST: u16 = 12;
    /// Request: `setNotification(int attribute)`.
    pub const SET_NOTIFICATION_ONE: u16 = 13;
    /// Request: `setRecognizerLanguage(keyboardID, language)`.
    pub const SET_RECOGNIZER_LANGUAGE: u16 = 14;
    /// Request: `setRecognizerMode(keyboardID, recognizerMode)`.
    pub const SET_RECOGNIZER_MODE: u16 = 15;
    /// Request: `setTMDisplayState(displayState)`.
    pub const SET_TM_DISPLAY_STATE: u16 = 16;
    /// Reply: `updateCharacterEvent(keyboardID, recognizedCharacters, validFlag)`.
    pub const UPDATE_CHARACTER_EVENT: u16 = 17;
    /// Reply: `updateDisplayTurnMechStatus(displayTurnMechStatus, validFlag)`.
    pub const UPDATE_DISPLAY_TURN_MECH_STATUS: u16 = 18;
    /// Reply: `updateEncoder(keyboardID, keyID, incrementCount, validFlag)`.
    pub const UPDATE_ENCODER: u16 = 19;
    /// Reply: `updateGesture(keyboardID, gestureId, x, y, par1, par2, par3, validFlag)`.
    pub const UPDATE_GESTURE: u16 = 20;
    /// Reply: `updateKey(keyboardID, keyID, keyState, validFlag)`.
    pub const UPDATE_KEY: u16 = 21;
    /// Reply: `updateProximity(keyboardID, distance, validFlag)`.
    pub const UPDATE_PROXIMITY: u16 = 22;
    /// Reply: `updateRecognizerLanguage(keyboardID, language, validFlag)`.
    pub const UPDATE_RECOGNIZER_LANGUAGE: u16 = 23;
    /// Reply: `updateRecognizerMode(keyboardID, recognizerMode, validFlag)`.
    pub const UPDATE_RECOGNIZER_MODE: u16 = 24;
    /// Reply: `yyIndication(key, value)`.
    pub const YY_INDICATION: u16 = 25;
    /// Request: `yySet(key, value)`.
    pub const YY_SET: u16 = 26;
}

/// Notification attribute ids (`ATTR_` constants).
pub mod attribute {
    /// Keys; updates arrive as `updateKey`.
    pub const KEY: i32 = 1;
    /// Rotary encoders; `updateEncoder`.
    pub const ENCODER: i32 = 2;
    /// Display turn mechanism; `updateDisplayTurnMechStatus`. The HMI does
    /// not subscribe it.
    pub const DISPLAY_TURN_MECH_STATUS: i32 = 7;
    /// Handwriting recognizer language; `updateRecognizerLanguage`.
    pub const RECOGNIZER_LANGUAGE: i32 = 8;
    /// Handwriting recognizer mode; `updateRecognizerMode`.
    pub const RECOGNIZER_MODE: i32 = 9;
    /// Recognized characters; `updateCharacterEvent`.
    pub const CHARACTER_EVENT: i32 = 12;
    /// Touch gestures; `updateGesture`.
    pub const GESTURE: i32 = 13;
    /// Hand proximity; `updateProximity`.
    pub const PROXIMITY: i32 = 18;
    /// The three attributes of user input, in the order the specification
    /// gives for a listener: key, encoder, gesture.
    pub const INPUT: [i32; 3] = [KEY, ENCODER, GESTURE];
}

/// Keyboard (panel) ids, the first argument of most updates (`KBD_`).
/// Expected on this unit, not observed: face plate 1, steering wheel 4 or
/// 8, touch screen 13.
pub mod keyboard {
    /// `KBD_INVALID`.
    pub const INVALID: i32 = 0;
    /// `KBD_FCC`: the face plate (expected for the unit's hard keys).
    pub const FCC: i32 = 1;
    /// `KBD_FLC`.
    pub const FLC: i32 = 2;
    /// `KBD_FRC`.
    pub const FRC: i32 = 3;
    /// `KBD_MFW`: multi-function steering wheel.
    pub const MFW: i32 = 4;
    /// `KBD_JOY_STICK`.
    pub const JOY_STICK: i32 = 5;
    /// `KBD_JOY_STICK_LC`.
    pub const JOY_STICK_LC: i32 = 6;
    /// `KBD_JOY_STICK_RC`.
    pub const JOY_STICK_RC: i32 = 7;
    /// `KBD_MFW_3GP`: multi-function steering wheel, later variant.
    pub const MFW_3GP: i32 = 8;
    /// `KBD_TOUCHPAD`.
    pub const TOUCHPAD: i32 = 9;
    /// `KBD_REMOTE_FRONT`.
    pub const REMOTE_FRONT: i32 = 10;
    /// `KBD_REMOTE_LEFT`.
    pub const REMOTE_LEFT: i32 = 11;
    /// `KBD_REMOTE_RIGHT`.
    pub const REMOTE_RIGHT: i32 = 12;
    /// `KBD_TOUCHSCREEN_FRONT`: the touch screen (expected for gestures).
    pub const TOUCHSCREEN_FRONT: i32 = 13;
    /// `KBD_TOUCHSCREEN_REAR_LEFT`.
    pub const TOUCHSCREEN_REAR_LEFT: i32 = 14;
    /// `KBD_TOUCHSCREEN_REAR_RIGHT`.
    pub const TOUCHSCREEN_REAR_RIGHT: i32 = 15;
}

/// Gesture ids of `updateGesture` (`GESTURE_`).
///
/// One touch, as the HMI's logic assumes it: `PRESS`, then any number of
/// `DRAG`, `FLICK` or two-finger gestures, then `RELEASE` or `TAP` (`TAP`
/// in place of `RELEASE` for a short touch). There is no pointer id and no
/// finger count; one-finger and two-finger input are different gesture ids.
pub mod gesture {
    /// Logged only by the HMI.
    pub const UNKNOWN: i32 = 0;
    /// A short touch ended at x, y. `par1` is passed on by the HMI and
    /// compared with 2 for a double click (inferred: a tap count).
    pub const TAP: i32 = 1;
    /// Defined, but the HMI has no case for it.
    pub const DOUBLETAP: i32 = 2;
    /// The finger left the screen at x, y.
    pub const RELEASE: i32 = 3;
    /// The finger touched the screen at x, y.
    pub const PRESS: i32 = 4;
    /// The finger moved to x, y; `par1` and `par2` are cut to a signed byte
    /// by the HMI (inferred: the movement since the previous event).
    pub const DRAG: i32 = 5;
    /// A flick at x, y; `par1`, `par2` as for `DRAG`.
    pub const FLICK: i32 = 6;
    /// Rotation: the angle is `par1 | (par2 << 8)`, signed 16 bits; x and y
    /// are not used.
    pub const ROTATE: i32 = 7;
    /// A second finger went down; `par3` is the finger distance (the HMI
    /// multiplies it by 4).
    pub const PRESS2: i32 = 8;
    /// Two fingers moved; `par3` as for `PRESS2`.
    pub const DRAG2: i32 = 9;
    /// A two-finger flick; `par3` as for `PRESS2`.
    pub const FLICK2: i32 = 10;
    /// A pinch; `par1` is passed on, `par3` is the finger distance.
    pub const ZOOM: i32 = 11;
    /// A long touch; counts as the end of the touch.
    pub const RIGHTCLICK: i32 = 12;
    /// No vendor constant has this value; the HMI maps it to its mouse
    /// position event.
    pub const MOUSE_POSITION: i32 = 99;
}

/// Key states of `updateKey` (`KST_`). There is no repeat state; the HMI
/// times long presses itself from `PRESSED` and `RELEASED`.
pub mod key_state {
    /// The key went up.
    pub const RELEASED: i32 = 0;
    /// The key went down.
    pub const PRESSED: i32 = 1;
    /// Used by the HMI only for the push-to-talk key.
    pub const DOUBLEPRESSED: i32 = 2;
    /// Marks the key so that the HMI reports its release as "long".
    pub const LONGPRESSED: i32 = 3;
    /// As `LONGPRESSED`.
    pub const LONGPRESSED2: i32 = 4;
    /// As `LONGPRESSED`.
    pub const LONGPRESSED3: i32 = 5;
    /// No HMI mapping.
    pub const APPROACHED: i32 = 6;
    /// No HMI mapping.
    pub const ABANDONED: i32 = 7;
    /// No HMI mapping.
    pub const MOVED: i32 = 8;
}

/// Key ids of `updateKey` and encoder ids of `updateEncoder` (`KEY_`).
/// Values 18 to 22 are not defined.
pub mod key {
    /// `KEY_INVALID`.
    pub const INVALID: i32 = 0;
    /// `KEY_MED`: media.
    pub const MED: i32 = 1;
    /// `KEY_MAIL`.
    pub const MAIL: i32 = 2;
    /// `KEY_TEL`: phone.
    pub const TEL: i32 = 3;
    /// `KEY_NAV`: navigation.
    pub const NAV: i32 = 4;
    /// `KEY_TRAFFIC`.
    pub const TRAFFIC: i32 = 5;
    /// `KEY_CAR`.
    pub const CAR: i32 = 6;
    /// `KEY_SET`: setup.
    pub const SET: i32 = 7;
    /// `KEY_SK_NW`.
    pub const SK_NW: i32 = 8;
    /// `KEY_SK_SW`.
    pub const SK_SW: i32 = 9;
    /// `KEY_PREV`: previous track.
    pub const PREV: i32 = 10;
    /// `KEY_SK_NE`.
    pub const SK_NE: i32 = 11;
    /// `KEY_SK_SE`.
    pub const SK_SE: i32 = 12;
    /// `KEY_BACK`. The HMI does nothing for it.
    pub const BACK: i32 = 13;
    /// `KEY_NEXT`: next track.
    pub const NEXT: i32 = 14;
    /// `KEY_TUN`: radio.
    pub const TUN: i32 = 15;
    /// `KEY_DDS`: the menu rotary, as key (push) and as encoder (turn).
    pub const DDS: i32 = 16;
    /// `KEY_VOL`: the volume knob, as key (push) and as encoder (turn).
    pub const VOL: i32 = 17;
    /// `KEY_JOYSTICK_M`.
    pub const JOYSTICK_M: i32 = 23;
    /// `KEY_JOYSTICK_N`.
    pub const JOYSTICK_N: i32 = 24;
    /// `KEY_JOYSTICK_NE`.
    pub const JOYSTICK_NE: i32 = 25;
    /// `KEY_JOYSTICK_E`.
    pub const JOYSTICK_E: i32 = 26;
    /// `KEY_JOYSTICK_SE`.
    pub const JOYSTICK_SE: i32 = 27;
    /// `KEY_JOYSTICK_S`.
    pub const JOYSTICK_S: i32 = 28;
    /// `KEY_JOYSTICK_SW`.
    pub const JOYSTICK_SW: i32 = 29;
    /// `KEY_JOYSTICK_W`.
    pub const JOYSTICK_W: i32 = 30;
    /// `KEY_JOYSTICK_NW`.
    pub const JOYSTICK_NW: i32 = 31;
    /// `KEY_EJECT`.
    pub const EJECT: i32 = 32;
    /// `KEY_DISPLAY_KEY`.
    pub const DISPLAY_KEY: i32 = 33;
    /// `KEY_MFW_NO_KEY`.
    pub const MFW_NO_KEY: i32 = 34;
    /// `KEY_MFW_MENU`.
    pub const MFW_MENU: i32 = 35;
    /// `KEY_MFW_ARROW_RIGHT`.
    pub const MFW_ARROW_RIGHT: i32 = 36;
    /// `KEY_MFW_ARROW_LEFT`.
    pub const MFW_ARROW_LEFT: i32 = 37;
    /// `KEY_MFW_UP`.
    pub const MFW_UP: i32 = 38;
    /// `KEY_MFW_DOWN`.
    pub const MFW_DOWN: i32 = 39;
    /// `KEY_MFW_ROLLER_LEFT`.
    pub const MFW_ROLLER_LEFT: i32 = 40;
    /// `KEY_MFW_CANCEL`.
    pub const MFW_CANCEL: i32 = 41;
    /// `KEY_MFW_VOLUME_UP`.
    pub const MFW_VOLUME_UP: i32 = 42;
    /// `KEY_MFW_VOLUME_DOWN`.
    pub const MFW_VOLUME_DOWN: i32 = 43;
    /// `KEY_MFW_ROLLER_RIGHT`: also an encoder id (steering wheel volume).
    pub const MFW_ROLLER_RIGHT: i32 = 44;
    /// `KEY_MFW_AUDIOSOURCE`.
    pub const MFW_AUDIOSOURCE: i32 = 45;
    /// `KEY_MFW_ARROW_A_UP`.
    pub const MFW_ARROW_A_UP: i32 = 46;
    /// `KEY_MFW_ARROW_A_DOWN`.
    pub const MFW_ARROW_A_DOWN: i32 = 47;
    /// `KEY_MFW_ARROW_B_UP`.
    pub const MFW_ARROW_B_UP: i32 = 48;
    /// `KEY_MFW_ARROW_B_DOWN`.
    pub const MFW_ARROW_B_DOWN: i32 = 49;
    /// `KEY_MFW_PTT_ON`: push to talk.
    pub const MFW_PTT_ON: i32 = 50;
    /// `KEY_MFW_PTT_CANCEL`.
    pub const MFW_PTT_CANCEL: i32 = 51;
    /// `KEY_MFW_INFO`.
    pub const MFW_INFO: i32 = 52;
    /// `KEY_MFW_HOOK`.
    pub const MFW_HOOK: i32 = 53;
    /// `KEY_MFW_HANGUP`.
    pub const MFW_HANGUP: i32 = 54;
    /// `KEY_MFW_OFFHOOK`.
    pub const MFW_OFFHOOK: i32 = 55;
    /// `KEY_MFW_LIGHT`.
    pub const MFW_LIGHT: i32 = 56;
    /// `KEY_MFW_MUTE`.
    pub const MFW_MUTE: i32 = 57;
    /// `KEY_MFW_JOKER1`.
    pub const MFW_JOKER1: i32 = 58;
    /// `KEY_MFW_JOKER2`.
    pub const MFW_JOKER2: i32 = 59;
    /// `KEY_MFW_INIT`.
    pub const MFW_INIT: i32 = 60;
    /// `KEY_NUM_1`.
    pub const NUM_1: i32 = 61;
    /// `KEY_NUM_2`.
    pub const NUM_2: i32 = 62;
    /// `KEY_NUM_3`.
    pub const NUM_3: i32 = 63;
    /// `KEY_NUM_4`.
    pub const NUM_4: i32 = 64;
    /// `KEY_NUM_5`.
    pub const NUM_5: i32 = 65;
    /// `KEY_NUM_6`.
    pub const NUM_6: i32 = 66;
    /// `KEY_DISPLAY_2_KEY`.
    pub const DISPLAY_2_KEY: i32 = 67;
    /// `KEY_DRIVE_SELECT`.
    pub const DRIVE_SELECT: i32 = 68;
    /// `KEY_EMERGENCY_CALL_1`.
    pub const EMERGENCY_CALL_1: i32 = 69;
    /// `KEY_EMERGENCY_CALL_2`.
    pub const EMERGENCY_CALL_2: i32 = 70;
    /// `KEY_TP_ILLU_PRESET_KEYS`.
    pub const TP_ILLU_PRESET_KEYS: i32 = 71;
    /// `KEY_TP_ILLU_MAP_SCROLL_BUTTON`.
    pub const TP_ILLU_MAP_SCROLL_BUTTON: i32 = 72;
    /// `KEY_TP_ILLU_MAP_RETURN_BUTTON`.
    pub const TP_ILLU_MAP_RETURN_BUTTON: i32 = 73;
    /// `KEY_TP_ILLU_BORDERS`.
    pub const TP_ILLU_BORDERS: i32 = 74;
    /// `KEY_TP_ILLU_HANDWRITING_SYMBOL`.
    pub const TP_ILLU_HANDWRITING_SYMBOL: i32 = 75;
    /// `KEY_TP_ENCODER_X`.
    pub const TP_ENCODER_X: i32 = 76;
    /// `KEY_TP_ENCODER_Y`.
    pub const TP_ENCODER_Y: i32 = 77;
    /// `KEY_MENU`. The only one of home, back and menu the HMI maps.
    pub const MENU: i32 = 78;
    /// `KEY_CLIMATE`.
    pub const CLIMATE: i32 = 79;
    /// `KEY_THREE_BA_1`.
    pub const THREE_BA_1: i32 = 80;
    /// `KEY_THREE_BA_2`.
    pub const THREE_BA_2: i32 = 81;
    /// `KEY_THREE_BA_3`.
    pub const THREE_BA_3: i32 = 82;
    /// `KEY_TOUCHPANEL_GENERAL`. The HMI ignores it completely.
    pub const TOUCHPANEL_GENERAL: i32 = 83;
    /// `KEY_TIPDSIPLAYACTIVE` (the spelling in the image).
    pub const TIPDSIPLAYACTIVE: i32 = 84;
    /// `KEY_NAME`.
    pub const NAME: i32 = 85;
    /// `KEY_TONE`.
    pub const TONE: i32 = 86;
    /// `KEY_TP`.
    pub const TP: i32 = 87;
    /// `KEY_MUTE`.
    pub const MUTE: i32 = 88;
    /// `KEY_TPEG`.
    pub const TPEG: i32 = 89;
    /// `KEY_SAT`.
    pub const SAT: i32 = 90;
    /// `KEY_TI`.
    pub const TI: i32 = 91;
    /// `KEY_SYSTEM`.
    pub const SYSTEM: i32 = 92;
    /// `KEY_DMB`.
    pub const DMB: i32 = 93;
    /// `KEY_ROOF_1`.
    pub const ROOF_1: i32 = 94;
    /// `KEY_ROOF_2`.
    pub const ROOF_2: i32 = 95;
    /// `KEY_ROOF_3`.
    pub const ROOF_3: i32 = 96;
    /// `KEY_EAST`.
    pub const EAST: i32 = 97;
    /// `KEY_WEST`.
    pub const WEST: i32 = 98;
}

/// Generic setting keys of the touch screen
/// (`GENERICSETTING_TOUCHSCREEN_`), for `setGenericSetting` and
/// `requestGenericSetting`.
pub mod generic_setting {
    /// Click time.
    pub const TOUCHSCREEN_CLICKTIME: i32 = 101;
    /// Drag step.
    pub const TOUCHSCREEN_DRAGSTEP: i32 = 102;
    /// Flick step.
    pub const TOUCHSCREEN_FLICKSTEP: i32 = 103;
    /// Multi-click step.
    pub const TOUCHSCREEN_MCLICKSTEP: i32 = 104;
    /// Multi-click time.
    pub const TOUCHSCREEN_MCLICKTIME: i32 = 105;
    /// Rotate step.
    pub const TOUCHSCREEN_ROTATESTEP: i32 = 106;
    /// Right-click duration.
    pub const TOUCHSCREEN_RIGHTCLICKDURATION: i32 = 107;
    /// Zoom step.
    pub const TOUCHSCREEN_ZOOMSTEP: i32 = 108;
    /// The gesture feature mask ([`super::gesture_feature`] bits). The HMI
    /// sets 255 on this unit for keyboards 13 and 1.
    pub const TOUCHSCREEN_FEATURES_ACTIVE: i32 = 109;
}

/// Bits of generic setting 109 (`GCV_`): which gestures the service
/// generates. Press, release and tap have no bit.
pub mod gesture_feature {
    /// Drag.
    pub const DRAG: i32 = 1;
    /// Flick.
    pub const FLICK: i32 = 2;
    /// Rotate.
    pub const ROTATE: i32 = 4;
    /// Second-finger press.
    pub const PRESS2: i32 = 8;
    /// Two-finger drag.
    pub const DRAG2: i32 = 16;
    /// Two-finger flick.
    pub const FLICK2: i32 = 32;
    /// Zoom.
    pub const ZOOM: i32 = 64;
    /// Right click (long touch).
    pub const RIGHTCLICK: i32 = 128;
}

/// The `requestType` values of `asyncException` (`RT_`) and the two `RP_`
/// numbers of the same family.
pub mod request_type {
    /// `RT_SETILLUMINATION`.
    pub const SET_ILLUMINATION: i32 = 1000;
    /// `RT_SETTMDISPLAYSTATE`.
    pub const SET_TM_DISPLAY_STATE: i32 = 1002;
    /// `RT_SETRECOGNIZERLANGUAGE`.
    pub const SET_RECOGNIZER_LANGUAGE: i32 = 1003;
    /// `RT_SETRECOGNIZERMODE`.
    pub const SET_RECOGNIZER_MODE: i32 = 1004;
    /// `RT_SETGENERICSETTING`.
    pub const SET_GENERIC_SETTING: i32 = 1005;
    /// `RT_RESETDEVICE`.
    pub const RESET_DEVICE: i32 = 1006;
    /// `RT_REQUESTGENERICSETTING`.
    pub const REQUEST_GENERIC_SETTING: i32 = 1009;
    /// `RT_REQUESTLASTKEY`.
    pub const REQUEST_LAST_KEY: i32 = 1010;
    /// `RP_GENERICSETTINGRESPONSE`.
    pub const GENERIC_SETTING_RESPONSE: i32 = 2000;
    /// `RP_LASTKEY`.
    pub const LAST_KEY: i32 = 2001;
}

/// A request to the key-panel service.
///
/// Only the notification requests are without effect on other clients.
/// `SetGenericSetting`, `SetIllumination`, `SetRecognizerLanguage`,
/// `SetRecognizerMode`, `SetTmDisplayState` and `ResetDevice` change state
/// that is per keyboard, not per client: another gesture mask removes
/// gestures the HMI needs, recognizer mode 12 on the touch screen turns
/// touches into characters, and the effect of the last two on the panel is
/// unknown. A client beside the HMI should send none of them. The HMI
/// itself never sends `ClearNotification` in the no-argument form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPanelRequest<'a> {
    /// Methods 1, 2, 3.
    ClearNotification(Attributes<'a>),
    /// Method 6; answered by `genericSettingResponse`.
    RequestGenericSetting {
        /// The keyboard.
        keyboard_id: i32,
        /// The setting key.
        key: i32,
    },
    /// Method 7; answered by `lastKey`.
    RequestLastKey {
        /// The keyboard.
        keyboard_id: i32,
    },
    /// Method 8.
    ResetDevice {
        /// The keyboard.
        keyboard_id: i32,
    },
    /// Method 9.
    SetGenericSetting {
        /// The keyboard.
        keyboard_id: i32,
        /// The setting key.
        key: i32,
        /// The new value.
        value: i32,
    },
    /// Method 10.
    SetIllumination {
        /// The keyboard.
        keyboard_id: i32,
        /// The key to light.
        key_id: i32,
        /// 0 off, 1 on, 2 slow, 3 normal, 4 fast flashing.
        illumination_mode: i32,
    },
    /// Methods 11, 12, 13.
    SetNotification(Attributes<'a>),
    /// Method 14.
    SetRecognizerLanguage {
        /// The keyboard.
        keyboard_id: i32,
        /// The language, for example `de_DE`.
        language: Option<&'a str>,
    },
    /// Method 15.
    SetRecognizerMode {
        /// The keyboard.
        keyboard_id: i32,
        /// A `RECOGNIZERMODE_` value.
        recognizer_mode: i32,
    },
    /// Method 16.
    SetTmDisplayState(bool),
    /// Method 26.
    YySet {
        /// The key.
        key: Option<&'a str>,
        /// The value.
        value: Option<&'a str>,
    },
}

impl KeyPanelRequest<'_> {
    /// The method id and the argument bytes.
    ///
    /// # Errors
    ///
    /// [`WireError`] for a string or array too long for its length field.
    pub fn encode(&self) -> Result<(u16, Vec<u8>), WireError> {
        let mut writer = Writer::new();
        let method_id = match *self {
            KeyPanelRequest::ClearNotification(attributes) => {
                return attributes.encode(
                    method::CLEAR_NOTIFICATION_ALL,
                    method::CLEAR_NOTIFICATION_LIST,
                    method::CLEAR_NOTIFICATION_ONE,
                )
            }
            KeyPanelRequest::SetNotification(attributes) => {
                return attributes.encode(
                    method::SET_NOTIFICATION_ALL,
                    method::SET_NOTIFICATION_LIST,
                    method::SET_NOTIFICATION_ONE,
                )
            }
            KeyPanelRequest::RequestGenericSetting { keyboard_id, key } => {
                writer.put_i32(keyboard_id);
                writer.put_i32(key);
                method::REQUEST_GENERIC_SETTING
            }
            KeyPanelRequest::RequestLastKey { keyboard_id } => {
                writer.put_i32(keyboard_id);
                method::REQUEST_LAST_KEY
            }
            KeyPanelRequest::ResetDevice { keyboard_id } => {
                writer.put_i32(keyboard_id);
                method::RESET_DEVICE
            }
            KeyPanelRequest::SetGenericSetting {
                keyboard_id,
                key,
                value,
            } => {
                writer.put_i32(keyboard_id);
                writer.put_i32(key);
                writer.put_i32(value);
                method::SET_GENERIC_SETTING
            }
            KeyPanelRequest::SetIllumination {
                keyboard_id,
                key_id,
                illumination_mode,
            } => {
                writer.put_i32(keyboard_id);
                writer.put_i32(key_id);
                writer.put_i32(illumination_mode);
                method::SET_ILLUMINATION
            }
            KeyPanelRequest::SetRecognizerLanguage {
                keyboard_id,
                language,
            } => {
                writer.put_i32(keyboard_id);
                writer.put_optional_string(language)?;
                method::SET_RECOGNIZER_LANGUAGE
            }
            KeyPanelRequest::SetRecognizerMode {
                keyboard_id,
                recognizer_mode,
            } => {
                writer.put_i32(keyboard_id);
                writer.put_i32(recognizer_mode);
                method::SET_RECOGNIZER_MODE
            }
            KeyPanelRequest::SetTmDisplayState(display_state) => {
                writer.put_bool(display_state);
                method::SET_TM_DISPLAY_STATE
            }
            KeyPanelRequest::YySet { key, value } => {
                writer.put_optional_string(key)?;
                writer.put_optional_string(value)?;
                method::YY_SET
            }
        };
        Ok((method_id, writer.into_bytes()))
    }
}

/// What the key-panel service tells a client: one variant per reply method.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyPanelEvent {
    /// `updateKey` (21): a key changed state.
    Key {
        /// The panel ([`keyboard`]).
        keyboard_id: i32,
        /// The key ([`key`]).
        key_id: i32,
        /// The state ([`key_state`]).
        state: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateEncoder` (19): a rotary control turned.
    Encoder {
        /// The panel ([`keyboard`]).
        keyboard_id: i32,
        /// Which encoder: [`key::DDS`], [`key::VOL`] or
        /// [`key::MFW_ROLLER_RIGHT`].
        key_id: i32,
        /// Signed detents since the last update. Positive is "right" for
        /// the HMI (inferred: clockwise).
        increment: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateGesture` (20): a touch gesture.
    Gesture {
        /// The panel ([`keyboard`]); expected 13, not evaluated by the HMI.
        keyboard_id: i32,
        /// The gesture ([`gesture`]).
        gesture_id: i32,
        /// Horizontal position in HMI screen pixels (800 wide; origin
        /// expected top left, not stated in code).
        x: i32,
        /// Vertical position in HMI screen pixels (480 high).
        y: i32,
        /// Per gesture, see [`gesture`].
        par1: i32,
        /// Per gesture, see [`gesture`].
        par2: i32,
        /// Per gesture, see [`gesture`].
        par3: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateProximity` (22): a hand is near (`distance > 0`) or not.
    Proximity {
        /// The panel.
        keyboard_id: i32,
        /// The distance value.
        distance: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateCharacterEvent` (17): handwriting recognition output.
    CharacterEvent {
        /// The panel.
        keyboard_id: i32,
        /// The recognized characters.
        recognized_characters: Option<String>,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateDisplayTurnMechStatus` (18).
    DisplayTurnMechStatus {
        /// 0 closed, 1 open, 2 not in end position, 3 closing, 4 opening,
        /// 5 service position.
        status: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateRecognizerLanguage` (23).
    RecognizerLanguage {
        /// The panel.
        keyboard_id: i32,
        /// The language.
        language: Option<String>,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `updateRecognizerMode` (24).
    RecognizerMode {
        /// The panel.
        keyboard_id: i32,
        /// The mode.
        recognizer_mode: i32,
        /// Validity and confirmation bit.
        validity: Validity,
    },
    /// `genericSettingResponse` (4): the answer to `requestGenericSetting`.
    GenericSettingResponse {
        /// The panel.
        keyboard_id: i32,
        /// The setting key.
        key: i32,
        /// Its value.
        value: i32,
    },
    /// `lastKey` (5): the answer to `requestLastKey`.
    LastKey {
        /// The panel.
        keyboard_id: i32,
        /// The key.
        key_id: i32,
        /// Its state.
        state: i32,
    },
    /// `asyncException` (0).
    AsyncException(AsyncException),
    /// `yyIndication` (25).
    YyIndication {
        /// The key.
        key: Option<String>,
        /// The value.
        value: Option<String>,
    },
}

impl KeyPanelEvent {
    /// Decode one call to the reply stub.
    ///
    /// # Errors
    ///
    /// [`DeliveryError::UnknownMethod`] for the request ids and everything
    /// above 25 (the vendor reply service throws for the same ids);
    /// [`DeliveryError::Malformed`] for short or overlong arguments.
    pub fn decode(method_id: u16, args: &[u8]) -> Result<Self, DeliveryError> {
        match method_id {
            method::ASYNC_EXCEPTION => {
                decode_all(args, AsyncException::get).map(KeyPanelEvent::AsyncException)
            }
            method::GENERIC_SETTING_RESPONSE => decode_all(args, |reader| {
                Ok(KeyPanelEvent::GenericSettingResponse {
                    keyboard_id: reader.get_i32()?,
                    key: reader.get_i32()?,
                    value: reader.get_i32()?,
                })
            }),
            method::LAST_KEY => decode_all(args, |reader| {
                Ok(KeyPanelEvent::LastKey {
                    keyboard_id: reader.get_i32()?,
                    key_id: reader.get_i32()?,
                    state: reader.get_i32()?,
                })
            }),
            method::UPDATE_CHARACTER_EVENT => decode_all(args, |reader| {
                Ok(KeyPanelEvent::CharacterEvent {
                    keyboard_id: reader.get_i32()?,
                    recognized_characters: reader.get_optional_string()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_DISPLAY_TURN_MECH_STATUS => decode_all(args, |reader| {
                Ok(KeyPanelEvent::DisplayTurnMechStatus {
                    status: reader.get_i32()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_ENCODER => decode_all(args, |reader| {
                Ok(KeyPanelEvent::Encoder {
                    keyboard_id: reader.get_i32()?,
                    key_id: reader.get_i32()?,
                    increment: reader.get_i32()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_GESTURE => decode_all(args, |reader| {
                Ok(KeyPanelEvent::Gesture {
                    keyboard_id: reader.get_i32()?,
                    gesture_id: reader.get_i32()?,
                    x: reader.get_i32()?,
                    y: reader.get_i32()?,
                    par1: reader.get_i32()?,
                    par2: reader.get_i32()?,
                    par3: reader.get_i32()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_KEY => decode_all(args, |reader| {
                Ok(KeyPanelEvent::Key {
                    keyboard_id: reader.get_i32()?,
                    key_id: reader.get_i32()?,
                    state: reader.get_i32()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_PROXIMITY => decode_all(args, |reader| {
                Ok(KeyPanelEvent::Proximity {
                    keyboard_id: reader.get_i32()?,
                    distance: reader.get_i32()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_RECOGNIZER_LANGUAGE => decode_all(args, |reader| {
                Ok(KeyPanelEvent::RecognizerLanguage {
                    keyboard_id: reader.get_i32()?,
                    language: reader.get_optional_string()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::UPDATE_RECOGNIZER_MODE => decode_all(args, |reader| {
                Ok(KeyPanelEvent::RecognizerMode {
                    keyboard_id: reader.get_i32()?,
                    recognizer_mode: reader.get_i32()?,
                    validity: Validity(reader.get_i32()?),
                })
            }),
            method::YY_INDICATION => decode_all(args, |reader| {
                Ok(KeyPanelEvent::YyIndication {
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
pub struct KeyPanelInterface;

impl DsiInterface for KeyPanelInterface {
    const NAME: &'static str = "dsi.keypanel.DSIKeyPanel";
    const REQUEST_UUID: Uuid = REQUEST_UUID;
    const REQUEST_INTERFACE_KEY: Uuid = REQUEST_INTERFACE_KEY;
    const REPLY_UUID: Uuid = REPLY_UUID;
    const REPLY_INTERFACE_KEY: Uuid = REPLY_INTERFACE_KEY;
    type Event = KeyPanelEvent;

    fn decode_event(method_id: u16, args: &[u8]) -> Result<KeyPanelEvent, DeliveryError> {
        KeyPanelEvent::decode(method_id, args)
    }
}

/// A client of the key-panel service.
pub type KeyPanel = DsiClient<KeyPanelInterface>;

impl DsiClient<KeyPanelInterface> {
    /// Send any request.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn request(&self, request: &KeyPanelRequest<'_>) -> Result<(), LinkError> {
        self.send(request.encode())
    }

    /// `setNotification` for the given attributes ([`attribute`]).
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn set_notification(&self, attributes: Attributes<'_>) -> Result<(), LinkError> {
        self.request(&KeyPanelRequest::SetNotification(attributes))
    }

    /// `clearNotification` for the given attributes.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn clear_notification(&self, attributes: Attributes<'_>) -> Result<(), LinkError> {
        self.request(&KeyPanelRequest::ClearNotification(attributes))
    }

    /// Subscribe to keys, encoders and gestures: method 12 with the
    /// attributes `[1, 2, 13]`, the minimum the specification gives for a
    /// listener, in the array form the HMI itself uses. The first update of
    /// each attribute is expected with the confirmation bit set
    /// ([`Validity::is_confirmation`]) and repeats the current state.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn subscribe_input(&self) -> Result<(), LinkError> {
        self.set_notification(Attributes::List(&attribute::INPUT))
    }
}
