//! What the DSI interfaces have in common (specification sections 3.5 and
//! 5): the attach with a reply interface, the three forms of
//! `setNotification` and `clearNotification`, the validity flag of attribute
//! updates, and `asyncException`.
//!
//! A DSI interface is two interfaces on the wire: the request interface the
//! service hosts and the reply interface the client hosts. Requests and
//! replies share one method numbering; a request id is valid only toward
//! the service's stub, a reply id only toward the client's reply stub.
//! Everything the service tells the client (a result, an attribute update,
//! an error) is a one-way call to the reply stub, which [`DsiClient`] turns
//! into the interface's event type.

use core::fmt;
use core::marker::PhantomData;
use std::sync::mpsc::Sender;

use crate::broker::InstanceId;
use crate::link::{Attachment, CallSink, DeliveryError, Link, LinkError};
use crate::message::InstanceRef;
use crate::wire::{Reader, Uuid, WireError, Writer};

/// Bit 7 of a validity flag: "this update confirms a subscription".
pub const CONFIRMATION_FLAG: i32 = 0x80;

/// `ATTRVALIDFLAG_UNKNOWN`.
pub const VALID_FLAG_UNKNOWN: i32 = 0;
/// `ATTRVALIDFLAG_VALID`.
pub const VALID_FLAG_VALID: i32 = 1;
/// `ATTRVALIDFLAG_INVALID`.
pub const VALID_FLAG_INVALID: i32 = 2;

/// The last argument of every attribute update: a validity value with a
/// confirmation bit in the same int32.
///
/// The service is expected to answer each `setNotification` with one update
/// of the current value that has bit 7 set, and to send later changes with
/// the bit clear (inferred from the HMI's dispatcher; what a unit's service
/// really sends first is not known). A consumer must therefore mask the bit
/// before it reads the validity, and must expect a first update that only
/// repeats the current state. [`Validity::is_valid`] and
/// [`Validity::is_confirmation`] do the masking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Validity(pub i32);

impl Validity {
    /// The value is valid: the flag without bit 7 equals 1. The HMI's
    /// handlers act on an update only in this case.
    #[must_use]
    pub fn is_valid(self) -> bool {
        self.0 & !CONFIRMATION_FLAG == VALID_FLAG_VALID
    }

    /// The update is the answer to a `setNotification` (bit 7 set) and may
    /// only repeat the current state; it is not a new user action.
    #[must_use]
    pub fn is_confirmation(self) -> bool {
        self.0 & CONFIRMATION_FLAG == CONFIRMATION_FLAG
    }

    /// The flag as it was on the wire.
    #[must_use]
    pub fn raw(self) -> i32 {
        self.0
    }
}

/// The reply `asyncException(errorCode, errorMsg, requestType)` that every
/// DSI interface has: the service could not carry out a request.
/// `request_type` is expected to be one of the interface's `RT_` numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AsyncException {
    /// The service's error code.
    pub error_code: i32,
    /// A text, when the service sent one.
    pub error_msg: Option<String>,
    /// Which request failed.
    pub request_type: i32,
}

impl AsyncException {
    pub(crate) fn get(reader: &mut Reader<'_>) -> Result<Self, WireError> {
        Ok(AsyncException {
            error_code: reader.get_i32()?,
            error_msg: reader.get_optional_string()?,
            request_type: reader.get_i32()?,
        })
    }
}

/// Which attributes a `setNotification` or `clearNotification` names. The
/// three forms are three different methods on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attributes<'a> {
    /// The form without arguments: every attribute of the interface.
    All,
    /// The array form. The only form the HMI is known to send for a subset,
    /// so the one form a service is known to accept.
    List(&'a [i32]),
    /// The single-attribute form. The HMI never produces it.
    One(i32),
}

impl Attributes<'_> {
    /// Encode with the interface's three method ids (no-argument form,
    /// array form, single form).
    pub(crate) fn encode(self, all: u16, list: u16, one: u16) -> Result<(u16, Vec<u8>), WireError> {
        let mut writer = Writer::new();
        let method_id = match self {
            Attributes::All => all,
            Attributes::List(attributes) => {
                writer.put_optional_var_array(Some(attributes))?;
                list
            }
            Attributes::One(attribute) => {
                writer.put_i32(attribute);
                one
            }
        };
        Ok((method_id, writer.into_bytes()))
    }
}

