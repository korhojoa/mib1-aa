//! Shared helpers of the integration tests: the reference vector loader,
//! the transcript parser, a byte-exact scripted peer and a behavioural
//! stand-in peer (broker and services). Test code only; not a public API.

#![allow(dead_code)] // each test binary uses its own part of this module

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use eso_comm::broker::{
    AgentCall, BrokerRequest, ServiceAction, ServiceUpdate, BROKER_HANDLE, BROKER_INTERFACE_KEY,
    BROKER_UUID,
};
use eso_comm::link::Trace;
use eso_comm::message::{FrameError, FrameReader, InstanceRef, Message, ProxyError};

/// Upper bound of every wait in the tests. Nothing waits this long when the
/// code is right; a hang becomes a failure instead.
pub const WAIT: Duration = Duration::from_secs(10);

fn data_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join(name)
}

fn parse_hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|pair| u8::from_str_radix(pair, 16).unwrap_or_else(|_| panic!("bad hex '{pair}'")))
        .collect()
}

/// The bytes of `tests/data/<case>.hex`. The file's own `# bytes: N` line is
/// checked against what was parsed.
pub fn vector(case: &str) -> Vec<u8> {
    let path = data_path(&format!("{case}.hex"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let mut bytes = Vec::new();
    let mut declared = None;
    for line in text.lines() {
        if let Some(comment) = line.strip_prefix('#') {
            if let Some(count) = comment.trim().strip_prefix("bytes:") {
                declared = Some(count.trim().parse::<usize>().expect("byte count"));
            }
        } else {
            bytes.extend(parse_hex(line));
        }
    }
    assert_eq!(declared, Some(bytes.len()), "{case}: declared byte count");
    bytes
}

/// The message bytes of a framed vector, after checking its length field.
pub fn vector_body(case: &str) -> Vec<u8> {
    let frame = vector(case);
    let length = u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    assert_eq!(length, frame.len() - 4, "{case}: length field");
    frame[4..].to_vec()
}

/// One line of a transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TranscriptLine {
    /// Sending agent.
    pub from: u16,
    /// Receiving agent.
    pub to: u16,
    /// The whole frame, or `None` for "(end of stream)".
    pub frame: Option<Vec<u8>>,
}

/// Parse `tests/data/<name>`: lines of `<time> us  <from>-><to>  <hex>`.
pub fn transcript(name: &str) -> Vec<TranscriptLine> {
    let path = data_path(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let mut lines = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let (_, rest) = line.split_once(" us ").expect("time column");
        let rest = rest.trim_start();
        let (direction, payload) = rest.split_once(' ').expect("direction column");
        let (from, to) = direction.split_once("->").expect("from->to");
        let payload = payload.trim();
        lines.push(TranscriptLine {
            from: from.parse().expect("from agent"),
            to: to.parse().expect("to agent"),
            frame: if payload == "(end of stream)" {
                None
            } else {
                Some(parse_hex(payload))
            },
        });
    }
    lines
}

/// One whole frame for a message.
pub fn frame(message: &Message) -> Vec<u8> {
    message.encode_frame().expect("frame")
}

/// A `CALL_METHOD` frame.
pub fn call_frame(stub_id: u16, method_id: u16, args: &[u8]) -> Vec<u8> {
    frame(&Message::CallMethod {
        stub_id,
        method_id,
        args: args.to_vec(),
    })
}

/// Argument bytes of a call whose arguments are all int32 (most replies of
/// the three interfaces). Checked against the `note-*` vectors in
/// `call_vectors.rs`, so what the stand-in services send is vendor-accepted.
pub fn ints(values: &[i32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// A trace hook that collects every line, and the collected lines.
pub fn collecting_trace() -> (Trace, Arc<Mutex<Vec<String>>>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    let trace = Trace::new(move |line| sink.lock().unwrap().push(line.to_owned()));
    (trace, lines)
}

/// Block until a collected trace line contains `needle`, or fail after
/// [`WAIT`].
pub fn wait_for_trace(lines: &Arc<Mutex<Vec<String>>>, needle: &str) {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        if lines
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains(needle))
        {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no trace line with '{needle}' in {:?}",
            lines.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// One step of a byte-exact scripted peer.
pub enum Step {
    /// The client must send exactly these bytes next.
    Expect(Vec<u8>),
    /// Send these bytes to the client.
    Send(Vec<u8>),
    /// The client must close its end next (a read returns 0).
    ExpectEnd,
    /// Wait until the test signals (or drops) the paired sender.
    WaitFor(Receiver<()>),
    /// Close the connection.
    Close,
}

/// A peer that follows a fixed script on one accepted TCP connection and
/// compares every byte the client sends. `join` gives the verdict.
pub struct ScriptedPeer {
    /// `127.0.0.1:port` to connect to.
    pub address: String,
    thread: JoinHandle<Result<(), String>>,
}

impl ScriptedPeer {
    /// Listen on a free loopback port and run `steps` on the first
    /// connection.
    pub fn start(steps: Vec<Step>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address").to_string();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().map_err(|error| error.to_string())?;
            stream
                .set_read_timeout(Some(WAIT))
                .map_err(|error| error.to_string())?;
            for (index, step) in steps.into_iter().enumerate() {
                match step {
                    Step::Expect(expected) => {
                        let mut got = vec![0u8; expected.len()];
                        stream.read_exact(&mut got).map_err(|error| {
                            format!("step {index}: expected {expected:02x?}, read failed: {error}")
                        })?;
                        if got != expected {
                            return Err(format!(
                                "step {index}: client sent {got:02x?}, expected {expected:02x?}"
                            ));
                        }
                    }
                    Step::Send(bytes) => stream
                        .write_all(&bytes)
                        .map_err(|error| format!("step {index}: write failed: {error}"))?,
                    Step::ExpectEnd => {
                        let mut byte = [0u8; 1];
                        match stream.read(&mut byte) {
                            Ok(0) => {}
                            Ok(_) => {
                                return Err(format!(
                                    "step {index}: client sent {:#04x}, expected the end",
                                    byte[0]
                                ))
                            }
                            Err(error) => {
                                return Err(format!("step {index}: read failed: {error}"))
                            }
                        }
                    }
                    Step::WaitFor(signal) => {
                        // Ok or Disconnected both mean "go on".
                        let _ = signal.recv_timeout(WAIT);
                    }
                    Step::Close => {
                        let _ = stream.shutdown(Shutdown::Both);
                        return Ok(());
                    }
                }
            }
            Ok(())
        });
        ScriptedPeer { address, thread }
    }

    /// Wait for the script to end and return its verdict.
    pub fn join(self) -> Result<(), String> {
        self.thread
            .join()
            .unwrap_or_else(|_| Err("the scripted peer panicked".to_owned()))
    }
}

/// How a hosted service of the stand-in peer answers a request: the list of
/// (reply method id, argument bytes) to send to the client's reply stub.
pub type ServiceBehaviour = Box<dyn FnMut(u16, &[u8]) -> Vec<(u16, Vec<u8>)> + Send>;

/// One service instance the stand-in peer hosts.
pub struct ServiceSpec {
    /// The instance (request interface UUID, instance number).
    pub instance: InstanceRef,
    /// The stub id the peer hands out for it.
    pub stub_id: u16,
    /// What it sends back per request.
    pub behaviour: ServiceBehaviour,
    /// When false the peer never answers the stub creation.
    pub answers_attach: bool,
}

/// The broker part of the stand-in peer.
pub struct BrokerSpec {
    /// The stub id handed out for the broker instance.
    pub stub_id: u16,
    /// Id and epoch to assign in `BROKER_ACK`; `None` echoes `INIT`.
    pub assign: Option<(u16, u16)>,
    /// Which agent hosts which instance.
    pub directory: HashMap<InstanceRef, u16>,
}

/// Configuration of the stand-in peer.
pub struct PeerSpec {
    /// Its agent id.
    pub agent_id: u16,
    /// Its epoch.
    pub epoch: u16,
    /// Broker role, if any.
    pub broker: Option<BrokerSpec>,
    /// Hosted service instances.
    pub services: Vec<ServiceSpec>,
}

enum Input {
    Frame(Vec<u8>),
    End,
    Emit {
        instance: InstanceRef,
        method_id: u16,
        args: Vec<u8>,
    },
    Raw(Vec<u8>),
    Close,
}

/// A stand-in for a peer agent on TCP loopback: the answering side of the
/// handshake, optionally a broker, and services that accept an attach,
/// answer requests and emit notifications. It serves one connection.
pub struct TestPeer {
    /// `127.0.0.1:port` to connect to.
    pub address: String,
    /// Every frame the client sent, whole (with the length field), in
    /// arrival order, the three handshake frames included.
    pub received: Receiver<Vec<u8>>,
    /// Every frame the peer sent, whole, in order.
    pub sent: Receiver<Vec<u8>>,
    inputs: Sender<Input>,
    thread: JoinHandle<()>,
}

impl TestPeer {
    /// Listen on a free loopback port and serve the first connection.
    pub fn start(spec: PeerSpec) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address").to_string();
        let (inputs, input_rx) = mpsc::channel();
        let (received_tx, received) = mpsc::channel();
        let (sent_tx, sent) = mpsc::channel();
        let reader_inputs = inputs.clone();
        let thread = std::thread::spawn(move || {
            let Ok((stream, _)) = listener.accept() else {
                return;
            };
            stream.set_read_timeout(Some(WAIT * 3)).expect("timeout");
            let read_half = stream.try_clone().expect("clone");
            std::thread::spawn(move || {
                let mut frames = FrameReader::new(read_half);
                loop {
                    match frames.read_frame() {
                        Ok(body) => {
                            if reader_inputs.send(Input::Frame(body)).is_err() {
                                return;
                            }
                        }
                        Err(
                            FrameError::EndOfStream
                            | FrameError::Io(_)
                            | FrameError::Truncated { .. },
                        ) => {
                            let _ = reader_inputs.send(Input::End);
                            return;
                        }
                        Err(error) => panic!("the client sent a bad frame: {error}"),
                    }
                }
            });
            PeerState {
                spec,
                stream,
                received: received_tx,
                sent: sent_tx,
                client: None,
                client_agent_stub: None,
                queued_for_agent: Vec::new(),
                reply_stubs: HashMap::new(),
            }
            .run(&input_rx);
        });
        TestPeer {
            address,
            received,
            sent,
            inputs,
            thread,
        }
    }

    /// Have a hosted service send one call to the client's reply stub.
    pub fn emit(&self, instance: InstanceRef, method_id: u16, args: &[u8]) {
        let _ = self.inputs.send(Input::Emit {
            instance,
            method_id,
            args: args.to_vec(),
        });
    }

    /// Send raw bytes to the client, in order with everything else.
    pub fn send_raw(&self, bytes: &[u8]) {
        let _ = self.inputs.send(Input::Raw(bytes.to_vec()));
    }

    /// Close the connection without `EXIT`.
    pub fn close(&self) {
        let _ = self.inputs.send(Input::Close);
    }

    /// The next frame the client sent, or a failure after [`WAIT`].
    pub fn next_received(&self) -> Vec<u8> {
        self.received
            .recv_timeout(WAIT)
            .expect("a frame from the client")
    }

    /// The next frame the peer sent, or a failure after [`WAIT`].
    pub fn next_sent(&self) -> Vec<u8> {
        self.sent.recv_timeout(WAIT).expect("a frame from the peer")
    }

    /// Wait for the peer thread, which ends when the connection does.
    pub fn join(self) {
        drop(self.inputs);
        self.thread.join().expect("the stand-in peer panicked");
    }
}

struct PeerState {
    spec: PeerSpec,
    stream: TcpStream,
    received: Sender<Vec<u8>>,
    sent: Sender<Vec<u8>>,
    /// The client's agent id and epoch from `INIT`.
    client: Option<(u16, u16)>,
    /// The stub the client created for its Agent instance.
    client_agent_stub: Option<u16>,
    /// Broker answers that wait for that stub.
    queued_for_agent: Vec<AgentCall>,
    /// Per hosted instance, the client's reply stub.
    reply_stubs: HashMap<InstanceRef, u16>,
}

impl PeerState {
    fn send(&mut self, message: &Message) {
        let bytes = frame(message);
        let _ = self.sent.send(bytes.clone());
        // A write error means the client is gone; the read side reports it.
        let _ = self.stream.write_all(&bytes);
    }

    fn run(mut self, inputs: &Receiver<Input>) {
        loop {
            match inputs.recv_timeout(WAIT * 3) {
                Ok(Input::Frame(body)) => {
                    let mut whole = u32::try_from(body.len())
                        .expect("length")
                        .to_be_bytes()
                        .to_vec();
                    whole.extend_from_slice(&body);
                    let _ = self.received.send(whole);
                    if body.is_empty() {
                        continue;
                    }
                    let message = Message::decode(&body).expect("the client sent a bad message");
                    if !self.handle(message) {
                        break;
                    }
                }
                Ok(Input::Emit {
                    instance,
                    method_id,
                    args,
                }) => {
                    let stub_id = *self
                        .reply_stubs
                        .get(&instance)
                        .expect("emit for an instance nobody attached to");
                    self.send(&Message::CallMethod {
                        stub_id,
                        method_id,
                        args,
                    });
                }
                Ok(Input::Raw(bytes)) => {
                    let _ = self.stream.write_all(&bytes);
                }
                Ok(Input::Close | Input::End) | Err(_) => break,
            }
        }
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Handle one message from the client; false ends the connection.
    fn handle(&mut self, message: Message) -> bool {
        match message {
            Message::Init {
                protocol_revision,
                agent_id,
                agent_epoch,
            } => {
                assert_eq!(protocol_revision, 5);
                self.client = Some((agent_id, agent_epoch));
                self.send(&Message::AnnounceFeature {
                    agent_id: self.spec.agent_id,
                    feature: 1,
                    agent_epoch: self.spec.epoch,
                });
            }
            Message::SetFeature { value } => {
                assert_eq!(value, 1);
                if let Some(broker) = &self.spec.broker {
                    let (assigned_agent_id, assigned_agent_epoch) =
                        broker.assign.or(self.client).expect("INIT came first");
                    self.send(&Message::BrokerAck {
                        broker_agent_id: self.spec.agent_id,
                        broker: InstanceRef::new(BROKER_UUID, BROKER_HANDLE),
                        broker_interface_key: BROKER_INTERFACE_KEY,
                        assigned_agent_id,
                        assigned_agent_epoch,
                    });
                }
            }
            Message::CreateStub {
                proxy_id, instance, ..
            } => {
                let broker_stub = self
                    .spec
                    .broker
                    .as_ref()
                    .filter(|_| instance == InstanceRef::new(BROKER_UUID, BROKER_HANDLE))
                    .map(|broker| broker.stub_id);
                match broker_stub {
                    Some(stub_id) => self.send(&Message::StubCreated { proxy_id, stub_id }),
                    None => self.send(&Message::StubFailed {
                        proxy_id,
                        error_code: 8,
                    }),
                }
            }
            Message::CreateRrStub {
                proxy_id,
                instance,
                reply_stub_id,
                ..
            } => {
                let service = self
                    .spec
                    .services
                    .iter()
                    .find(|service| service.instance == instance)
                    .map(|service| (service.stub_id, service.answers_attach));
                match service {
                    Some((stub_id, true)) => {
                        self.reply_stubs.insert(instance, reply_stub_id);
                        // A Java service repeats the proxy id in the third
                        // field.
                        self.send(&Message::RrStubCreated {
                            proxy_id,
                            stub_id,
                            reply_proxy_id: proxy_id,
                        });
                    }
                    Some((_, false)) => {}
                    None => self.send(&Message::StubFailed {
                        proxy_id,
                        error_code: 8,
                    }),
                }
            }
            Message::StubCreated { stub_id, .. } => {
                // The answer to this peer's attach to the client's Agent
                // instance.
                self.client_agent_stub = Some(stub_id);
                self.send(&Message::ProxyAlive { stub_id });
                for call in std::mem::take(&mut self.queued_for_agent) {
                    self.send_agent_call(&call);
                }
            }
            Message::CallMethod {
                stub_id,
                method_id,
                args,
            } => self.handle_call(stub_id, method_id, &args),
            Message::Exit => return false,
            Message::ProxyAlive { .. }
            | Message::DestroyStub { .. }
            | Message::StubFailed { .. } => {}
            other => panic!("the client sent an unexpected {}", other.name()),
        }
        true
    }

    fn handle_call(&mut self, stub_id: u16, method_id: u16, args: &[u8]) {
        let is_broker_stub = self
            .spec
            .broker
            .as_ref()
            .is_some_and(|broker| broker.stub_id == stub_id);
        if is_broker_stub {
            self.handle_broker_call(method_id, args);
            return;
        }
        let Some(service) = self
            .spec
            .services
            .iter_mut()
            .find(|service| service.stub_id == stub_id)
        else {
            return;
        };
        let instance = service.instance;
        let replies = (service.behaviour)(method_id, args);
        let reply_stub = *self.reply_stubs.get(&instance).expect("call before attach");
        for (reply_method, reply_args) in replies {
            self.send(&Message::CallMethod {
                stub_id: reply_stub,
                method_id: reply_method,
                args: reply_args,
            });
        }
    }

    fn handle_broker_call(&mut self, method_id: u16, args: &[u8]) {
        let request = BrokerRequest::decode(method_id, args).expect("a broker request");
        match request {
            BrokerRequest::Announce(agent_instance) => {
                // Attach to the client's Agent instance, as a broker does.
                self.send(&Message::CreateStub {
                    agent_id: self.spec.agent_id,
                    proxy_id: 0,
                    instance: agent_instance.instance_ref(),
                });
            }
            BrokerRequest::LookupService { instance, .. } => {
                let home = self
                    .spec
                    .broker
                    .as_ref()
                    .and_then(|broker| broker.directory.get(&instance.instance_ref()).copied());
                let update = match home {
                    Some(home_agent_id) => ServiceUpdate {
                        action: ServiceAction::Registered,
                        reason: ProxyError::NormalOperation,
                        instance: Some(instance),
                        home_agent_id,
                    },
                    None => ServiceUpdate {
                        action: ServiceAction::NotRegistered,
                        reason: ProxyError::ServiceNotAvailable,
                        instance: Some(instance),
                        home_agent_id: 0,
                    },
                };
                let call = AgentCall::ServiceUpdate(Some(vec![Some(update)]));
                if self.client_agent_stub.is_some() {
                    self.send_agent_call(&call);
                } else {
                    self.queued_for_agent.push(call);
                }
            }
            BrokerRequest::RegisterService { .. } | BrokerRequest::UnregisterService { .. } => {}
        }
    }

    fn send_agent_call(&mut self, call: &AgentCall) {
        let stub_id = self.client_agent_stub.expect("agent stub");
        let (method_id, args) = call.encode().expect("agent call");
        self.send(&Message::CallMethod {
            stub_id,
            method_id,
            args,
        });
    }
}
