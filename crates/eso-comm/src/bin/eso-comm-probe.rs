//! `eso-comm-probe`: a diagnostic for the first run of the comm client on a
//! unit.
//!
//! It connects, looks up and listens. The two actions that change what the
//! unit does are named for what they do (`switch-context`,
//! `declare-context`) and nothing else sends a state-changing request. Every
//! printed line carries a monotonic `[ssss.mmm]` time since the start of the
//! process, so that lines of one run can be set against each other.

use std::fmt::Write as _;
use std::io::Write as _;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use eso_comm::agent::LocalAgent;
use eso_comm::broker::{BrokerClient, BrokerEvent, InstanceId};
use eso_comm::config;
use eso_comm::display::{self, DisplayContext, DisplayEvent, DisplayManagement};
use eso_comm::dsi::DsiInterface;
use eso_comm::keypanel::{self, KeyPanel, KeyPanelEvent, KeyPanelInterface};
use eso_comm::link::{Link, LinkEnd, LinkOptions, Trace};
use eso_comm::transport::{Endpoint, Transport, ZeroRead};
use eso_comm::wire::Uuid;

const HELP: &str = "\
eso-comm-probe: connect to the unit's comm broker and services, look up, listen.

Usage: eso-comm-probe [options] <action> [arguments]

Actions, and what each one changes on the unit:
  lookup <iface> <instance>
      Ask the broker which agent hosts a service instance. Changes nothing.
  keypanel
      Attach to DSIKeyPanel, subscribe to key, encoder and gesture, print each event. Changes: adds this client's subscription at the key-panel service (request 12 and nothing else); no setting is written.
  contexts
      Attach to DSIDisplayManagement and print every reply (activeContext and the others). Changes nothing: no request is sent after the attach.
  switch-context <context> <display> <session>
      CHANGES WHAT THE DISPLAY SHOWS: sends switchContext(context, display, session) and prints the replies.
  declare-context <id> <displayable>...
      CHANGES THE DISPLAY MANAGER'S CONTEXT TABLE: sends declareContexts with the HMI's 15 High EU contexts followed by context <id> with the given displayables.

Every action (unless --no-broker) first connects to the broker and announces
this agent there, as every comm client does: the broker then knows the agent
id in use, and the service sees one more attached client. keypanel and
contexts run until interrupted or until a link ends.

<iface> is keypanel, display, audio, or <interface uuid>[/<interface key uuid>].

Options:
  --agent-id <n>          agent id to use (default 503, the spare 'testclient')
  --epoch <n>             epoch before the broker assigns one (default 0)
  --broker <endpoint>     broker endpoint (default /dev/eso/broker)
  --broker-id <n>         broker agent id (default 100)
  --no-broker             do not connect to the broker; needs --host
  --host <n>              skip the lookup: the service is hosted by agent <n>
  --peer <n>=<endpoint>   endpoint of agent <n>, overrides the defaults; repeatable
  --own-context-only      declare-context: send only the given context, not the HMI's
  --register              also register this agent's Agent instance and reply instances at the broker, as the Java agent does (adds those entries to the broker's directory)
  --zero-read-retry <ms>  on a /dev/eso file, take a 0-byte read as 'no data' and read again after <ms>
  --no-proxy-alive        do not send PROXY_ALIVE after a stub was created
  --wait <seconds>        bound on connect, lookup, attach and reply waits (default 5)
  --trace                 print one line per frame sent and received
  -h, --help              this text

An endpoint is /path, file:/path, address:port or tcp:address:port.
Default endpoints: agent 100 /dev/eso/broker, agent 103
/dev/eso/displaymanagement, agent 400 10.0.0.16:21400.
";

/// What the probe was asked to do.
enum Action {
    Lookup(InstanceId),
    KeyPanel,
    Contexts,
    SwitchContext {
        context_id: i32,
        display_id: i32,
        session_id: i32,
    },
    DeclareContext {
        id: i32,
        displayables: Vec<i32>,
    },
}

