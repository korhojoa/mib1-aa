//! Client side of the e.solutions "comm" / DSI inter-process protocol
//! (framework 5.7.4) as the first-generation MIB High unit speaks it.
//!
//! On that unit, touch, hard keys, display switching and audio routing live
//! behind the unit's own inter-process protocol. There is no vendor library
//! to link against, so this crate implements the client side from the
//! byte-level specification `docs/MHIG-COMM-PROTOCOL.md` and is tested
//! against byte sequences that the vendor's own Java implementation
//! produced (`tests/data`). Nothing here was run against a unit.
//!
//! Layers, bottom up:
//!
//! * [`wire`]: the argument serializer (section 4).
//! * [`message`]: frames and the fourteen protocol messages (section 2).
//! * [`transport`]: TCP and the same-node resource-manager file (section 1).
//! * [`agent`]: this process's agent id, epoch and id pools.
//! * [`link`]: one connection to one peer agent: handshake, attach, calls,
//!   delivery of incoming calls (section 3).
//! * [`broker`]: announce and service lookup (section 3.2).
//! * [`dsi`] with [`keypanel`], [`display`] and [`audio`]: typed clients for
//!   the three interfaces (section 5).
//! * [`config`]: the unit's identities and endpoints as named defaults.
//!
//! # Getting touch events
//!
//! ```no_run
//! use std::sync::mpsc;
//! use std::time::Duration;
//! use eso_comm::agent::LocalAgent;
//! use eso_comm::broker::BrokerClient;
//! use eso_comm::dsi::DsiInterface;
//! use eso_comm::keypanel::{self, KeyPanel, KeyPanelEvent, KeyPanelInterface};
//! use eso_comm::link::{Link, LinkOptions};
//! use eso_comm::transport::{Transport, ZeroRead};
//! use eso_comm::config;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let agent = LocalAgent::new(config::SPARE_AGENT_TESTCLIENT, config::INITIAL_EPOCH);
//!
//! // The broker says which agent hosts the key panel.
//! let transport = Transport::file(config::BROKER_PATH.as_ref(), ZeroRead::EndOfStream)?;
//! let (broker_link, reader) =
//!     Link::connect(transport, &agent, LinkOptions::to_broker(config::BROKER_AGENT_ID))?;
//! std::thread::spawn(move || reader.run());
//! let broker = BrokerClient::start(&broker_link, None)?;
//! let home = broker
//!     .locate(&KeyPanelInterface::instance_id(keypanel::INSTANCE), Duration::from_secs(5))??;
//!
//! // One link to that agent, one reader thread, events into a channel.
//! let endpoint = config::default_endpoint(home).ok_or("no endpoint for the home agent")?;
//! let transport = Transport::open(&endpoint, Some(Duration::from_secs(5)), ZeroRead::EndOfStream)?;
//! let (link, reader) = Link::connect(transport, &agent, LinkOptions::to_peer(home))?;
//! std::thread::spawn(move || reader.run());
//! let (events, input) = mpsc::channel();
//! let panel = KeyPanel::attach(&link, keypanel::INSTANCE, events)?;
//! panel.subscribe_input()?;
//! for event in input {
//!     if let KeyPanelEvent::Gesture { gesture_id, x, y, validity, .. } = event {
//!         if validity.is_valid() && !validity.is_confirmation() {
//!             println!("gesture {gesture_id} at {x},{y}");
//!         }
//!     }
//! }
//! # Ok(())
//! # }
//! ```

pub mod agent;
pub mod audio;
pub mod broker;
pub mod config;
pub mod display;
pub mod dsi;
pub mod keypanel;
pub mod link;
pub mod message;
pub mod transport;
pub mod wire;
