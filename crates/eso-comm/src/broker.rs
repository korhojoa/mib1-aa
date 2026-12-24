//! The broker conversation a client needs (specification section 3.2).
//!
//! The broker (agent 100 on the unit) is a name service: it says which agent
//! hosts which service instance. A client
//!
//! 1. opens its broker link (handshake with `BROKER_ACK`, see
//!    [`crate::link::LinkOptions::to_broker`]),
//! 2. attaches to the broker's instance `(Broker UUID, handle 0)`,
//! 3. registers its own `comm.broker.Agent` instance `(Agent UUID, handle =
//!    own agent id)` on the link, so that the broker can attach to it,
//! 4. calls `announce` with that instance, and only then
//! 5. calls `lookupService` for the instances it wants.
//!
//! The broker answers through the client's Agent instance: `serviceUpdate`
//! says where an instance lives (or that it is not registered),
//! `agentUpdate` reports the epochs of other agents. [`BrokerClient`] does
//! steps 2 to 5 and turns the answers into [`BrokerEvent`]s.
//!
//! The byte layouts are exact to the `call-broker-*` and `call-agent-*`
//! reference vectors. What the unit's native broker sends beyond the answer
//! to a lookup is not known (specification section 8, item 6).

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::agent::lock;
use crate::link::{Attachment, CallSink, DeliveryError, Link, LinkError};
use crate::message::{InstanceRef, ProxyError};
use crate::wire::{Reader, Uuid, WireError, WireStruct, Writer};

/// UUID of the `comm.broker.Broker` interface. The broker hosts it with
/// handle 0, and `BROKER_ACK` must name it.
pub const BROKER_UUID: Uuid = Uuid::from_text("8d4f7cec-be0c-49b7-b1b6-1e3e4c26b847");
/// Interface key of `comm.broker.Broker`.
pub const BROKER_INTERFACE_KEY: Uuid = Uuid::from_text("8935d19b-313a-5d23-bf1f-64bc869ad5a7");
/// Instance number of the broker's own instance.
pub const BROKER_HANDLE: u32 = 0;
/// UUID of the `comm.broker.Agent` interface. Every agent hosts it with its
/// own agent id as the handle.
pub const AGENT_UUID: Uuid = Uuid::from_text("78a07e56-255a-4309-8bde-b1e1c73bc71c");
/// Interface key of `comm.broker.Agent`.
pub const AGENT_INTERFACE_KEY: Uuid = Uuid::from_text("299585a3-5e89-5854-a716-dafd54af2e50");

/// Method ids of `comm.broker.Broker` (client to broker).
pub mod broker_method {
    /// `announce(InstanceID agent_interface_id)`.
    pub const ANNOUNCE: u16 = 0;
    /// `lookupService(InstanceID svc_id, u16 caller_id)`.
    pub const LOOKUP_SERVICE: u16 = 1;
    /// `registerService(InstanceID svc_id, u16 home_agent_id)`.
    pub const REGISTER_SERVICE: u16 = 2;
    /// `unregisterService(InstanceID svc_id, u16 home_agent_id)`.
    pub const UNREGISTER_SERVICE: u16 = 3;
}

/// Method ids of `comm.broker.Agent` (broker to agent). The Java agent
/// rejects every other id.
pub mod agent_method {
    /// `agentUpdate(AgentUpdateEvent[] events)`.
    pub const AGENT_UPDATE: u16 = 0;
    /// `serviceUpdate(UpdateEvent[] events)`.
    pub const SERVICE_UPDATE: u16 = 2;
}