/// The command-line options. The flags are independent switches of the
/// command line, not a state that an enum would describe better.
#[allow(clippy::struct_excessive_bools)]
struct Options {
    agent_id: u16,
    epoch: u16,
    broker_endpoint: Endpoint,
    broker_id: u16,
    use_broker: bool,
    host: Option<u16>,
    peers: Vec<(u16, Endpoint)>,
    own_context_only: bool,
    register: bool,
    zero_read: ZeroRead,
    proxy_alive: bool,
    wait: Duration,
    trace: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            agent_id: config::SPARE_AGENT_TESTCLIENT,
            epoch: config::INITIAL_EPOCH,
            broker_endpoint: Endpoint::File(config::BROKER_PATH.into()),
            broker_id: config::BROKER_AGENT_ID,
            use_broker: true,
            host: None,
            peers: Vec::new(),
            own_context_only: false,
            register: false,
            zero_read: ZeroRead::EndOfStream,
            proxy_alive: true,
            wait: Duration::from_secs(5),
            trace: false,
        }
    }
}

/// Everything that can happen while the probe listens, in one channel, so
/// that one loop waits for all of it without polling.
enum Occurrence {
    KeyPanel(KeyPanelEvent),
    Display(DisplayEvent),
    Broker(BrokerEvent),
    LinkEnded(&'static str, LinkEnd),
}

/// The process clock behind the `[ssss.mmm]` stamps.
#[derive(Clone, Copy)]
struct Clock(Instant);

impl Clock {
    fn line(self, text: &str) {
        let elapsed = self.0.elapsed();
        let mut stdout = std::io::stdout().lock();
        // A closed stdout is the reader's way to stop the probe; there is
        // nobody left to tell.
        let _ = writeln!(
            stdout,
            "[{:04}.{:03}] {text}",
            elapsed.as_secs(),
            elapsed.subsec_millis()
        );
    }
}

fn parse_number<T: std::str::FromStr>(what: &str, text: &str) -> Result<T, String> {
    text.parse()
        .map_err(|_| format!("{what}: '{text}' is not a valid number"))
}

fn parse_interface(text: &str, instance: u32) -> Result<InstanceId, String> {
    let (uuid, key) = match text {
        "keypanel" => (keypanel::REQUEST_UUID, keypanel::REQUEST_INTERFACE_KEY),
        "display" => (display::REQUEST_UUID, display::REQUEST_INTERFACE_KEY),
        "audio" => (
            eso_comm::audio::REQUEST_UUID,
            eso_comm::audio::REQUEST_INTERFACE_KEY,
        ),
        other => {
            let (uuid, key) = other.split_once('/').unwrap_or((other, ""));
            let uuid: Uuid = uuid
                .parse()
                .map_err(|error| format!("interface '{uuid}': {error}"))?;
            // Without a key the complete layout is sent with an all-zero
            // key; the unit is configured to ignore interface keys.
            let key = if key.is_empty() {
                Uuid::NIL
            } else {
                key.parse()
                    .map_err(|error| format!("interface key '{key}': {error}"))?
            };
            (uuid, key)
        }
    };
    Ok(InstanceId::new(uuid, instance, key))
}

/// Parse the command line. `Ok(None)` means "print the help".
fn parse_arguments(arguments: &[String]) -> Result<Option<(Options, Action)>, String> {
    let mut options = Options::default();
    let mut positional: Vec<&str> = Vec::new();
    let mut rest = arguments.iter().map(String::as_str);
    while let Some(argument) = rest.next() {
        let mut value = |name: &str| rest.next().ok_or_else(|| format!("{name} needs a value"));
        match argument {
            "-h" | "--help" => return Ok(None),
            "--agent-id" => options.agent_id = parse_number("--agent-id", value("--agent-id")?)?,
            "--epoch" => options.epoch = parse_number("--epoch", value("--epoch")?)?,
            "--broker" => {
                options.broker_endpoint = value("--broker")?
                    .parse()
                    .map_err(|error| format!("--broker: {error}"))?;
            }
            "--broker-id" => {
                options.broker_id = parse_number("--broker-id", value("--broker-id")?)?;
            }
            "--no-broker" => options.use_broker = false,
            "--host" => options.host = Some(parse_number("--host", value("--host")?)?),
            "--peer" => {
                let text = value("--peer")?;
                let (agent, endpoint) = text
                    .split_once('=')
                    .ok_or_else(|| format!("--peer: '{text}' is not <agent id>=<endpoint>"))?;
                options.peers.push((
                    parse_number("--peer agent id", agent)?,
                    endpoint
                        .parse()
                        .map_err(|error| format!("--peer: {error}"))?,
                ));
            }
            "--own-context-only" => options.own_context_only = true,
            "--register" => options.register = true,
            "--zero-read-retry" => {
                let millis: u64 = parse_number("--zero-read-retry", value("--zero-read-retry")?)?;
                options.zero_read = ZeroRead::RetryAfter(Duration::from_millis(millis));
            }
            "--no-proxy-alive" => options.proxy_alive = false,
            "--wait" => {
                let seconds: u64 = parse_number("--wait", value("--wait")?)?;
                options.wait = Duration::from_secs(seconds);
            }
            "--trace" => options.trace = true,
            // A negative number is an argument of the action (a context
            // or session id), not an option.
            other if other.starts_with("--") => return Err(format!("unknown option {other}")),
            other => positional.push(other),
        }
    }
    let Some((&name, arguments)) = positional.split_first() else {
        return Err("no action given".to_owned());
    };
    let action = match (name, arguments) {
        ("lookup", [interface, instance]) => Action::Lookup(parse_interface(
            interface,
            parse_number("instance", instance)?,
        )?),
        ("keypanel", []) => Action::KeyPanel,
        ("contexts", []) => Action::Contexts,
        ("switch-context", [context, display, session]) => Action::SwitchContext {
            context_id: parse_number("context", context)?,
            display_id: parse_number("display", display)?,
            session_id: parse_number("session", session)?,
        },
        ("declare-context", [id, displayables @ ..]) if !displayables.is_empty() => {
            Action::DeclareContext {
                id: parse_number("context id", id)?,
                displayables: displayables
                    .iter()
                    .map(|text| parse_number("displayable", text))
                    .collect::<Result<_, _>>()?,
            }
        }
        ("lookup" | "keypanel" | "contexts" | "switch-context" | "declare-context", _) => {
            return Err(format!("wrong arguments for {name}; see --help"))
        }
        _ => return Err(format!("unknown action {name}; see --help")),
    };
    if !options.use_broker && options.host.is_none() && !matches!(action, Action::Lookup(_)) {
        return Err("--no-broker needs --host <agent id>".to_owned());
    }
    if !options.use_broker && matches!(action, Action::Lookup(_)) {
        return Err("lookup needs the broker".to_owned());
    }
    Ok(Some((options, action)))
}

/// The probe's connections: the agent, the broker link when one is used,
/// and the channel everything reports into.
struct Probe {
    options: Options,
    clock: Clock,
    agent: LocalAgent,
    occurrences: Sender<Occurrence>,
    broker: Option<(Link, BrokerClient)>,
}

impl Probe {
    fn link_options(&self, name: &'static str, mut link_options: LinkOptions) -> LinkOptions {
        link_options.send_proxy_alive = self.options.proxy_alive;
        link_options.attach_timeout = self.options.wait;
        if self.options.trace {
            let clock = self.clock;
            link_options.trace = Some(Trace::new(move |line| {
                clock.line(&format!("{name}: {line}"));
            }));
        }
        link_options
    }

