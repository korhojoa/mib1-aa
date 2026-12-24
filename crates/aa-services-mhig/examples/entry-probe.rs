//! Host protocol control using the real HMI Publisher and receiver feed.
use std::time::{Duration, Instant};

use aa_services_mhig::feed::HmiFeed;
use aa_services_mhig::InputMapping;
use aa_session::InputEvent;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let address = std::env::args().nth(1).ok_or("entry-probe HMI_ADDRESS")?;
    let seconds: u64 = std::env::args()
        .nth(2)
        .map_or(Ok(5), |value| value.parse())?;
    if !(1..=120).contains(&seconds) {
        return Err("wait must be between 1 and 120 seconds".into());
    }
    let (sender, queue) = aa_session::input_queue(|| {});
    let _active = queue.activate();
    let _feed = HmiFeed::connect_with_entry(&address, InputMapping::default(), sender, 64)?;
    let end = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < end {
        if let Some((_, event)) = queue.next() {
            if event == InputEvent::ShowProjection {
                println!("PASS actual HMI release reached the receiver as ShowProjection");
                return Ok(());
            }
            println!("HMI input observed: {event:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("no Android Auto entry release received".into())
}
