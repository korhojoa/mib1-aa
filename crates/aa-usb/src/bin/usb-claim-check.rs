#[cfg(target_os = "nto")]
fn switch_held(
    host: &qnx_usbdi::Host,
    instance: &qnx_usbdi::Instance,
    path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use qnx_usbdi::Event;
    use std::time::{Duration, Instant};
    let owner = host.attach(instance)?;
    let normal = owner.descriptor();
    // Only the inventoried bench phone is eligible for this state-changing check.
    if (normal.vendor, normal.product) != (0x04e8, 0x6860) {
        return Err("state-changing check requires the inventoried Samsung bench phone".into());
    }
    println!("owned normal-mode interface held; shared AOA switch follows");
    if !aa_usb::switch_busy_phone(Some(path), instance)? {
        return Err("shared AOA switch was not accepted".into());
    }
    drop(owner);
    let deadline = Instant::now() + Duration::from_secs(8);
    let accessory = 'found: loop {
        for event in host.next_events(Some(deadline.saturating_duration_since(Instant::now()))) {
            if let Event::Inserted(i) = event {
                if i.iface() == 0 {
                    if let Ok(device) = host.attach(&i) {
                        if device.descriptor().vendor == aa_usb::AA_VENDOR {
                            break 'found device;
                        }
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("no accessory after shared switch".into());
        }
    };
    let endpoints = accessory.endpoints(0, 0)?;
    if !endpoints.iter().any(|e| e.is_bulk() && e.is_in())
        || !endpoints.iter().any(|e| e.is_bulk() && e.is_out())
    {
        return Err("accessory lacks bulk pair".into());
    }
    println!("PASS: shared AOA while exclusively held; new exclusive accessory has bulk IN/OUT");
    // No AA session was started. Restore the phone's original normal USB mode.
    accessory.select_config(1)?;
    drop(accessory);
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        for event in host.next_events(Some(deadline.saturating_duration_since(Instant::now()))) {
            if let Event::Inserted(i) = event {
                if i.iface() == 0 {
                    if let Ok(device) = host.attach(&i) {
                        let restored = device.descriptor();
                        if (restored.vendor, restored.product) == (normal.vendor, normal.product) {
                            println!("PASS: phone restored to normal USB mode");
                            return Ok(());
                        }
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("phone normal-mode restoration timed out".into());
        }
    }
}

// Native ownership checks; the default mode is read-only.
#[cfg(target_os = "nto")]
#[path = "../shared.rs"]
mod shared;

#[cfg(target_os = "nto")]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use qnx_usbdi::{Event, Host, Ident};
    use std::time::{Duration, Instant};
    let args: Vec<String> = std::env::args().collect();
    if !(args.len() == 4
        || (args.len() == 5
            && matches!(
                args[4].as_str(),
                "--switch-held-phone" | "--cycle-phone-port" | "--hold-phone"
            )))
    {
        return Err("usage: usb-claim-check STACK BUS DEVICE (read-only)".into());
    }
    let bus: u8 = args[2].parse()?;
    let address: u8 = args[3].parse()?;
    if args.get(4).map(String::as_str) == Some("--cycle-phone-port") {
        return cycle_phone_port(&args[1], bus, address);
    }
    let host = Host::connect(Some(&args[1]), Ident::default())?;
    let deadline = Instant::now() + Duration::from_secs(2);
    let instance = loop {
        let events = host.next_events(Some(deadline.saturating_duration_since(Instant::now())));
        if let Some(instance) = events.into_iter().find_map(|event| match event {
            Event::Inserted(i) if i.path() == bus && i.devno() == address && i.iface() == 0 => {
                Some(i)
            }
            _ => None,
        }) {
            break instance;
        }
        if Instant::now() >= deadline {
            return Err("requested interface was not offered".into());
        }
    };
    if args.get(4).map(String::as_str) == Some("--hold-phone") {
        let owner = host.attach(&instance)?;
        let descriptor = owner.descriptor();
        if (descriptor.vendor, descriptor.product) != (0x04e8, 0x6860) {
            return Err("hold check requires the inventoried bench phone".into());
        }
        println!("READY: normal-mode phone interface held exclusively");
        let deadline = Instant::now() + Duration::from_secs(20);
        while !owner.gone() {
            let _ = host.next_events(Some(deadline.saturating_duration_since(Instant::now())));
            if Instant::now() >= deadline {
                return Err("phone holder timed out".into());
            }
        }
        println!("PASS: held normal-mode interface removed by phone re-enumeration");
        return Ok(());
    }
    if args.len() == 5 {
        return switch_held(&host, &instance, &args[1]);
    }
    match host.attach(&instance) {
        Err(qnx_usbdi::Error::Errno(16)) => {
            println!("exclusive attach: EBUSY (existing owner retained)");
        }
        Err(e) => return Err(e.into()),
        Ok(_) => {
            return Err("exclusive attach succeeded; no ownership conflict to exercise".into())
        }
    }
    let control = shared::SharedControl::open(Some(&args[1]), &instance)?;
    let descriptor = control.descriptor();
    println!(
        "shared attach: OK {:04x}:{:04x}",
        descriptor.vendor, descriptor.product
    );
    let mut status = [0; 2];
    // Standard device GET_STATUS only; no feature, configuration or vendor writes.
    let bytes = control.control(0, 0, (0, 0), &mut status, true, 1000)?;
    if bytes != 2 {
        return Err("short GET_STATUS response".into());
    }
    println!("shared EP0 GET_STATUS: completed bytes={bytes}");
    drop(control);
    drop(host);
    println!("PASS usb-claim-check 0.1.0+2: shared EP0 I/O; existing owner retained");
    Ok(())
}
fn main() {
    #[cfg(target_os = "nto")]
    if let Err(error) = run() {
        eprintln!("usb-claim-check: {error}");
        std::process::exit(1);
    }
    #[cfg(not(target_os = "nto"))]
    {
        eprintln!("usb-claim-check requires native QNX libusbdi");
        std::process::exit(1);
    }
}

#[cfg(target_os = "nto")]
fn cycle_phone_port(path: &str, bus: u8, address: u8) -> Result<(), Box<dyn std::error::Error>> {
    use qnx_usbdi::{ffi as f, Instance};
    use std::time::Duration;
    struct Restore<'a>(&'a shared::SharedControl, bool);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            if self.1 {
                let result = self.0.control(3, 0x23, (8, 4), &mut [], false, 1000);
                eprintln!("phone port power restoration: {result:?}");
            }
        }
    }
    let wildcard = u32::MAX;
    let instance = Instance::from_raw(f::UsbdDeviceInstance {
        path: bus,
        devno: address,
        generation: u16::MAX,
        ident: f::UsbdDeviceIdent {
            vendor: wildcard,
            device: wildcard,
            dclass: wildcard,
            subclass: wildcard,
            protocol: wildcard,
        },
        config: wildcard,
        iface: wildcard,
        alternate: wildcard,
    });
    let hub = shared::SharedControl::open(Some(path), &instance)?;
    let descriptor = hub.descriptor();
    if (descriptor.vendor, descriptor.product, descriptor.class) != (0x0424, 0x9514, 9) {
        return Err("refusing port operation: expected the inventoried LAN9514 hub".into());
    }
    // Port 4 is the phone in the retained inventory. Port 1 carries Ethernet.
    // Never use a root-port operation or touch any other hub port.
    let mut status = [0; 4];
    if hub.control(0, 0x23, (0, 4), &mut status, true, 1000)? != 4 || status[0] & 1 == 0 {
        return Err("phone port is not connected".into());
    }
    let mut restore = Restore(&hub, true);
    hub.control(1, 0x23, (8, 4), &mut [], false, 1000)?;
    println!("phone-only port 4 power off; network port 1 unchanged");
    std::thread::sleep(Duration::from_secs(2));
    hub.control(3, 0x23, (8, 4), &mut [], false, 1000)?;
    restore.1 = false;
    println!("phone-only port 4 power restored");
    Ok(())
}
