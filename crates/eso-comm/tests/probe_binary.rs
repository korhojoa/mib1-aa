//! The `eso-comm-probe` binary, run as a process against the stand-in
//! peers: lookup through the broker, a context switch, and listening to the
//! key panel until the service goes away.

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use common::{call_frame, ints, BrokerSpec, PeerSpec, ServiceSpec, TestPeer, WAIT};
use eso_comm::message::InstanceRef;
use eso_comm::{display, keypanel};

const SERVICE_AGENT: u16 = 400;

fn broker_for(instance: InstanceRef) -> TestPeer {
    TestPeer::start(PeerSpec {
        agent_id: 100,
        epoch: 1,
        broker: Some(BrokerSpec {
            stub_id: 4,
            assign: None,
            directory: HashMap::from([(instance, SERVICE_AGENT)]),
        }),
        services: Vec::new(),
    })
}

fn service(spec: ServiceSpec) -> TestPeer {
    TestPeer::start(PeerSpec {
        agent_id: SERVICE_AGENT,
        epoch: 0,
        broker: None,
        services: vec![spec],
    })
}

fn probe(arguments: &[&str]) -> Child {
    Command::new(env!("CARGO_BIN_EXE_eso-comm-probe"))
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start eso-comm-probe")
}

/// The lines of a child's stdout, as they are printed.
fn lines_of(child: &mut Child) -> Receiver<String> {
    let stdout = child.stdout.take().expect("piped stdout");
    let (lines_tx, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { return };
            if lines_tx.send(line).is_err() {
                return;
            }
        }
    });
    lines
}

/// Read lines until one contains `needle`; returns everything read.
fn wait_for_line(lines: &Receiver<String>, needle: &str) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        match lines.recv_timeout(WAIT) {
            Ok(line) => {
                let found = line.contains(needle);
                seen.push(line);
                if found {
                    return seen;
                }
            }
            Err(error) => panic!("no line with '{needle}' ({error}); read: {seen:#?}"),
        }
    }
}