/// A service instance as the broker calls name it: interface UUID, instance
/// number and interface key.
///
/// The complete form is 49 bytes: three "present" flags, a count of 16, the
/// UUID, the handle, two more flags, a count of 16, the key
/// (`ser-struct-broker-instanceid` vector). A key may be absent in what a
/// peer sends; this type keeps that as `None`. The byte layout of the
/// absent-key forms is inferred from the struct rules of section 4.5 and no
/// vector covers it: the reader accepts a null key blob and a null byte
/// array inside the blob; the writer sends a null key blob.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InstanceId {
    /// The interface.
    pub uuid: Uuid,
    /// The instance number.
    pub handle: u32,
    /// The interface key. The unit ignores it for matching (`ignore_ik`
    /// true on the Java side, `interface_mismatch "allow"` on the native
    /// side), but the vendor client always sends it.
    pub interface_key: Option<Uuid>,
}

impl InstanceId {
    /// A complete instance id.
    #[must_use]
    pub const fn new(uuid: Uuid, handle: u32, interface_key: Uuid) -> Self {
        InstanceId {
            uuid,
            handle,
            interface_key: Some(interface_key),
        }
    }

    /// The part the stub-creation messages carry.
    #[must_use]
    pub const fn instance_ref(&self) -> InstanceRef {
        InstanceRef::new(self.uuid, self.handle)
    }
}

/// The `UUID844412Blob` struct: an optional byte array that holds the 16
/// bytes.
fn put_uuid_blob(writer: &mut Writer, uuid: &Uuid) -> Result<(), WireError> {
    writer.put_optional_var_array(Some(uuid.as_bytes().as_slice()))
}

/// Read the fields of a `UUID844412Blob`; `None` for a null byte array.
fn get_uuid_blob(reader: &mut Reader<'_>) -> Result<Option<Uuid>, WireError> {
    let offset = reader.offset();
    let Some(bytes) = reader.get_optional_var_array::<u8>()? else {
        return Ok(None);
    };
    let raw: [u8; 16] = bytes.try_into().map_err(|_| WireError::Unexpected {
        offset,
        what: "a UUID blob of 16 bytes",
    })?;
    Ok(Some(Uuid::from_bytes(raw)))
}

impl WireStruct for InstanceId {
    fn put_fields(&self, writer: &mut Writer) -> Result<(), WireError> {
        writer.put_optional_flag(true);
        put_uuid_blob(writer, &self.uuid)?;
        writer.put_u32(self.handle);
        writer.put_optional_flag(self.interface_key.is_some());
        match &self.interface_key {
            Some(key) => put_uuid_blob(writer, key),
            None => Ok(()),
        }
    }

    fn get_fields(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        let offset = reader.offset();
        let uuid = if reader.get_optional_flag()? {
            get_uuid_blob(reader)?
        } else {
            None
        };
        let uuid = uuid.ok_or(WireError::Unexpected {
            offset,
            what: "an interface UUID (the id blob is null)",
        })?;
        let handle = reader.get_u32()?;
        let interface_key = if reader.get_optional_flag()? {
            get_uuid_blob(reader)?
        } else {
            None
        };
        Ok(InstanceId {
            uuid,
            handle,
            interface_key,
        })
    }
}

/// What a `serviceUpdate` event says about an instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    /// 0: the instance is registered; `home_agent_id` hosts it.
    Registered,
    /// 1: the instance was unregistered; proxies to it are dead.
    Unregistered,
    /// 2: the instance is not registered (the answer to a lookup that found
    /// nothing).
    NotRegistered,
    /// A value outside the list of the specification.
    Other(i32),
}

impl ServiceAction {
    /// Map a wire value.
    #[must_use]
    pub fn from_code(code: i32) -> Self {
        match code {
            0 => ServiceAction::Registered,
            1 => ServiceAction::Unregistered,
            2 => ServiceAction::NotRegistered,
            other => ServiceAction::Other(other),
        }
    }

    /// The wire value.
    #[must_use]
    pub fn code(self) -> i32 {
        match self {
            ServiceAction::Registered => 0,
            ServiceAction::Unregistered => 1,
            ServiceAction::NotRegistered => 2,
            ServiceAction::Other(other) => other,
        }
    }
}