    /// Open a link and start its reader thread. The reader reports the end
    /// of the link into the occurrence channel.
    fn open(
        &self,
        name: &'static str,
        endpoint: &Endpoint,
        link_options: LinkOptions,
    ) -> Result<Link, String> {
        self.clock
            .line(&format!("{name}: connecting to {endpoint}"));
        let transport = Transport::open(endpoint, Some(self.options.wait), self.options.zero_read)
            .map_err(|error| format!("{name}: cannot open {endpoint}: {error}"))?;
        let (link, reader) = Link::connect(
            transport,
            &self.agent,
            self.link_options(name, link_options),
        )
        .map_err(|error| format!("{name}: {error}"))?;
        let peer = link.peer();
        self.clock.line(&format!(
            "{name}: handshake done with agent {} (epoch {}, serializer {})",
            peer.agent_id, peer.agent_epoch, peer.serializer
        ));
        let occurrences = self.occurrences.clone();
        std::thread::Builder::new()
            .name(format!("eso-comm {name}"))
            .spawn(move || {
                let end = reader.run();
                let _ = occurrences.send(Occurrence::LinkEnded(name, end));
            })
            .map_err(|error| format!("{name}: cannot start the reader thread: {error}"))?;
        Ok(link)
    }

    /// Connect to the broker and announce this agent.
    fn start_broker(&mut self) -> Result<(), String> {
        let link = self.open(
            "broker",
            &self.options.broker_endpoint,
            LinkOptions::to_broker(self.options.broker_id),
        )?;
        if let Some(ack) = link.peer().broker_ack {
            self.clock.line(&format!(
                "broker: BROKER_ACK assigns agent id {} epoch {}",
                ack.assigned_agent_id, ack.assigned_agent_epoch
            ));
        }
        let (events, forwarded) = mpsc::channel();
        let occurrences = self.occurrences.clone();
        std::thread::Builder::new()
            .name("eso-comm broker events".to_owned())
            .spawn(move || {
                for event in forwarded {
                    if occurrences.send(Occurrence::Broker(event)).is_err() {
                        return;
                    }
                }
            })
            .map_err(|error| format!("broker: cannot start the event thread: {error}"))?;
        let client =
            BrokerClient::start(&link, Some(events)).map_err(|error| format!("broker: {error}"))?;
        self.clock
            .line(&format!("broker: announced as agent {}", self.agent.id()));
        let own_agent_instance = client.own_agent_instance();
        self.broker = Some((link, client));
        self.register("the Agent instance", Some(own_agent_instance))
    }