/// Wait for a child to exit, bounded; returns its exit code and stderr.
fn finish(mut child: Child) -> (Option<i32>, String) {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(status) = child.try_wait().expect("child status") {
            let mut stderr = String::new();
            if let Some(mut pipe) = child.stderr.take() {
                let _ = pipe.read_to_string(&mut stderr);
            }
            return (status.code(), stderr);
        }
        if Instant::now() >= deadline {
            // The child is this test's own process.
            let _ = child.kill();
            panic!("eso-comm-probe did not exit");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Every stdout line starts with the monotonic `[ssss.mmm]` stamp.
fn assert_stamped(lines: &[String]) {
    for line in lines {
        let stamp = line.as_bytes();
        assert!(
            stamp.len() > 11
                && stamp[0] == b'['
                && stamp[1..5].iter().all(u8::is_ascii_digit)
                && stamp[5] == b'.'
                && stamp[6..9].iter().all(u8::is_ascii_digit)
                && stamp[9] == b']'
                && stamp[10] == b' ',
            "no time stamp: {line}"
        );
    }
}

#[test]
fn lookup_prints_where_the_service_lives() {
    let instance = InstanceRef::new(keypanel::REQUEST_UUID, 0);
    let broker = broker_for(instance);
    let mut child = probe(&[
        "--broker",
        &broker.address,
        "--trace",
        "lookup",
        "keypanel",
        "0",
    ]);
    let lines = lines_of(&mut child);
    let seen = wait_for_line(
        &lines,
        "result: instance beff9a63-a8c2-503f-8909-dd7157fda6dc:0x0 lives at agent 400, endpoint tcp:10.0.0.16:21400",
    );
    assert_stamped(&seen);
    // The trace shows each frame with its link, direction and type.
    for needle in [
        "broker: tx INIT frame=10 rev=5 agent=503 epoch=0 | 00 05 01 f7 00 00",
        "broker: rx BROKER_ACK frame=47",
        "broker: tx CALL_METHOD frame=58 stub=4 method=0 args=49",
        "broker: tx CALL_METHOD frame=60 stub=4 method=1 args=51",
        "broker: rx CALL_METHOD frame=74 stub=0 method=2 args=65",
    ] {
        assert!(
            seen.iter().any(|line| line.contains(needle)),
            "no line with '{needle}' in {seen:#?}"
        );
    }
    let (code, stderr) = finish(child);
    assert_eq!(code, Some(0), "{stderr}");
}

#[test]
fn lookup_of_an_unregistered_instance_fails_with_the_brokers_answer() {
    let broker = broker_for(InstanceRef::new(keypanel::REQUEST_UUID, 0));
    let child = probe(&["--broker", &broker.address, "lookup", "audio", "0"]);
    let (code, stderr) = finish(child);
    assert_eq!(code, Some(1));
    assert!(
        stderr.contains("the broker says the instance is not registered"),
        "{stderr}"
    );
}

#[test]
fn switch_context_sends_the_request_and_prints_the_reply() {
    let instance = InstanceRef::new(display::REQUEST_UUID, 0);
    let broker = broker_for(instance);
    let services = service(ServiceSpec {
        instance,
        stub_id: 3,
        answers_attach: true,
        behaviour: Box::new(|method_id, args| {
            if method_id == display::method::SWITCH_CONTEXT {
                vec![(display::method::ACTIVE_CONTEXT, args.to_vec())]
            } else {
                Vec::new()
            }
        }),
    });
    let peer = format!("{SERVICE_AGENT}={}", services.address);
    let mut child = probe(&[
        "--broker",
        &broker.address,
        "--peer",
        &peer,
        "--wait",
        "1",
        "switch-context",
        "17",
        "0",
        "5",
    ]);
    let lines = lines_of(&mut child);
    let seen = wait_for_line(
        &lines,
        "display: ActiveContext { context_id: 17, display_id: 0, session_id: 5 }",
    );
    assert_stamped(&seen);
    assert!(seen
        .iter()
        .any(|line| line.contains("display: sent switchContext(17, 0, 5)")));
    let (code, stderr) = finish(child);
    assert_eq!(code, Some(0), "{stderr}");
    // The one request after the attach is the switch; nothing else.
    let mut calls = Vec::new();
    while let Ok(received) = services.received.try_recv() {
        if received[4] == 6 {
            calls.push(received);
        }
    }
    assert_eq!(calls, [call_frame(3, 24, &ints(&[17, 0, 5]))]);
}

#[test]
fn keypanel_prints_events_until_the_service_goes_away() {
    let instance = InstanceRef::new(keypanel::REQUEST_UUID, 0);
    let services = service(ServiceSpec {
        instance,
        stub_id: 9,
        answers_attach: true,
        behaviour: Box::new(|_, _| Vec::new()),
    });
    // Without the broker: the host is named on the command line.
    let peer = format!("{SERVICE_AGENT}={}", services.address);
    let mut child = probe(&["--no-broker", "--host", "400", "--peer", &peer, "keypanel"]);
    let lines = lines_of(&mut child);
    let mut seen = wait_for_line(
        &lines,
        "keypanel: subscribed to key (1), encoder (2), gesture (13)",
    );

    services.emit(
        instance,
        keypanel::method::UPDATE_GESTURE,
        &ints(&[13, 4, 400, 240, 0, 0, 0, 1]),
    );
    services.emit(
        instance,
        keypanel::method::UPDATE_KEY,
        &ints(&[1, 78, 1, 0x81]),
    );
    services.emit(
        instance,
        keypanel::method::UPDATE_ENCODER,
        &ints(&[1, 16, -3, 1]),
    );
    seen.extend(wait_for_line(
        &lines,
        "gesture kbd=13 id=4(PRESS) x=400 y=240 par1=0 par2=0 par3=0 flag=0x01 valid=true confirmation=false",
    ));
    seen.extend(wait_for_line(
        &lines,
        "key kbd=1 key=78 state=1 flag=0x81 valid=true confirmation=true",
    ));
    seen.extend(wait_for_line(
        &lines,
        "encoder kbd=1 key=16 increment=-3 flag=0x01 valid=true confirmation=false",
    ));

    // The service goes away: the probe says why and exits with an error.
    services.close();
    seen.extend(wait_for_line(
        &lines,
        "service: link ended: the peer closed the stream without EXIT",
    ));
    assert_stamped(&seen);
    let (code, stderr) = finish(child);
    assert_eq!(code, Some(1));
    assert!(stderr.contains("the service link ended"), "{stderr}");
}