/// One element of `serviceUpdate`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceUpdate {
    /// What happened to the instance.
    pub action: ServiceAction,
    /// The reason code (the list of [`ProxyError`]).
    pub reason: ProxyError,
    /// The instance; `None` when the peer sent a null id.
    pub instance: Option<InstanceId>,
    /// The agent that hosts the instance (meaningful for
    /// [`ServiceAction::Registered`]).
    pub home_agent_id: u16,
}

impl WireStruct for ServiceUpdate {
    fn put_fields(&self, writer: &mut Writer) -> Result<(), WireError> {
        writer.put_i32(self.action.code());
        writer.put_i32(self.reason.code());
        writer.put_optional_struct(self.instance.as_ref())?;
        writer.put_u16(self.home_agent_id);
        Ok(())
    }

    fn get_fields(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(ServiceUpdate {
            action: ServiceAction::from_code(reader.get_i32()?),
            reason: ProxyError::from_code(reader.get_i32()?),
            instance: reader.get_optional_struct()?,
            home_agent_id: reader.get_u16()?,
        })
    }
}

/// One element of `agentUpdate`: the epoch of another agent. A higher epoch
/// than the one seen at a handshake means that agent restarted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentUpdate {
    /// The agent.
    pub agent_id: u16,
    /// Its epoch now.
    pub agent_epoch: u16,
}

impl WireStruct for AgentUpdate {
    fn put_fields(&self, writer: &mut Writer) -> Result<(), WireError> {
        writer.put_u16(self.agent_id);
        writer.put_u16(self.agent_epoch);
        Ok(())
    }

    fn get_fields(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(AgentUpdate {
            agent_id: reader.get_u16()?,
            agent_epoch: reader.get_u16()?,
        })
    }
}

/// A call to `comm.broker.Broker`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerRequest {
    /// Method 0: tell the broker this agent's Agent instance.
    Announce(InstanceId),
    /// Method 1: ask where an instance lives; the answer is a
    /// `serviceUpdate` to the caller.
    LookupService {
        /// The instance asked for.
        instance: InstanceId,
        /// The asking agent.
        caller_id: u16,
    },
    /// Method 2: register an instance this agent hosts. A pure client has
    /// none; the Java agent also registers its Agent and reply instances.
    RegisterService {
        /// The instance.
        instance: InstanceId,
        /// The agent that hosts it.
        home_agent_id: u16,
    },
    /// Method 3: remove a registration.
    UnregisterService {
        /// The instance.
        instance: InstanceId,
        /// The agent that hosted it.
        home_agent_id: u16,
    },
}

impl BrokerRequest {
    /// The method id and the argument bytes.
    ///
    /// # Errors
    ///
    /// None in practice (no field can be too long); the signature follows
    /// the other request encoders.
    pub fn encode(&self) -> Result<(u16, Vec<u8>), WireError> {
        let mut writer = Writer::new();
        let method_id = match self {
            BrokerRequest::Announce(instance) => {
                writer.put_optional_struct(Some(instance))?;
                broker_method::ANNOUNCE
            }
            BrokerRequest::LookupService {
                instance,
                caller_id,
            } => {
                writer.put_optional_struct(Some(instance))?;
                writer.put_u16(*caller_id);
                broker_method::LOOKUP_SERVICE
            }
            BrokerRequest::RegisterService {
                instance,
                home_agent_id,
            } => {
                writer.put_optional_struct(Some(instance))?;
                writer.put_u16(*home_agent_id);
                broker_method::REGISTER_SERVICE
            }
            BrokerRequest::UnregisterService {
                instance,
                home_agent_id,
            } => {
                writer.put_optional_struct(Some(instance))?;
                writer.put_u16(*home_agent_id);
                broker_method::UNREGISTER_SERVICE
            }
        };
        Ok((method_id, writer.into_bytes()))
    }

