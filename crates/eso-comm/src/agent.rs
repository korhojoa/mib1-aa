//! The identity of this process as a comm agent, and the id pools that all
//! of its links share (specification sections 1.1, 1.4, 3.1 and 3.3).
//!
//! Proxy ids and stub ids are per agent, not per connection, so two links of
//! one process must draw from the same pools; [`LocalAgent`] is the shared
//! owner. It also holds the agent id and epoch, which a broker may replace
//! in `BROKER_ACK`, and the per-interface counters behind reply handles.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::wire::Uuid;

/// Entries of the proxy pool and of the stub pool, as in the vendor agent
/// (`proxy_pool_size`, `stub_pool_size`). The value is not negotiated; it
/// only bounds how many attachments one process can hold at a time.
pub const ID_POOL_SIZE: usize = 256;

/// Bit 31 of a reply handle: "this is a dynamic reply instance".
pub const REPLY_HANDLE_FLAG: u32 = 0x8000_0000;

/// The handle of a client's reply instance: the per-interface counter, the
/// reply flag, and the client's agent id in bits 16 to 30.
///
/// Reference: agent 503 with counter 1 gives `0x81F7_0001`, the value in
/// `transcript-two-agents.txt`.
#[must_use]
pub fn masked_reply_handle(counter: u32, agent_id: u16) -> u32 {
    counter | REPLY_HANDLE_FLAG | (u32::from(agent_id) << 16)
}

/// Lock a mutex and keep going after a panic elsewhere: every structure in
/// this crate stays consistent between statements, so a poisoned lock holds
/// usable data, and a library must not turn one panic into many.
pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lowest-free-index allocation over a fixed pool, as the vendor's
/// `ShortPool` does it. The first id handed out is 0.
#[derive(Debug)]
pub(crate) struct IdPool {
    used: [bool; ID_POOL_SIZE],
}

impl IdPool {
    fn new() -> Self {
        IdPool {
            used: [false; ID_POOL_SIZE],
        }
    }

    fn allocate(&mut self) -> Option<u16> {
        let index = self.used.iter().position(|used| !used)?;
        self.used[index] = true;
        u16::try_from(index).ok()
    }

    fn reserve(&mut self, id: u16) -> bool {
        match self.used.get_mut(usize::from(id)) {
            Some(used) if !*used => {
                *used = true;
                true
            }
            _ => false,
        }
    }

    fn release(&mut self, id: u16) {
        if let Some(used) = self.used.get_mut(usize::from(id)) {
            *used = false;
        }
    }
}

#[derive(Debug)]
struct Identity {
    id: u16,
    epoch: u16,
}

#[derive(Debug)]
struct Inner {
    identity: Mutex<Identity>,
    proxies: Mutex<IdPool>,
    stubs: Mutex<IdPool>,
    reply_counters: Mutex<HashMap<Uuid, u32>>,
}

/// This process as a comm agent. Cheap to clone; all clones are one agent.
///
/// The agent id is configuration: it must be an id the unit's
/// `framework.json` knows (see [`crate::config`] for the spare ones). The
/// epoch starts at the configured value (0 on a fresh start) and is replaced
/// when a broker assigns one.
#[derive(Clone, Debug)]
pub struct LocalAgent {
    inner: Arc<Inner>,
}

