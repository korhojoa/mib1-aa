//! Identities and endpoints of the first-generation MIB High unit, as
//! defaults (specification sections 1.1 to 1.3 and 8).
//!
//! Nothing in the protocol layers reads these: agent id, epoch, the
//! broker's endpoint and the peer endpoints are parameters of
//! [`crate::agent::LocalAgent`], [`crate::transport::Transport`] and
//! [`crate::link::LinkOptions`]. This module names the values that the
//! specification derives from the unit's `framework.json` (firmware
//! `MHIG_EU_VW_K1550 MU0407`), so that a caller has documented defaults to
//! start from. None of them was observed on a running unit.

use crate::transport::Endpoint;

/// Agent id of the broker. Source: `framework.json` `procs[]`.
pub const BROKER_AGENT_ID: u16 = 100;

/// Agent id of `displaymanagementProc`. Inferred to host
/// `DSIDisplayManagement` (its provider code is in a library the display
/// manager loads); the broker's answer to a lookup confirms or corrects it.
pub const DISPLAY_MANAGEMENT_AGENT_ID: u16 = 103;

/// Agent id of the HMI (the Java process).
pub const HMI_AGENT_ID: u16 = 200;

/// Agent id of `MIBRoot` on the RCC node. Inferred to host `DSIKeyPanel`
/// and `DSIAudioManagement` (their factory libraries are named only in the
/// RCC's configuration); the broker's answer states the real home agent.
pub const MIB_ROOT_AGENT_ID: u16 = 400;

/// Spare identity `testclient`: in `procs[]`, node `mmx`, not started by
/// the unit. An agent id must be one the unit's configuration knows.
/// Whether the native broker and services accept an agent that uses a spare
/// identity is not known (specification section 8, item 4).
pub const SPARE_AGENT_TESTCLIENT: u16 = 503;

/// Spare identity `vdetestservice`. See [`SPARE_AGENT_TESTCLIENT`].
pub const SPARE_AGENT_VDETESTSERVICE: u16 = 506;

/// Spare identity `testservice`. See [`SPARE_AGENT_TESTCLIENT`].
pub const SPARE_AGENT_TESTSERVICE: u16 = 507;

/// The epoch of an agent that no broker has given one yet.
pub const INITIAL_EPOCH: u16 = 0;

/// The broker's resource-manager file for a client on node `mmx`. Source:
/// `nodes.mmx.transport.comm.mmx` (mode `resman`, root `/dev/eso`) with the
/// broker's `resman.path`. That the file exists while the broker runs is
/// read from native library strings, not seen on a unit.
pub const BROKER_PATH: &str = "/dev/eso/broker";

/// The display manager's resource-manager file for a client on node `mmx`.
/// Source: as [`BROKER_PATH`], with the path of `displaymanagementProc`.
pub const DISPLAY_MANAGEMENT_PATH: &str = "/dev/eso/displaymanagement";

/// TCP endpoint of `MIBRoot` on the RCC. Source:
/// `nodes.rcc.transport.comm."*"` (address 10.0.0.16) with the proc's port.
pub const MIB_ROOT_TCP: &str = "10.0.0.16:21400";

/// Address of the `mmx` node for a process on another node.
pub const MMX_ADDRESS: &str = "10.0.0.15";

/// First TCP port of the `mmx` agents: every entry of the configuration has
/// port 21000 + agent id.
pub const MMX_TCP_PORT_BASE: u16 = 21000;

/// The TCP endpoint the configuration gives an `mmx` agent for peers on
/// OTHER nodes (`10.0.0.15:(21000 + id)`). Whether a native `mmx` agent
/// accepts a connection there from a process on the `mmx` node itself is
/// not known (specification section 8, item 3).
#[must_use]
pub fn mmx_tcp_endpoint(agent_id: u16) -> Endpoint {
    Endpoint::Tcp(format!(
        "{MMX_ADDRESS}:{}",
        u32::from(MMX_TCP_PORT_BASE) + u32::from(agent_id)
    ))
}

/// The endpoint the unit's configuration gives a client on node `mmx` for
/// the agents this crate talks to; `None` for an agent whose path the
/// specification does not list.
#[must_use]
pub fn default_endpoint(agent_id: u16) -> Option<Endpoint> {
    match agent_id {
        BROKER_AGENT_ID => Some(Endpoint::File(BROKER_PATH.into())),
        DISPLAY_MANAGEMENT_AGENT_ID => Some(Endpoint::File(DISPLAY_MANAGEMENT_PATH.into())),
        MIB_ROOT_AGENT_ID => Some(Endpoint::Tcp(MIB_ROOT_TCP.to_owned())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mmx_tcp_port_is_base_plus_agent_id() {
        assert_eq!(
            mmx_tcp_endpoint(HMI_AGENT_ID),
            Endpoint::Tcp("10.0.0.15:21200".to_owned())
        );
        assert_eq!(
            mmx_tcp_endpoint(BROKER_AGENT_ID),
            Endpoint::Tcp("10.0.0.15:21100".to_owned())
        );
    }

    #[test]
    fn default_endpoints_follow_the_specification_table() {
        assert_eq!(
            default_endpoint(BROKER_AGENT_ID),
            Some(Endpoint::File("/dev/eso/broker".into()))
        );
        assert_eq!(
            default_endpoint(DISPLAY_MANAGEMENT_AGENT_ID),
            Some(Endpoint::File("/dev/eso/displaymanagement".into()))
        );
        assert_eq!(
            default_endpoint(MIB_ROOT_AGENT_ID),
            Some(Endpoint::Tcp("10.0.0.16:21400".to_owned()))
        );
        assert_eq!(default_endpoint(HMI_AGENT_ID), None);
    }
}