    /// Decode a call to the broker interface (what a broker receives; the
    /// tests' stand-in broker uses it).
    ///
    /// # Errors
    ///
    /// [`DeliveryError`] for an unknown method id or malformed arguments.
    pub fn decode(method_id: u16, args: &[u8]) -> Result<Self, DeliveryError> {
        let mut reader = Reader::new(args);
        let instance = |reader: &mut Reader<'_>| {
            let offset = reader.offset();
            reader
                .get_optional_struct::<InstanceId>()?
                .ok_or(WireError::Unexpected {
                    offset,
                    what: "an instance id (it is null)",
                })
        };
        let request = match method_id {
            broker_method::ANNOUNCE => instance(&mut reader).map(BrokerRequest::Announce),
            broker_method::LOOKUP_SERVICE => instance(&mut reader).and_then(|instance| {
                Ok(BrokerRequest::LookupService {
                    instance,
                    caller_id: reader.get_u16()?,
                })
            }),
            broker_method::REGISTER_SERVICE => instance(&mut reader).and_then(|instance| {
                Ok(BrokerRequest::RegisterService {
                    instance,
                    home_agent_id: reader.get_u16()?,
                })
            }),
            broker_method::UNREGISTER_SERVICE => instance(&mut reader).and_then(|instance| {
                Ok(BrokerRequest::UnregisterService {
                    instance,
                    home_agent_id: reader.get_u16()?,
                })
            }),
            other => return Err(DeliveryError::UnknownMethod(other)),
        };
        let request = request.map_err(DeliveryError::Malformed)?;
        reader.finish().map_err(DeliveryError::Malformed)?;
        Ok(request)
    }
}

/// A call to `comm.broker.Agent`, with the arrays as they are on the wire:
/// the array and each element may be null.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentCall {
    /// Method 0.
    AgentUpdate(Option<Vec<Option<AgentUpdate>>>),
    /// Method 2.
    ServiceUpdate(Option<Vec<Option<ServiceUpdate>>>),
}

impl AgentCall {
    /// The method id and the argument bytes (what a broker sends).
    ///
    /// # Errors
    ///
    /// [`WireError::ArrayTooLong`] for an absurd element count.
    pub fn encode(&self) -> Result<(u16, Vec<u8>), WireError> {
        let mut writer = Writer::new();
        let method_id = match self {
            AgentCall::AgentUpdate(events) => {
                writer.put_optional_struct_var_array(events.as_deref())?;
                agent_method::AGENT_UPDATE
            }
            AgentCall::ServiceUpdate(events) => {
                writer.put_optional_struct_var_array(events.as_deref())?;
                agent_method::SERVICE_UPDATE
            }
        };
        Ok((method_id, writer.into_bytes()))
    }

    /// Decode a call that arrived for the Agent instance.
    ///
    /// # Errors
    ///
    /// [`DeliveryError::UnknownMethod`] for ids other than 0 and 2 (the
    /// Java agent rejects them too), [`DeliveryError::Malformed`] for
    /// arguments that do not match.
    pub fn decode(method_id: u16, args: &[u8]) -> Result<Self, DeliveryError> {
        let mut reader = Reader::new(args);
        let call = match method_id {
            agent_method::AGENT_UPDATE => reader
                .get_optional_struct_var_array()
                .map(AgentCall::AgentUpdate),
            agent_method::SERVICE_UPDATE => reader
                .get_optional_struct_var_array()
                .map(AgentCall::ServiceUpdate),
            other => return Err(DeliveryError::UnknownMethod(other)),
        };
        let call = call.map_err(DeliveryError::Malformed)?;
        reader.finish().map_err(DeliveryError::Malformed)?;
        Ok(call)
    }
}

/// What the broker told this agent, one event per array element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrokerEvent {
    /// An element of `serviceUpdate`.
    Service(ServiceUpdate),
    /// An element of `agentUpdate`.
    Agent(AgentUpdate),
}

/// The answer to a lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookupError {
    /// The broker says the instance is not registered (action 2) or was
    /// unregistered (action 1). The vendor agent repeats a lookup up to 10
    /// times on its 5 s timer before it gives up with error 6; here the
    /// caller decides whether and when to ask again.
    NotRegistered(ProxyError),
    /// No `serviceUpdate` for the instance arrived within the wait.
    NoAnswer,
    /// The broker link ended.
    LinkEnded,
}