/// Run a reply decoder over the arguments and insist that it read all of
/// them. Leftover bytes mean the layout in this crate is not the layout the
/// service uses, and an event built from a misread layout is worse than
/// none, so the call is dropped with a trace line instead.
pub(crate) fn decode_all<T>(
    args: &[u8],
    decode: impl FnOnce(&mut Reader<'_>) -> Result<T, WireError>,
) -> Result<T, DeliveryError> {
    let mut reader = Reader::new(args);
    let value = decode(&mut reader).map_err(DeliveryError::Malformed)?;
    reader.finish().map_err(DeliveryError::Malformed)?;
    Ok(value)
}

/// One DSI interface: its four UUIDs and its reply decoder.
pub trait DsiInterface {
    /// The interface name string of the vendor classes, for messages.
    const NAME: &'static str;
    /// UUID of the request interface (hosted by the service).
    const REQUEST_UUID: Uuid;
    /// Interface key of the request interface.
    const REQUEST_INTERFACE_KEY: Uuid;
    /// UUID of the reply interface (hosted by the client).
    const REPLY_UUID: Uuid;
    /// Interface key of the reply interface. No message of a client carries
    /// it; it is here because the specification lists it.
    const REPLY_INTERFACE_KEY: Uuid;
    /// What a call to the reply stub decodes to.
    type Event: Send + 'static;

    /// Decode one call to the reply stub.
    ///
    /// # Errors
    ///
    /// [`DeliveryError::UnknownMethod`] for an id that is not a reply of
    /// the interface, [`DeliveryError::Malformed`] for arguments that do
    /// not match the method.
    fn decode_event(method_id: u16, args: &[u8]) -> Result<Self::Event, DeliveryError>;

    /// The instance as the broker calls name it.
    #[must_use]
    fn instance_id(instance: u32) -> InstanceId {
        InstanceId::new(Self::REQUEST_UUID, instance, Self::REQUEST_INTERFACE_KEY)
    }
}

/// A client attached to one instance of a DSI interface. The typed request
/// methods are in the interface's module ([`crate::keypanel`],
/// [`crate::display`], [`crate::audio`]).
///
/// `&self` methods only send, under the link's write lock, so one client
/// can be shared between threads behind an `Arc`.
pub struct DsiClient<I: DsiInterface> {
    attachment: Attachment,
    interface: PhantomData<fn() -> I>,
}

impl<I: DsiInterface> fmt::Debug for DsiClient<I> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsiClient")
            .field("interface", &I::NAME)
            .field("attachment", &self.attachment)
            .finish()
    }
}

impl<I: DsiInterface> DsiClient<I> {
    /// Attach to instance number `instance` of the interface on `link` (the
    /// link to the agent that hosts it). Every call the service makes to
    /// the reply stub is decoded on the link's reader thread and pushed
    /// into `events`, in arrival order.
    ///
    /// The link's reader must be running.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the attach.
    pub fn attach(link: &Link, instance: u32, events: Sender<I::Event>) -> Result<Self, LinkError> {
        Self::attach_sink(
            link,
            instance,
            Box::new(move |method_id, args| {
                let event = I::decode_event(method_id, args)?;
                events.send(event).map_err(|_| DeliveryError::ReceiverGone)
            }),
        )
    }

    /// As [`DsiClient::attach`], with a function in place of the channel:
    /// `deliver` runs on the link's reader thread for every decoded event,
    /// so it can push straight into a queue type of the caller. It must not
    /// block for long.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the attach.
    pub fn attach_with(
        link: &Link,
        instance: u32,
        mut deliver: impl FnMut(I::Event) + Send + 'static,
    ) -> Result<Self, LinkError> {
        Self::attach_sink(
            link,
            instance,
            Box::new(move |method_id, args| {
                deliver(I::decode_event(method_id, args)?);
                Ok(())
            }),
        )
    }

    fn attach_sink(link: &Link, instance: u32, sink: CallSink) -> Result<Self, LinkError> {
        let attachment = link.attach_with_reply(
            InstanceRef::new(I::REQUEST_UUID, instance),
            I::REPLY_UUID,
            sink,
        )?;
        Ok(DsiClient {
            attachment,
            interface: PhantomData,
        })
    }

    /// Send a request by method id with already serialized arguments. The
    /// typed methods are built on this; it is public for requests they do
    /// not cover.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the call.
    pub fn call_raw(&self, method_id: u16, args: &[u8]) -> Result<(), LinkError> {
        self.attachment.call(method_id, args)
    }

    pub(crate) fn send(&self, encoded: Result<(u16, Vec<u8>), WireError>) -> Result<(), LinkError> {
        let (method_id, args) = encoded?;
        self.attachment.call(method_id, &args)
    }

    /// The attachment under the client (ids, link).
    #[must_use]
    pub fn attachment(&self) -> &Attachment {
        &self.attachment
    }

    /// This client's reply instance as a broker call would name it: the
    /// reply interface UUID, the masked handle sent in `CREATE_RRSTUB`, and
    /// the reply interface key. See
    /// [`crate::broker::BrokerClient::register_service`] for its one use.
    #[must_use]
    pub fn reply_instance_id(&self) -> Option<InstanceId> {
        self.attachment
            .reply_instance()
            .map(|reply| InstanceId::new(reply.uuid, reply.handle, I::REPLY_INTERFACE_KEY))
    }

    /// Detach from the service (`DESTROY_STUB`). Subscriptions are not
    /// cleared first; whether a service keeps them per client is not known
    /// from a unit, and the HMI never clears its own either.
    ///
    /// # Errors
    ///
    /// Any [`LinkError`] of the detach.
    pub fn detach(self) -> Result<(), LinkError> {
        self.attachment.detach()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validity_masks_the_confirmation_bit() {
        assert!(Validity(1).is_valid());
        assert!(!Validity(1).is_confirmation());
        assert!(Validity(0x81).is_valid());
        assert!(Validity(0x81).is_confirmation());
        assert!(!Validity(0x80).is_valid());
        assert!(Validity(0x80).is_confirmation());
        assert!(!Validity(2).is_valid());
        assert!(!Validity(0).is_valid());
        assert_eq!(Validity(0x81).raw(), 0x81);
    }
}
