//! Phone guidance decoded with the current native AA schemas. BAP mapping
//! uses the MHIG serializer enums; it is separate from gal's old turn enum.

use aa_proto::messages::{
    NavigationNextTurnDistanceEvent, NavigationNotification, NavigationState, NavigationTurnEvent,
};
use prost::Message;

/// Guidance passed to a native cluster publisher, independently of video focus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Guidance {
    /// The phone has active guidance or is recalculating its route.
    pub active: bool,
    /// MHIG BAP main element, zero when no maneuver is available.
    pub main: u8,
    /// BAP 256-step direction: left 64, right 192, U-turn 128.
    pub direction: u8,
    /// Actual next-step distance in metres, when known.
    pub distance_m: Option<u32>,
    /// Road name (UTF-8).
    pub road: String,
    /// Roundabout exit number, when supplied.
    pub exit: Option<u32>,
}

impl Guidance {
    /// Apply a navigation service message. Missing fields clear their values.
    ///
    /// # Errors
    /// Returns the protobuf error for a malformed recognized message.
    pub fn update(&mut self, id: u16, body: &[u8]) -> Result<bool, prost::DecodeError> {
        match id {
            0x8003 => {
                let state = NavigationState::decode(body)?.state.unwrap_or(0);
                if state == 1 {
                    self.active = true;
                } else if state == 3 {
                    *self = Self {
                        active: true,
                        main: 10,
                        ..Self::default()
                    };
                } else {
                    *self = Self::default();
                }
            }
            0x8006 => {
                let notification = NavigationNotification::decode(body)?;
                self.main = 0;
                self.direction = 0;
                self.road.clear();
                self.exit = None;
                self.distance_m = None;
                if let Some(step) = notification.steps.first() {
                    if let Some(maneuver) = &step.maneuver {
                        (self.main, self.direction) =
                            bap_turn(maneuver.r#type.unwrap_or(0), maneuver.roundabout_turn_angle);
                        self.exit = maneuver
                            .roundabout_exit_number
                            .and_then(|v| u32::try_from(v).ok())
                            .filter(|v| *v > 0);
                    }
                    self.road = step
                        .road_info
                        .as_ref()
                        .and_then(|r| r.road_names.first())
                        .cloned()
                        .unwrap_or_default();
                }
            }
            0x8007 => {
                let distance = NavigationNextTurnDistanceEvent::decode(body)?;
                self.distance_m = distance
                    .step_distance
                    .and_then(|d| {
                        d.distance_meters
                            .or_else(|| d.distance_value.map(|v| v.raw_meters))
                    })
                    .and_then(|v| u32::try_from(v).ok());
            }
            0x8004 => {
                let turn = NavigationTurnEvent::decode(body)?;
                (self.main, self.direction) = bap_turn(turn.maneuver_type.unwrap_or(0), None);
                self.road = turn.road_name.unwrap_or_default();
                self.distance_m = turn.distance_meters.and_then(|v| u32::try_from(v).ok());
                self.exit = None;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// A single bounded command line, without road text escaping ambiguity.
    #[must_use]
    pub fn command(&self) -> String {
        use std::fmt::Write;
        let mut hex = String::new();
        let mut end = self.road.len().min(384);
        while !self.road.is_char_boundary(end) {
            end -= 1;
        }
        for byte in &self.road.as_bytes()[..end] {
            let _ = write!(hex, "{byte:02x}");
        }
        format!(
            "guidance active={} main={} dir={} distance_m={} exit={} road_hex={hex}",
            u8::from(self.active),
            self.main,
            self.direction,
            self.distance_m
                .map_or_else(|| "-1".to_owned(), |v| v.to_string()),
            self.exit.unwrap_or(0)
        )
    }
}

/// Semantic AA maneuver to the firmware BAP enum and byte direction.
#[must_use]
pub fn bap_turn(maneuver: i32, roundabout_angle: Option<i32>) -> (u8, u8) {
    match maneuver {
        1 | 2 | 36 => (11, 0),
        3 => (12, 32),
        4 => (12, 224),
        5 | 13 => (13, 32),
        6 | 14 => (13, 224),
        7 | 15 => (13, 64),
        8 | 16 => (13, 192),
        9 | 17 => (13, 96),
        10 | 18 => (13, 160),
        11 | 12 | 19 | 20 => (25, 128),
        21 | 23 => (16, 64),
        22 | 24 => (15, 192),
        25 => (19, 32),
        26 => (19, 224),
        27 => (14, 32),
        28 => (14, 224),
        29 => (14, 0),
        32..=35 | 43..=46 => {
            let clockwise = matches!(maneuver, 32 | 33 | 43 | 44);
            let angle = roundabout_angle.filter(|v| (0..=360).contains(v));
            let direction = angle.map_or(0, |v| {
                let positive = if clockwise {
                    (540 - v) % 360
                } else {
                    (v + 180) % 360
                };
                u8::try_from((positive * 256 / 360) % 256).unwrap_or(0)
            });
            let main = match maneuver {
                44 => 27,
                46 => 26,
                _ if clockwise => 22,
                _ => 21,
            };
            (main, direction)
        }
        39..=42 => (3, 0),
        _ => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn modern_fields_and_lifecycle() {
        let mut guidance = Guidance::default();
        guidance.update(0x8003, &[8, 1]).unwrap();
        // Notification.step: maneuver=TURN_NORMAL_LEFT, instruction="wrong",
        // road_info.road_names="Road". Distance step is field 3.
        guidance
            .update(
                0x8006,
                &[
                    10, 21, 10, 2, 8, 7, 18, 7, 10, 5, b'w', b'r', b'o', b'n', b'g', 34, 6, 10, 4,
                    b'R', b'o', b'a', b'd',
                ],
            )
            .unwrap();
        assert_eq!((guidance.main, guidance.direction), (13, 64));
        assert_eq!(guidance.road, "Road");
        guidance.update(0x8007, &[26, 3, 16, 150, 1]).unwrap();
        assert_eq!(guidance.distance_m, Some(150));
        assert!(guidance.command().contains("road_hex=526f6164"));
        guidance.update(0x8003, &[8, 2]).unwrap();
        assert_eq!(guidance, Guidance::default());
    }
    #[test]
    fn road_limit_preserves_utf8() {
        let guidance = Guidance {
            road: format!("{}{}", "a".repeat(383), '\u{20ac}'),
            ..Guidance::default()
        };
        let command = guidance.command();
        let hex = command.split("road_hex=").nth(1).unwrap();
        let bytes: Vec<u8> = hex
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        assert_eq!(String::from_utf8(bytes).unwrap(), "a".repeat(383));
    }
    #[test]
    fn bap_enum_and_direction_are_separate_from_gal() {
        assert_eq!(bap_turn(8, None), (13, 192));
        assert_eq!(bap_turn(11, None), (25, 128));
        assert_eq!(bap_turn(33, Some(90)), (22, 64));
        assert_eq!(bap_turn(35, Some(90)), (21, 192));
        assert_eq!(bap_turn(999, None), (0, 0));
    }
}
