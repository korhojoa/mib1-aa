// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (C) 2026 korhojoa

//! aa-wire-patch -- the byte-exact Android Auto wire code gal-extender applies to the
//! head unit's `ServiceDiscoveryResponse` and sends on the sensor channel.
//!
//! - [`sdr_splice`]: advertise extra sensor types (and the EV energy model)
//!   in the SDR's `sensor_source_service`.
//! - [`sdr_density`]: rewrite the MAIN display's density in place, and find
//!   the highest `display_id` in use.
//! - [`ev_model`]: patch live values into the `EnergyModelControl` template.
//! - [`batch`]: build `SensorEventIndication` messages for the sensor types
//!   the vendor library has no `report*` call for.
//!
//! The `protobuf-wire` crate supplies the protobuf field operations.
//! This crate reads input slices and writes results into caller-supplied buffers.
//! The caller selects the transport and application behavior. The library does not log.
//! The library uses no allocator and forbids unsafe code.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod batch;
pub mod ev_model;
/// Optional navigation decoder. Maneuver conversion remains unqualified.
pub mod nav;
pub mod sdr_density;
pub mod sdr_splice;
pub mod video_focus;

pub use protobuf_wire::{varint, wire, write};