impl core::fmt::Display for LookupError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            LookupError::NotRegistered(reason) => write!(
                f,
                "the broker says the instance is not registered (reason {reason:?}, code {})",
                reason.code()
            ),
            LookupError::NoAnswer => f.write_str("the broker sent no answer in time"),
            LookupError::LinkEnded => f.write_str("the broker link ended"),
        }
    }
}

impl std::error::Error for LookupError {}

#[derive(Clone, Copy)]
enum Located {
    At(u16),
    Not(ProxyError),
}

#[derive(Default)]
struct DirectoryState {
    link_ended: bool,
    entries: HashMap<InstanceRef, Located>,
}

#[derive(Default)]
struct Directory {
    state: Mutex<DirectoryState>,
    changed: Condvar,
}

/// Marks the directory "link ended" when the Agent instance's sink is
/// dropped, which the link does when it ends. A lookup that waits wakes.
struct EndMarker(Arc<Directory>);

impl Drop for EndMarker {
    fn drop(&mut self) {
        lock(&self.0.state).link_ended = true;
        self.0.changed.notify_all();
    }
}

/// The client's side of the broker conversation on an open broker link.
pub struct BrokerClient {
    broker: Attachment,
    directory: Arc<Directory>,
}

impl core::fmt::Debug for BrokerClient {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BrokerClient")
            .field("broker", &self.broker)
            .finish_non_exhaustive()
    }
}

impl BrokerClient {
    /// Attach to the broker and announce this agent (steps 2 to 4 of the
    /// module description), in the vendor agent's order: `CREATE_STUB` for
    /// the broker instance, `PROXY_ALIVE`, the own Agent instance made
    /// attachable, then `announce`.
    ///
    /// `link` must be the broker link, with its reader running. `events`,
    /// when given, receives every element of every `serviceUpdate` and
    /// `agentUpdate` the broker sends, in arrival order, for a caller that
    /// wants to follow registrations and epochs itself.
    ///
    /// The agent id used is the one in force after `BROKER_ACK`.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the attach or of the calls.
    pub fn start(link: &Link, events: Option<Sender<BrokerEvent>>) -> Result<Self, LinkError> {
        let broker = link.attach(InstanceRef::new(BROKER_UUID, BROKER_HANDLE))?;
        let directory = Arc::new(Directory::default());
        let agent_id = link.agent().id();
        let own_instance = InstanceId::new(AGENT_UUID, u32::from(agent_id), AGENT_INTERFACE_KEY);
        link.host_service(
            own_instance.instance_ref(),
            agent_sink(Arc::clone(&directory), events),
        )?;
        let client = BrokerClient { broker, directory };
        client.request(&BrokerRequest::Announce(own_instance))?;
        Ok(client)
    }