    /// With `--register`: tell the broker that this agent hosts `instance`,
    /// as the Java agent does for its Agent instance and its reply
    /// instances.
    fn register(&self, what: &str, instance: Option<InstanceId>) -> Result<(), String> {
        let (true, Some((_, broker)), Some(instance)) =
            (self.options.register, &self.broker, instance)
        else {
            return Ok(());
        };
        broker
            .register_service(&instance)
            .map_err(|error| format!("broker: {error}"))?;
        self.clock.line(&format!(
            "broker: registered {what} {}",
            instance.instance_ref()
        ));
        Ok(())
    }

    /// The agent that hosts an instance: `--host`, or the broker's answer.
    fn home_of(&self, instance: &InstanceId) -> Result<u16, String> {
        if let Some(host) = self.options.host {
            self.clock
                .line(&format!("lookup skipped: --host names agent {host}"));
            return Ok(host);
        }
        let Some((_, broker)) = &self.broker else {
            return Err("no broker link and no --host".to_owned());
        };
        let home = broker
            .locate(instance, self.options.wait)
            .map_err(|error| format!("broker: {error}"))?
            .map_err(|error| format!("lookup of {}: {error}", instance.instance_ref()))?;
        self.clock.line(&format!(
            "broker: {} is hosted by agent {home}",
            instance.instance_ref()
        ));
        Ok(home)
    }

    fn endpoint_of(&self, agent_id: u16) -> Result<Endpoint, String> {
        self.options
            .peers
            .iter()
            .find(|(id, _)| *id == agent_id)
            .map(|(_, endpoint)| endpoint.clone())
            .or_else(|| config::default_endpoint(agent_id))
            .ok_or_else(|| {
                format!("no endpoint known for agent {agent_id}; give --peer {agent_id}=<endpoint>")
            })
    }

