//! A microphone source owned by one projection session.

use std::io;

/// One timestamped 16 kHz mono signed little-endian PCM fragment.
pub struct MicrophonePacket {
    timestamp_us: u64,
    pcm: Vec<u8>,
}

impl MicrophonePacket {
    /// Validate an even, nonempty fragment of at most 20 ms.
    ///
    /// # Errors
    /// Returns invalid input for a partial sample or oversized fragment.
    pub fn new(timestamp_us: u64, pcm: Vec<u8>) -> io::Result<Self> {
        if pcm.is_empty() || pcm.len() > 640 || !pcm.len().is_multiple_of(2) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid microphone PCM fragment",
            ));
        }
        Ok(Self { timestamp_us, pcm })
    }

    pub(crate) fn body(self) -> Vec<u8> {
        let mut body = Vec::with_capacity(8 + self.pcm.len());
        body.extend_from_slice(&self.timestamp_us.to_be_bytes());
        body.extend_from_slice(&self.pcm);
        body
    }
}

/// Capture runs separately from the protocol loop. Its queue must be bounded.
/// A source must wake the transport when it queues a fragment. Closing stops
/// capture and discards every queued fragment before another open can succeed.
pub trait MicrophoneSource {
    /// Open only for a phone request; close on request and every session exit.
    ///
    /// # Errors
    /// Reports device or format failures. Failed opens must release resources.
    fn set_open(&mut self, open: bool) -> io::Result<()>;
    /// Take one captured fragment without waiting.
    fn next_packet(&mut self) -> Option<MicrophonePacket>;
}

#[derive(Default)]
pub(crate) struct Microphone {
    source: Option<Box<dyn MicrophoneSource>>,
    open: bool,
}

impl Microphone {
    pub(crate) fn configure(&mut self, source: Box<dyn MicrophoneSource>) {
        self.close();
        self.source = Some(source);
    }

    pub(crate) fn request(&mut self, open: bool) -> bool {
        if !open {
            self.close();
            return true;
        }
        if self.open {
            return true;
        }
        if let Some(source) = &mut self.source {
            match source.set_open(true) {
                Ok(()) => {
                    self.open = true;
                    return true;
                }
                Err(error) => super::trace(format_args!("microphone open failed: {error}")),
            }
            let _ = source.set_open(false);
        }
        false
    }

    pub(crate) fn close(&mut self) {
        self.open = false;
        if let Some(source) = &mut self.source {
            if let Err(error) = source.set_open(false) {
                super::trace(format_args!("microphone cleanup incomplete: {error}"));
            }
        }
    }

    pub(crate) fn next_body(&mut self) -> Option<Vec<u8>> {
        self.open
            .then(|| {
                self.source
                    .as_mut()?
                    .next_packet()
                    .map(MicrophonePacket::body)
            })
            .flatten()
    }
}

impl Drop for Microphone {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    struct Fake {
        events: Rc<RefCell<Vec<bool>>>,
        packets: VecDeque<MicrophonePacket>,
        fail: bool,
    }
    impl MicrophoneSource for Fake {
        fn set_open(&mut self, open: bool) -> io::Result<()> {
            self.events.borrow_mut().push(open);
            if !open {
                self.packets.clear();
            }
            if open && self.fail {
                return Err(io::Error::other("device busy"));
            }
            Ok(())
        }
        fn next_packet(&mut self) -> Option<MicrophonePacket> {
            self.packets.pop_front()
        }
    }

    #[test]
    fn packet_preserves_timestamp_and_pcm_wire_order() {
        assert_eq!(
            MicrophonePacket::new(0x0102_0304_0506_0708, vec![0x34, 0x12])
                .unwrap()
                .body(),
            [1, 2, 3, 4, 5, 6, 7, 8, 0x34, 0x12]
        );
        for bad in [vec![], vec![0], vec![0; 642]] {
            assert!(MicrophonePacket::new(0, bad).is_err());
        }
    }

    #[test]
    fn requests_gate_capture_and_close_discards_old_session() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut mic = Microphone::default();
        assert!(!mic.request(true));
        mic.configure(Box::new(Fake {
            events: events.clone(),
            packets: VecDeque::from([
                MicrophonePacket::new(1, vec![1, 2]).unwrap(),
                MicrophonePacket::new(2, vec![3, 4]).unwrap(),
            ]),
            fail: false,
        }));
        assert!(mic.next_body().is_none());
        assert!(mic.request(true));
        assert!(mic.request(true));
        assert!(mic.next_body().is_some());
        assert!(mic.request(false));
        assert!(mic.next_body().is_none());
        assert!(mic.request(true));
        assert!(mic.next_body().is_none());
        drop(mic);
        assert_eq!(*events.borrow(), [true, false, true, false]);
    }

    #[test]
    fn failed_open_is_not_acknowledged_and_is_cleaned_up() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let mut mic = Microphone::default();
        mic.configure(Box::new(Fake {
            events: events.clone(),
            packets: VecDeque::new(),
            fail: true,
        }));
        assert!(!mic.request(true));
        assert!(mic.next_body().is_none());
        assert_eq!(*events.borrow(), [true, false]);
    }
}