impl LocalAgent {
    /// An agent with the given id and epoch and empty pools.
    #[must_use]
    pub fn new(agent_id: u16, epoch: u16) -> Self {
        LocalAgent {
            inner: Arc::new(Inner {
                identity: Mutex::new(Identity {
                    id: agent_id,
                    epoch,
                }),
                proxies: Mutex::new(IdPool::new()),
                stubs: Mutex::new(IdPool::new()),
                reply_counters: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The agent id in use now.
    #[must_use]
    pub fn id(&self) -> u16 {
        lock(&self.inner.identity).id
    }

    /// The epoch in use now.
    #[must_use]
    pub fn epoch(&self) -> u16 {
        lock(&self.inner.identity).epoch
    }

    /// Take over the id and epoch a broker assigned in `BROKER_ACK`. The
    /// vendor agent replaces its own values when they differ.
    pub(crate) fn adopt(&self, agent_id: u16, epoch: u16) {
        let mut identity = lock(&self.inner.identity);
        identity.id = agent_id;
        identity.epoch = epoch;
    }

    /// The next reply-handle counter for a reply interface: one counter per
    /// process and interface, first value 1 (the vendor's
    /// `nextDynamicHandle`).
    #[must_use]
    pub fn next_reply_counter(&self, reply_interface: &Uuid) -> u32 {
        let mut counters = lock(&self.inner.reply_counters);
        let counter = counters.entry(*reply_interface).or_insert(0);
        *counter = counter.wrapping_add(1);
        *counter
    }

    /// Set the counter of a reply interface so that the next value handed
    /// out is `next`.
    ///
    /// The value is the client's own choice and no service is known to check
    /// it, but a run that must reproduce another agent's bytes needs the
    /// same number: the HMI's proxies are expected to use 2 where a plain
    /// client uses 1 (specification 3.1).
    pub fn set_next_reply_counter(&self, reply_interface: &Uuid, next: u32) {
        lock(&self.inner.reply_counters).insert(*reply_interface, next.wrapping_sub(1));
    }

    /// Mark a proxy id as taken without using it, so that the next
    /// attachment gets a later id. Returns false when the id is already
    /// taken or outside the pool. Like
    /// [`LocalAgent::set_next_reply_counter`] this exists to reproduce a
    /// recorded exchange exactly.
    #[must_use = "false means the id was not reserved"]
    pub fn reserve_proxy_id(&self, id: u16) -> bool {
        lock(&self.inner.proxies).reserve(id)
    }

    /// Mark a stub id as taken without using it. See
    /// [`LocalAgent::reserve_proxy_id`].
    #[must_use = "false means the id was not reserved"]
    pub fn reserve_stub_id(&self, id: u16) -> bool {
        lock(&self.inner.stubs).reserve(id)
    }

    pub(crate) fn allocate_proxy_id(&self) -> Option<u16> {
        lock(&self.inner.proxies).allocate()
    }

    pub(crate) fn release_proxy_id(&self, id: u16) {
        lock(&self.inner.proxies).release(id);
    }

    pub(crate) fn allocate_stub_id(&self) -> Option<u16> {
        lock(&self.inner.stubs).allocate()
    }

    pub(crate) fn release_stub_id(&self, id: u16) {
        lock(&self.inner.stubs).release(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_hands_out_the_lowest_free_index() {
        let mut pool = IdPool::new();
        assert_eq!(pool.allocate(), Some(0));
        assert_eq!(pool.allocate(), Some(1));
        assert_eq!(pool.allocate(), Some(2));
        pool.release(1);
        assert_eq!(pool.allocate(), Some(1));
        assert_eq!(pool.allocate(), Some(3));
    }

    #[test]
    fn pool_is_exhausted_after_its_size() {
        let mut pool = IdPool::new();
        for expected in 0..ID_POOL_SIZE {
            assert_eq!(pool.allocate().map(usize::from), Some(expected));
        }
        assert_eq!(pool.allocate(), None);
        pool.release(200);
        assert_eq!(pool.allocate(), Some(200));
    }

    #[test]
    fn reply_handle_matches_the_recorded_value() {
        assert_eq!(masked_reply_handle(1, 503), 0x81F7_0001);
        assert_eq!(masked_reply_handle(1, 200), 0x80C8_0001);
        assert_eq!(masked_reply_handle(2, 200), 0x80C8_0002);
    }

    #[test]
    fn reply_counters_are_per_interface_and_start_at_one() {
        let agent = LocalAgent::new(503, 0);
        let first = Uuid::from_text("5ff7918a-abb4-545e-9661-bdbeef142ed1");
        let second = Uuid::from_text("f20ac96e-5798-5645-b002-79c3f154460f");
        assert_eq!(agent.next_reply_counter(&first), 1);
        assert_eq!(agent.next_reply_counter(&first), 2);
        assert_eq!(agent.next_reply_counter(&second), 1);
        agent.set_next_reply_counter(&second, 7);
        assert_eq!(agent.next_reply_counter(&second), 7);
    }

    #[test]
    fn clones_share_identity_and_pools() {
        let agent = LocalAgent::new(503, 0);
        let other = agent.clone();
        assert_eq!(agent.allocate_proxy_id(), Some(0));
        assert_eq!(other.allocate_proxy_id(), Some(1));
        other.adopt(504, 3);
        assert_eq!((agent.id(), agent.epoch()), (504, 3));
        assert!(agent.reserve_stub_id(0));
        assert!(!agent.reserve_stub_id(0));
        assert_eq!(other.allocate_stub_id(), Some(1));
    }
}
