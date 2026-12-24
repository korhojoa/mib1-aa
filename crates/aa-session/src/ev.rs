//! Vehicle-specific EV batches. The generated field-23 message is empty, so
//! retain the model bytes and use the shared wire patcher.

use std::time::{Duration, Instant};

use aa_wire_patch::ev_model::patch_energy_model;

/// How long a vehicle measurement remains usable after local receipt.
pub const FRESH_FOR: Duration = Duration::from_secs(30);
/// Periodic unsolicited EV delivery, independent of navigation.
pub const SEND_EVERY: Duration = Duration::from_secs(2);

/// A field update from a vehicle provider. None explicitly invalidates it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VehicleUpdate {
    /// State of charge, percent (0 through 100).
    Soc(Option<u8>),
    /// Remaining battery energy in Wh.
    ResidualWh(Option<u64>),
    /// Outside temperature in Celsius.
    Temperature(Option<f32>),
    /// The provider connection ended; invalidate every reading.
    Disconnected,
}

/// Latest valid measurements, with independent local receipt times.
#[derive(Default, Clone)]
pub struct VehicleSnapshot {
    soc: Option<(u8, Instant)>,
    residual: Option<(u64, Instant)>,
    temperature: Option<(f32, Instant)>,
}

fn fresh<T: Copy>(value: Option<(T, Instant)>, now: Instant) -> Option<T> {
    value
        .filter(|(_, at)| now.saturating_duration_since(*at) < FRESH_FOR)
        .map(|(v, _)| v)
}

impl VehicleSnapshot {
    /// Apply a new measurement. Out-of-range input invalidates that field.
    pub fn update(&mut self, update: VehicleUpdate, now: Instant) {
        match update {
            VehicleUpdate::Soc(value) => self.soc = value.filter(|v| *v <= 100).map(|v| (v, now)),
            VehicleUpdate::ResidualWh(value) => self.residual = value.map(|v| (v, now)),
            VehicleUpdate::Temperature(value) => {
                self.temperature = value.filter(|v| v.is_finite()).map(|v| (v, now));
            }
            VehicleUpdate::Disconnected => *self = Self::default(),
        }
    }
}

/// Validated template and vehicle configuration. No default vehicle model.
pub struct EvConfig {
    template: Vec<u8>,
    capacity_wh: u64,
    startup_only: bool,
    /// AA connector enum values from the vehicle configuration.
    pub connectors: Vec<i32>,
}

impl EvConfig {
    /// Validate model size, connector enums and patchable capacity/level fields.
    ///
    /// # Errors
    /// Rejects missing, narrow or unusable fields and invalid configuration.
    pub fn new(
        template: Vec<u8>,
        capacity_wh: u64,
        connectors: Vec<i32>,
    ) -> Result<Self, &'static str> {
        if template.is_empty() || template.len() > 65536 || capacity_wh == 0 {
            return Err("EV requires a model up to 65536 bytes and a positive capacity in Wh");
        }
        if connectors.is_empty() || connectors.iter().any(|c| !matches!(c, 1..=11 | 14)) {
            return Err("EV requires explicit supported AA connector enum values");
        }
        // Reject malformed or duplicate containers. The shared patcher edits
        // the first match; a second field could override it at the phone.
        let container = sole_message(&template, 23)
            .ok_or("EV template must contain one complete field-23 batch")?;
        let model =
            sole_message(container, 1).ok_or("EV template must contain one model container")?;
        for number in [3, 4] {
            let field = sole_field(model, number)
                .ok_or("EV template has missing or duplicate charge fields")?;
            if field.wire != aa_wire_patch::wire::LEN
                || sole_field(&model[field.value..field.end()], 1)
                    .is_none_or(|v| v.wire != aa_wire_patch::wire::VARINT)
            {
                return Err("EV template has unusable charge fields");
            }
        }
        let mut out = vec![0; template.len() + 2];
        let result = patch_energy_model(&template, &mut out, capacity_wh, Some(capacity_wh), None)
            .ok_or("EV template cannot be framed")?;
        if !result.capacity_patched || !result.level_patched {
            return Err("EV template lacks capacity/level fields wide enough for this battery");
        }
        Ok(Self {
            template,
            capacity_wh,
            startup_only: false,
            connectors,
        })
    }

    /// Send two initial batches per connection, for a static bench demo.
    pub fn limit_to_startup_batches(&mut self) {
        self.startup_only = true;
    }

    pub(crate) fn allows_send(&self, sent: u8) -> bool {
        !self.startup_only || sent < 2
    }

    /// Encode a complete batch BODY, without its message id. No fresh charge
    /// measurement, or any requested patch failure, means no batch.
    #[must_use]
    pub fn batch(&self, vehicle: &VehicleSnapshot, now: Instant) -> Option<Vec<u8>> {
        let level = match fresh(vehicle.residual, now) {
            Some(level) => level,
            None => u64::try_from(
                u128::from(fresh(vehicle.soc, now)?) * u128::from(self.capacity_wh) / 100,
            )
            .ok()?,
        };
        if level > self.capacity_wh {
            return None;
        }
        let temp = fresh(vehicle.temperature, now);
        let mut out = vec![0; self.template.len() + 2];
        let result = patch_energy_model(
            &self.template,
            &mut out,
            self.capacity_wh,
            Some(level),
            temp,
        )?;
        if !result.capacity_patched
            || !result.level_patched
            || (temp.is_some() && !result.temp_patched)
        {
            return None;
        }
        out.drain(..2);
        Some(out)
    }
}