    /// The link to the agent that hosts an instance. One connection per
    /// peer agent: when the broker's agent hosts it, the broker link is
    /// used.
    fn service_link(&self, instance: &InstanceId) -> Result<Link, String> {
        let home = self.home_of(instance)?;
        if let Some((link, _)) = &self.broker {
            if link.peer().agent_id == home {
                return Ok(link.clone());
            }
        }
        self.open(
            "service",
            &self.endpoint_of(home)?,
            LinkOptions::to_peer(home),
        )
    }
}

fn gesture_name(gesture_id: i32) -> &'static str {
    match gesture_id {
        keypanel::gesture::UNKNOWN => "UNKNOWN",
        keypanel::gesture::TAP => "TAP",
        keypanel::gesture::DOUBLETAP => "DOUBLETAP",
        keypanel::gesture::RELEASE => "RELEASE",
        keypanel::gesture::PRESS => "PRESS",
        keypanel::gesture::DRAG => "DRAG",
        keypanel::gesture::FLICK => "FLICK",
        keypanel::gesture::ROTATE => "ROTATE",
        keypanel::gesture::PRESS2 => "PRESS2",
        keypanel::gesture::DRAG2 => "DRAG2",
        keypanel::gesture::FLICK2 => "FLICK2",
        keypanel::gesture::ZOOM => "ZOOM",
        keypanel::gesture::RIGHTCLICK => "RIGHTCLICK",
        keypanel::gesture::MOUSE_POSITION => "MOUSE_POSITION",
        _ => "?",
    }
}

fn describe_key_panel_event(event: &KeyPanelEvent) -> String {
    let mut text = String::new();
    let validity = match event {
        KeyPanelEvent::Key {
            keyboard_id,
            key_id,
            state,
            validity,
        } => {
            let _ = write!(text, "key kbd={keyboard_id} key={key_id} state={state}");
            Some(validity)
        }
        KeyPanelEvent::Encoder {
            keyboard_id,
            key_id,
            increment,
            validity,
        } => {
            let _ = write!(
                text,
                "encoder kbd={keyboard_id} key={key_id} increment={increment}"
            );
            Some(validity)
        }
        KeyPanelEvent::Gesture {
            keyboard_id,
            gesture_id,
            x,
            y,
            par1,
            par2,
            par3,
            validity,
        } => {
            let _ = write!(
                text,
                "gesture kbd={keyboard_id} id={gesture_id}({}) x={x} y={y} par1={par1} par2={par2} par3={par3}",
                gesture_name(*gesture_id)
            );
            Some(validity)
        }
        other => {
            let _ = write!(text, "{other:?}");
            None
        }
    };
    if let Some(validity) = validity {
        let _ = write!(
            text,
            " flag={:#04x} valid={} confirmation={}",
            validity.raw(),
            validity.is_valid(),
            validity.is_confirmation()
        );
    }
    text
}

fn report(clock: Clock, occurrence: &Occurrence) {
    match occurrence {
        Occurrence::KeyPanel(event) => clock.line(&describe_key_panel_event(event)),
        Occurrence::Display(event) => clock.line(&format!("display: {event:?}")),
        Occurrence::Broker(event) => clock.line(&format!("broker: {event:?}")),
        Occurrence::LinkEnded(name, end) => clock.line(&format!("{name}: link ended: {end}")),
    }
}