    /// Send one call to the broker.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn request(&self, request: &BrokerRequest) -> Result<(), LinkError> {
        let (method_id, args) = request.encode()?;
        self.broker.call(method_id, &args)
    }

    /// This agent's `comm.broker.Agent` instance, as announced: the Agent
    /// UUID, the agent id as handle, the Agent interface key.
    #[must_use]
    pub fn own_agent_instance(&self) -> InstanceId {
        InstanceId::new(
            AGENT_UUID,
            u32::from(self.broker.link().agent().id()),
            AGENT_INTERFACE_KEY,
        )
    }

    /// Send `registerService(instance, own agent id)`: tell the broker that
    /// this agent hosts an instance.
    ///
    /// [`BrokerClient::start`] does NOT do this for anything. The Java agent
    /// registers, after `announce`, its Agent instance
    /// ([`BrokerClient::own_agent_instance`]) and the reply instance of
    /// every proxy ([`crate::dsi::DsiClient::reply_instance_id`]); no code
    /// read for the specification needs those entries, and whether a native
    /// peer does is not known. A caller that wants to look like the HMI to
    /// the broker sends them with this method.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn register_service(&self, instance: &InstanceId) -> Result<(), LinkError> {
        self.request(&BrokerRequest::RegisterService {
            instance: *instance,
            home_agent_id: self.broker.link().agent().id(),
        })
    }

    /// Send `lookupService` for an instance and return at once. The answer
    /// arrives as a [`BrokerEvent::Service`] on the events channel, and is
    /// also kept for [`BrokerClient::locate`].
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn lookup_service(&self, instance: &InstanceId) -> Result<(), LinkError> {
        self.request(&BrokerRequest::LookupService {
            instance: *instance,
            caller_id: self.broker.link().agent().id(),
        })
    }

    /// Ask the broker which agent hosts an instance and wait for the
    /// answer: forget what was known about the instance, send
    /// `lookupService`, then block until a `serviceUpdate` names it, the
    /// link ends, or `wait` has passed.
    ///
    /// Returns the home agent id. The caller opens (or reuses) the link to
    /// that agent and attaches there.
    ///
    /// # Errors
    ///
    /// The outer error is a failure to send; the inner one is the broker's
    /// negative answer, silence, or the end of the link.
    pub fn locate(
        &self,
        instance: &InstanceId,
        wait: Duration,
    ) -> Result<Result<u16, LookupError>, LinkError> {
        let key = instance.instance_ref();
        lock(&self.directory.state).entries.remove(&key);
        self.lookup_service(instance)?;
        let deadline = Instant::now() + wait;
        let mut state = lock(&self.directory.state);
        loop {
            match state.entries.get(&key) {
                Some(Located::At(agent_id)) => return Ok(Ok(*agent_id)),
                Some(Located::Not(reason)) => return Ok(Err(LookupError::NotRegistered(*reason))),
                None => {}
            }
            if state.link_ended {
                return Ok(Err(LookupError::LinkEnded));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(Err(LookupError::NoAnswer));
            }
            state = self
                .directory
                .changed
                .wait_timeout(state, deadline - now)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }

    /// The home agent of an instance as last reported by the broker,
    /// without asking.
    #[must_use]
    pub fn known_home(&self, instance: &InstanceRef) -> Option<u16> {
        match lock(&self.directory.state).entries.get(instance) {
            Some(Located::At(agent_id)) => Some(*agent_id),
            _ => None,
        }
    }

    /// The attachment to the broker's instance.
    #[must_use]
    pub fn attachment(&self) -> &Attachment {
        &self.broker
    }
}

/// The sink of this agent's Agent instance: decode the broker's calls, keep
/// the directory current, forward each element as an event.
fn agent_sink(directory: Arc<Directory>, events: Option<Sender<BrokerEvent>>) -> CallSink {
    let marker = EndMarker(directory);
    Box::new(move |method_id, args| {
        let directory = &marker.0;
        let mut receiver_gone = false;
        let mut forward = |event: BrokerEvent| {
            if let Some(events) = &events {
                receiver_gone |= events.send(event).is_err();
            }
        };
        match AgentCall::decode(method_id, args)? {
            AgentCall::AgentUpdate(updates) => {
                for update in updates.into_iter().flatten().flatten() {
                    forward(BrokerEvent::Agent(update));
                }
            }
            AgentCall::ServiceUpdate(updates) => {
                for update in updates.into_iter().flatten().flatten() {
                    if let Some(instance) = update.instance {
                        let located = match update.action {
                            ServiceAction::Registered => Some(Located::At(update.home_agent_id)),
                            ServiceAction::Unregistered | ServiceAction::NotRegistered => {
                                Some(Located::Not(update.reason))
                            }
                            ServiceAction::Other(_) => None,
                        };
                        if let Some(located) = located {
                            lock(&directory.state)
                                .entries
                                .insert(instance.instance_ref(), located);
                            directory.changed.notify_all();
                        }
                    }
                    forward(BrokerEvent::Service(update));
                }
            }
        }
        if receiver_gone {
            Err(DeliveryError::ReceiverGone)
        } else {
            Ok(())
        }
    })
}