fn sole_field(body: &[u8], number: u32) -> Option<aa_wire_patch::wire::Field> {
    let mut found = None;
    let mut offset = 0;
    while offset < body.len() {
        let field = aa_wire_patch::wire::read_field(body, offset, body.len())?;
        if field.number == 0 || field.number > (1 << 29) - 1 {
            return None;
        }
        if field.number == number {
            if found.is_some() {
                return None;
            }
            found = Some(field);
        }
        offset = field.end();
    }
    found
}

fn sole_message(body: &[u8], number: u32) -> Option<&[u8]> {
    let field = sole_field(body, number)?;
    (field.wire == aa_wire_patch::wire::LEN).then(|| &body[field.value..field.end()])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> Vec<u8> {
        // Field23{1{3{1=0 padded to 3 bytes},4{1=0 padded to 3 bytes},
        // 7=f32(20),99=7}}. Independent expected bytes below.
        vec![
            0xba, 1, 22, 10, 20, 26, 4, 8, 128, 128, 0, 34, 4, 8, 128, 128, 0, 61, 0, 0, 160, 65,
            152, 6, 7,
        ]
    }

    #[test]
    fn preserves_unknown_bytes_and_has_no_message_id() {
        let config = EvConfig::new(model(), 30000, vec![2, 5]).unwrap();
        let now = Instant::now();
        let mut vehicle = VehicleSnapshot::default();
        vehicle.update(VehicleUpdate::Soc(Some(50)), now);
        let mut expected = model();
        expected[8..11].copy_from_slice(&[0x98, 0xf5, 0]);
        expected[14..17].copy_from_slice(&[0xb0, 0xea, 1]);
        assert_eq!(config.batch(&vehicle, now).unwrap(), expected);
    }

    #[test]
    fn freshness_invalidation_and_residual_precedence() {
        let config = EvConfig::new(model(), 30000, vec![2]).unwrap();
        let now = Instant::now();
        let mut vehicle = VehicleSnapshot::default();
        assert!(config.batch(&vehicle, now).is_none());
        vehicle.update(VehicleUpdate::Soc(Some(100)), now);
        vehicle.update(VehicleUpdate::ResidualWh(Some(0)), now);
        assert_eq!(&config.batch(&vehicle, now).unwrap()[8..11], &[128, 128, 0]);
        vehicle.update(VehicleUpdate::ResidualWh(Some(30001)), now);
        assert!(config.batch(&vehicle, now).is_none());
        vehicle.update(VehicleUpdate::ResidualWh(None), now);
        assert!(config.batch(&vehicle, now).is_some());
        assert!(config.batch(&vehicle, now + FRESH_FOR).is_none());
        vehicle.update(VehicleUpdate::Disconnected, now);
        assert!(config.batch(&vehicle, now).is_none());
    }

    #[test]
    fn rejects_bad_models_and_measurements() {
        assert!(EvConfig::new(vec![0xba], 30000, vec![2]).is_err());
        assert!(EvConfig::new(model(), 1 << 30, vec![2]).is_err());
        assert!(EvConfig::new(model(), 30000, vec![0]).is_err());
        let config = EvConfig::new(model(), 30000, vec![2]).unwrap();
        let now = Instant::now();
        let mut vehicle = VehicleSnapshot::default();
        vehicle.update(VehicleUpdate::Soc(Some(101)), now);
        assert!(config.batch(&vehicle, now).is_none());
        vehicle.update(VehicleUpdate::Soc(Some(0)), now);
        vehicle.update(VehicleUpdate::Temperature(Some(-5.5)), now);
        assert_eq!(
            &config.batch(&vehicle, now).unwrap()[18..22],
            &(-5.5_f32).to_le_bytes()
        );
    }
}