/// Print what happens until a link ends. `until` bounds the listening for
/// the actions that only wait for replies; `None` listens until
/// interrupted.
fn listen(
    clock: Clock,
    occurrences: &Receiver<Occurrence>,
    until: Option<Duration>,
) -> Result<(), String> {
    let deadline = until.map(|wait| Instant::now() + wait);
    loop {
        let occurrence = match deadline {
            None => occurrences
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
            Some(deadline) => {
                occurrences.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
        };
        match occurrence {
            Ok(occurrence) => {
                report(clock, &occurrence);
                if let Occurrence::LinkEnded(name, end) = occurrence {
                    return Err(format!("the {name} link ended: {end}"));
                }
            }
            Err(RecvTimeoutError::Timeout) => return Ok(()),
            Err(RecvTimeoutError::Disconnected) => return Err("every link has ended".to_owned()),
        }
    }
}

fn run(options: Options, action: &Action) -> Result<(), String> {
    let clock = Clock(Instant::now());
    let (occurrences, received) = mpsc::channel();
    let mut probe = Probe {
        agent: LocalAgent::new(options.agent_id, options.epoch),
        options,
        clock,
        occurrences,
        broker: None,
    };
    if probe.options.use_broker {
        probe.start_broker()?;
    }
    let wait = probe.options.wait;
    match action {
        Action::Lookup(instance) => {
            let home = probe.home_of(instance)?;
            let endpoint = probe
                .endpoint_of(home)
                .map_or_else(|_| "unknown".to_owned(), |endpoint| endpoint.to_string());
            clock.line(&format!(
                "result: instance {} lives at agent {home}, endpoint {endpoint}",
                instance.instance_ref()
            ));
            Ok(())
        }
        Action::KeyPanel => {
            let link = probe.service_link(&KeyPanelInterface::instance_id(keypanel::INSTANCE))?;
            let events = probe.occurrences.clone();
            let panel = KeyPanel::attach_with(&link, keypanel::INSTANCE, move |event| {
                let _ = events.send(Occurrence::KeyPanel(event));
            })
            .map_err(|error| format!("keypanel: {error}"))?;
            clock.line(&format!(
                "keypanel: attached (service stub {}, reply stub {:?}, replyProxyID {:?})",
                panel.attachment().service_stub_id(),
                panel.attachment().reply_stub_id(),
                panel.attachment().reply_proxy_id()
            ));
            probe.register("the key-panel reply instance", panel.reply_instance_id())?;
            panel
                .subscribe_input()
                .map_err(|error| format!("keypanel: {error}"))?;
            clock.line("keypanel: subscribed to key (1), encoder (2), gesture (13); listening");
            listen(clock, &received, None)
        }
        Action::Contexts | Action::SwitchContext { .. } | Action::DeclareContext { .. } => {
            let link = probe.service_link(&display::DisplayManagementInterface::instance_id(
                display::INSTANCE,
            ))?;
            let events = probe.occurrences.clone();
            let screen = DisplayManagement::attach_with(&link, display::INSTANCE, move |event| {
                let _ = events.send(Occurrence::Display(event));
            })
            .map_err(|error| format!("display: {error}"))?;
            clock.line(&format!(
                "display: attached (service stub {}, reply stub {:?}, replyProxyID {:?})",
                screen.attachment().service_stub_id(),
                screen.attachment().reply_stub_id(),
                screen.attachment().reply_proxy_id()
            ));
            probe.register("the display reply instance", screen.reply_instance_id())?;
            match action {
                Action::SwitchContext {
                    context_id,
                    display_id,
                    session_id,
                } => {
                    screen
                        .switch_context(*context_id, *display_id, *session_id)
                        .map_err(|error| format!("display: {error}"))?;
                    clock.line(&format!(
                        "display: sent switchContext({context_id}, {display_id}, {session_id}); listening for replies for {} s",
                        wait.as_secs()
                    ));
                    listen(clock, &received, Some(wait))
                }
                Action::DeclareContext { id, displayables } => {
                    let own = [DisplayContext::new(*id, displayables)];
                    let contexts = if probe.options.own_context_only {
                        own.to_vec()
                    } else {
                        display::declaration_with_hmi(&own)
                    };
                    screen
                        .declare_contexts(&contexts)
                        .map_err(|error| format!("display: {error}"))?;
                    clock.line(&format!(
                        "display: sent declareContexts with {} contexts, the last one {id} {displayables:?}; listening for replies for {} s",
                        contexts.len(),
                        wait.as_secs()
                    ));
                    listen(clock, &received, Some(wait))
                }
                _ => {
                    clock.line("display: listening; no request is sent");
                    listen(clock, &received, None)
                }
            }
        }
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match parse_arguments(&arguments) {
        Ok(None) => {
            print!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Some((options, action))) => match run(options, &action) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("eso-comm-probe: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("eso-comm-probe: {error}");
            eprintln!("try: eso-comm-probe --help");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str]) -> Result<Option<(Options, Action)>, String> {
        let arguments: Vec<String> = arguments.iter().map(|text| (*text).to_owned()).collect();
        parse_arguments(&arguments)
    }

    #[test]
    fn help_names_what_every_action_changes() {
        assert!(matches!(parse(&["--help"]), Ok(None)));
        for action in [
            "lookup <iface> <instance>",
            "keypanel",
            "contexts",
            "switch-context <context> <display> <session>",
            "declare-context <id> <displayable>...",
        ] {
            let at = HELP
                .find(&format!("\n  {action}\n"))
                .unwrap_or_else(|| panic!("{action} is not in the help"));
            // The line after the action says what it changes, in one line.
            let description = HELP[at..].lines().nth(2).expect("a description line");
            assert!(
                description.contains("Changes") || description.contains("CHANGES"),
                "{action}: {description}"
            );
        }
        assert!(HELP.is_ascii());
    }

    #[test]
    fn actions_and_options_parse() {
        let (options, action) = parse(&[
            "--agent-id",
            "506",
            "--peer",
            "400=10.0.0.16:21400",
            "--broker",
            "tcp:10.0.0.15:21100",
            "--trace",
            "lookup",
            "keypanel",
            "0",
        ])
        .unwrap()
        .unwrap();
        assert_eq!(options.agent_id, 506);
        assert!(options.trace);
        assert_eq!(
            options.broker_endpoint,
            Endpoint::Tcp("10.0.0.15:21100".to_owned())
        );
        assert_eq!(
            options.peers,
            [(400, Endpoint::Tcp("10.0.0.16:21400".to_owned()))]
        );
        match action {
            Action::Lookup(instance) => {
                assert_eq!(instance, KeyPanelInterface::instance_id(0));
            }
            _ => panic!("not a lookup"),
        }

        let (_, action) = parse(&["switch-context", "17", "0", "-5"])
            .unwrap()
            .unwrap();
        assert!(matches!(
            action,
            Action::SwitchContext {
                context_id: 17,
                display_id: 0,
                session_id: -5
            }
        ));
        let (options, action) = parse(&["--own-context-only", "declare-context", "17", "16", "56"])
            .unwrap()
            .unwrap();
        assert!(options.own_context_only);
        match action {
            Action::DeclareContext { id, displayables } => {
                assert_eq!((id, displayables), (17, vec![16, 56]));
            }
            _ => panic!("not a declare-context"),
        }
        let uuid = "0d85c3ca-aa14-5938-88df-8dcafa49fe81";
        let (_, action) = parse(&["lookup", uuid, "0"]).unwrap().unwrap();
        match action {
            Action::Lookup(instance) => {
                assert_eq!(instance.uuid, display::REQUEST_UUID);
                assert_eq!(instance.interface_key, Some(Uuid::NIL));
            }
            _ => panic!("not a lookup"),
        }
    }

    #[test]
    fn wrong_command_lines_are_refused() {
        for bad in [
            &[][..],
            &["frobnicate"],
            &["keypanel", "extra"],
            &["switch-context", "17", "0"],
            &["declare-context", "17"],
            &["lookup", "keypanel"],
            &["lookup", "nonsense", "0"],
            &["--agent-id"],
            &["--agent-id", "70000", "keypanel"],
            &["--bogus", "keypanel"],
            &["--no-broker", "keypanel"],
            &["--no-broker", "--host", "400", "lookup", "keypanel", "0"],
            &["--peer", "400", "keypanel"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
        assert!(parse(&["--no-broker", "--host", "400", "keypanel"]).is_ok());
    }

    #[test]
    fn event_lines_show_the_masked_validity() {
        let line = describe_key_panel_event(&KeyPanelEvent::Gesture {
            keyboard_id: 13,
            gesture_id: 4,
            x: 400,
            y: 240,
            par1: 0,
            par2: 0,
            par3: 0,
            validity: eso_comm::dsi::Validity(0x81),
        });
        assert_eq!(
            line,
            "gesture kbd=13 id=4(PRESS) x=400 y=240 par1=0 par2=0 par3=0 flag=0x81 valid=true confirmation=true"
        );
    }
}
