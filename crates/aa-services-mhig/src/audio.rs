//! Owned MHIG audio routes. The method order is from COMM-PROTOCOL 5.3.
//! Host tests prove calls and PCM gating, never physical channel ownership.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aa_session::{MediaSink, MEDIA_AUDIO_CHANNEL, SPEECH_AUDIO_CHANNEL};
use eso_comm::audio::{
    self, connection, AudioEvent, AudioManagement, AudioManagementInterface, AudioRequest,
};
use eso_comm::dsi::{Attributes, DsiInterface};
use eso_comm::link::{Farewell, Link};

use super::{failed, service_link, ServiceError, UnitServices};

const TERMINAL: i32 = audio::terminal::FRONT_DRIVER;

fn log(args: std::fmt::Arguments<'_>) {
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    // The session logger supplies the monotonic timestamp and native slog route.
    super::log(format_args!("wall_ms={wall} {args}"));
}

trait RouteIo {
    fn send(&mut self, request: AudioRequest<'_>) -> Result<(), ServiceError>;
    fn receive(&mut self, wait: Duration) -> Result<Option<AudioEvent>, ServiceError>;
}

struct NativeIo {
    client: Option<AudioManagement>,
    events: Receiver<AudioEvent>,
    link: Link,
    close_link: bool,
}

impl RouteIo for NativeIo {
    fn send(&mut self, request: AudioRequest<'_>) -> Result<(), ServiceError> {
        self.client
            .as_ref()
            .ok_or_else(|| ServiceError("audio detached".into()))?
            .request(&request)
            .map_err(|e| failed("audio request", e))
    }

    fn receive(&mut self, wait: Duration) -> Result<Option<AudioEvent>, ServiceError> {
        if self.link.has_ended() {
            return Err(ServiceError("audio link ended".into()));
        }
        if wait.is_zero() {
            match self.events.try_recv() {
                Ok(event) => Ok(Some(event)),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err(ServiceError("audio replies ended".into())),
            }
        } else {
            match self.events.recv_timeout(wait) {
                Ok(event) => Ok(Some(event)),
                Err(RecvTimeoutError::Timeout) if !self.link.has_ended() => Ok(None),
                Err(_) => Err(ServiceError("audio replies ended".into())),
            }
        }
    }
}

impl Drop for NativeIo {
    fn drop(&mut self) {
        if let Some(client) = self.client.take() {
            if let Err(error) = client.detach() {
                log(format_args!("audio detach refused: {error}"));
            }
        }
        if self.close_link {
            if let Err(error) = self.link.close(Farewell::Silent) {
                log(format_args!("audio link cleanup refused: {error}"));
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Requested,
    Fading,
    Ready,
    Paused,
    Failed,
    Retiring,
}

struct Routing<I: RouteIo> {
    io: I,
    routes: BTreeMap<i32, Phase>,
    available: bool,
    failed: bool,
    wait: Duration,
}

impl<I: RouteIo> Routing<I> {
    fn new(mut io: I, wait: Duration) -> Result<Self, ServiceError> {
        io.send(AudioRequest::SetNotification(Attributes::All))?;
        Ok(Self {
            io,
            routes: BTreeMap::new(),
            available: false,
            failed: false,
            wait,
        })
    }

    fn phase(&self, label: i32) -> Phase {
        self.routes.get(&label).copied().unwrap_or(Phase::Idle)
    }

    fn ready(&self, label: i32) -> bool {
        !self.failed && self.available && self.phase(label) == Phase::Ready
    }

    fn release(&mut self, label: i32) -> Result<(), ServiceError> {
        if matches!(self.phase(label), Phase::Idle | Phase::Retiring) {
            return Ok(());
        }
        // No request ID exists. Do not reuse this label until stopConnection.
        self.routes.insert(label, Phase::Retiring);
        log(format_args!("audio route {label}: releasing"));
        self.io.send(AudioRequest::ReleaseConnection {
            connection: label,
            terminal: TERMINAL,
        })
    }

    fn release_all(&mut self) {
        for label in self.routes.keys().copied().collect::<Vec<_>>() {
            if let Err(error) = self.release(label) {
                self.failed = true;
                log(format_args!("audio release refused: {error}"));
            }
        }
    }

    fn event(&mut self, event: AudioEvent) -> Result<(), ServiceError> {
        let (label, terminal) = match event {
            AudioEvent::AmAvailable {
                available,
                validity,
                ..
            } => {
                self.available = validity.is_valid() && available == audio::am_available::AVAILABLE;
                if !self.available && !self.routes.is_empty() && !self.failed {
                    self.failed = true;
                    self.release_all();
                    log(format_args!("audio manager unavailable; routes disabled"));
                }
                return Ok(());
            }
            AudioEvent::AsyncException(error) => {
                self.failed = true;
                self.release_all();
                return Err(failed("audio async exception", format!("{error:?}")));
            }
            AudioEvent::StartConnection {
                connection,
                terminal,
            }
            | AudioEvent::FadedIn {
                connection,
                terminal,
            }
            | AudioEvent::PauseConnection {
                connection,
                terminal,
            }
            | AudioEvent::StopConnection {
                connection,
                terminal,
            }
            | AudioEvent::ErrorConnection {
                connection,
                terminal,
                ..
            } => (connection, terminal),
            _ => return Ok(()),
        };
        if terminal != TERMINAL || !self.routes.contains_key(&label) {
            return Ok(());
        }
        let before = self.phase(label);
        let next = match event {
            AudioEvent::StartConnection { .. }
                if matches!(before, Phase::Requested | Phase::Paused) =>
            {
                self.io.send(AudioRequest::SetVolumelock {
                    connection: label,
                    terminal,
                    active: true,
                })?;
                self.io.send(AudioRequest::FadeToConnection {
                    connection: label,
                    terminal,
                })?;
                Phase::Fading
            }
            AudioEvent::FadedIn { .. } if before == Phase::Fading => {
                // MHIG traces responseVolumelock only; it does not await it.
                self.io.send(AudioRequest::SetVolumelock {
                    connection: label,
                    terminal,
                    active: false,
                })?;
                Phase::Ready
            }
            AudioEvent::PauseConnection { .. }
                if matches!(before, Phase::Ready | Phase::Fading) =>
            {
                Phase::Paused
            }
            AudioEvent::StopConnection { .. } if before == Phase::Retiring => Phase::Idle,
            AudioEvent::StopConnection { .. } | AudioEvent::ErrorConnection { .. }
                if !matches!(before, Phase::Idle | Phase::Retiring) =>
            {
                Phase::Failed
            }
            _ => before,
        };
        if before != next {
            log(format_args!("audio route {label}: {before:?} -> {next:?}"));
            self.routes.insert(label, next);
        }
        Ok(())
    }

    fn poll(&mut self) -> Result<(), ServiceError> {
        while let Some(event) = self.io.receive(Duration::ZERO)? {
            self.event(event)?;
        }
        Ok(())
    }

    fn acquire(&mut self, label: i32) -> bool {
        let result = self.acquire_checked(label);
        if let Err(error) = result {
            log(format_args!("audio route {label} refused: {error}"));
            if self.release(label).is_err() {
                self.failed = true;
            }
            return false;
        }
        true
    }

    fn acquire_checked(&mut self, label: i32) -> Result<(), ServiceError> {
        let deadline = Instant::now() + self.wait;
        self.poll()?;
        loop {
            if self.failed {
                return Err(ServiceError(
                    "audio routing disabled after service failure".into(),
                ));
            }
            if self.ready(label) {
                return Ok(());
            }
            if self.phase(label) == Phase::Failed {
                return Err(ServiceError("audio connection refused or stopped".into()));
            }
            if self.available && self.phase(label) == Phase::Idle {
                self.routes.insert(label, Phase::Requested);
                self.io.send(AudioRequest::RequestConnection {
                    connection: label,
                    terminal: TERMINAL,
                    group: audio::group::SINGLE_USER_DEFAULT,
                })?;
                log(format_args!("audio route {label}: requested"));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(ServiceError("audio grant/fade deadline expired".into()));
            }
            match self.io.receive(remaining)? {
                Some(event) => self.event(event)?,
                None => return Err(ServiceError("audio grant/fade deadline expired".into())),
            }
        }
    }
}

impl<I: RouteIo> Drop for Routing<I> {
    fn drop(&mut self) {
        self.release_all();
    }
}

/// PCM output behind owned `AudioManagement` grants. Fields drop in this order:
/// the PCM backend drains/closes before the routes are released and detached.
pub struct RoutedAudio {
    inner: Box<dyn MediaSink>,
    routing: Routing<NativeIo>,
    streams: BTreeMap<u8, Stream>,
    speech_label: i32,
}

#[derive(Clone, Copy)]
struct Stream {
    session: i32,
    config: u32,
    forwarded: bool,
}

impl UnitServices {
    /// Attach native audio routing without declaring or selecting a display.
    ///
    /// # Errors
    /// Returns the failed broker, attachment or subscription step.
    pub fn route_audio(&self, inner: Box<dyn MediaSink>) -> Result<RoutedAudio, ServiceError> {
        let link = service_link(
            "audio management",
            &AudioManagementInterface::instance_id(audio::INSTANCE),
            &self.config,
            &self.agent,
            &self.broker_link,
            &self.broker,
            self.key_panel.as_ref().map(|(_, link)| link),
        )?;
        let close_link = link.peer().agent_id != self.broker_link.peer().agent_id
            && self
                .key_panel
                .as_ref()
                .is_none_or(|(_, panel)| panel.peer().agent_id != link.peer().agent_id);
        let (send, events) = mpsc::channel();
        // Install link cleanup before the fallible attach. Shared links stay live.
        let mut io = NativeIo {
            client: None,
            events,
            link,
            close_link,
        };
        io.client = Some(
            AudioManagement::attach(&io.link, audio::INSTANCE, send)
                .map_err(|e| failed("attaching audio management", e))?,
        );
        let routing = Routing::new(io, self.config.wait)?;
        Ok(RoutedAudio {
            inner,
            routing,
            streams: BTreeMap::new(),
            speech_label: connection::MIRRORLINK_NAV,
        })
    }
}

impl RoutedAudio {
    fn label(&self, channel: u8) -> Option<i32> {
        match channel {
            MEDIA_AUDIO_CHANNEL => Some(connection::MIRRORLINK),
            SPEECH_AUDIO_CHANNEL => Some(self.speech_label),
            _ => None,
        }
    }

    fn sync(&mut self) {
        if !self.routing.failed {
            if let Err(error) = self.routing.poll() {
                log(format_args!("audio reply failure: {error}"));
                self.routing.failed = true;
                self.routing.release_all();
            }
        }
        for channel in [MEDIA_AUDIO_CHANNEL, SPEECH_AUDIO_CHANNEL] {
            let ready = self
                .label(channel)
                .is_some_and(|label| self.routing.ready(label));
            if let Some(stream) = self.streams.get_mut(&channel) {
                if ready && !stream.forwarded {
                    self.inner.start(channel, stream.session, stream.config);
                }
                if !ready && stream.forwarded {
                    self.inner.stop(channel);
                }
                stream.forwarded = ready;
            }
        }
    }
}

impl MediaSink for RoutedAudio {
    fn navigation(&mut self, guidance: &aa_session::navigation::Guidance) {
        self.inner.navigation(guidance);
    }
    fn video_focus(&mut self, projected: bool) {
        self.inner.video_focus(projected);
    }
    fn take_stream_restart_request(&mut self) -> bool {
        self.inner.take_stream_restart_request()
    }

    fn audio_focus(&mut self, request: i32) -> bool {
        if !self.inner.audio_focus(request) {
            self.routing.release_all();
            self.sync();
            return false;
        }
        let granted = match request {
            1 => self.routing.acquire(connection::MIRRORLINK),
            2 | 3 => {
                let label = if request == 2 {
                    connection::MIRRORLINK_SDS
                } else {
                    connection::MIRRORLINK_NAV
                };
                if label != self.speech_label {
                    let _ = self.routing.release(self.speech_label);
                    self.speech_label = label;
                }
                self.routing.acquire(label)
            }
            4 => {
                self.routing.release_all();
                true
            }
            _ => false,
        };
        self.sync();
        granted
    }

    fn start(&mut self, channel: u8, session: i32, config: u32) {
        if let Some(label) = self.label(channel) {
            self.streams.insert(
                channel,
                Stream {
                    session,
                    config,
                    forwarded: false,
                },
            );
            self.routing.acquire(label);
            self.sync();
        } else {
            self.inner.start(channel, session, config);
        }
    }

    fn media(&mut self, channel: u8, timestamp_us: Option<u64>, data: &[u8]) {
        self.sync();
        if self.label(channel).is_none() || self.streams.get(&channel).is_some_and(|s| s.forwarded)
        {
            self.inner.media(channel, timestamp_us, data);
        }
    }

    fn stop(&mut self, channel: u8) {
        self.inner.stop(channel);
        self.streams.remove(&channel);
        if let Some(label) = self.label(channel) {
            let _ = self.routing.release(label);
        }
    }
}

#[cfg(test)]
#[path = "../../eso-comm/tests/common/mod.rs"]
mod common;

#[cfg(test)]
mod tests {
    use super::common::{ints, BrokerSpec, PeerSpec, ServiceSpec, TestPeer};
    use super::*;
    use eso_comm::dsi::Validity;
    use eso_comm::message::InstanceRef;
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Fake {
        events: VecDeque<AudioEvent>,
        calls: Vec<(u16, Vec<u8>)>,
        broken: bool,
    }
    impl RouteIo for Fake {
        fn send(&mut self, request: AudioRequest<'_>) -> Result<(), ServiceError> {
            if self.broken {
                return Err(ServiceError("owned send failure".into()));
            }
            self.calls.push(request.encode().unwrap());
            Ok(())
        }
        fn receive(&mut self, _wait: Duration) -> Result<Option<AudioEvent>, ServiceError> {
            if self.broken {
                return Err(ServiceError("owned link failure".into()));
            }
            Ok(self.events.pop_front())
        }
    }
    fn available() -> AudioEvent {
        AudioEvent::AmAvailable {
            available: 3,
            sink: 1,
            validity: Validity(0x81),
        }
    }
    fn started(label: i32) -> AudioEvent {
        AudioEvent::StartConnection {
            connection: label,
            terminal: TERMINAL,
        }
    }
    fn faded(label: i32) -> AudioEvent {
        AudioEvent::FadedIn {
            connection: label,
            terminal: TERMINAL,
        }
    }
    fn stopped(label: i32) -> AudioEvent {
        AudioEvent::StopConnection {
            connection: label,
            terminal: TERMINAL,
        }
    }
    fn router() -> Routing<Fake> {
        Routing::new(Fake::default(), Duration::from_millis(10)).unwrap()
    }

    #[test]
    fn availability_grant_fade_unlock_are_required_in_order() {
        let mut route = router();
        route.routes.insert(240, Phase::Requested);
        route.event(faded(240)).unwrap();
        assert!(!route.ready(240));
        route.event(available()).unwrap();
        route.event(started(20)).unwrap();
        route
            .event(AudioEvent::StartConnection {
                connection: 240,
                terminal: 2,
            })
            .unwrap();
        assert_eq!(route.phase(240), Phase::Requested);
        route.event(started(240)).unwrap();
        assert!(!route.ready(240));
        route.event(faded(240)).unwrap();
        assert!(route.ready(240));
        assert_eq!(
            route.io.calls,
            [
                (14, vec![]),
                (17, [ints(&[240, 1]), vec![0xff]].concat()),
                (5, ints(&[240, 1])),
                (17, [ints(&[240, 1]), vec![0]].concat()),
            ]
        );
        let count = route.io.calls.len();
        route.event(started(240)).unwrap();
        route.event(faded(240)).unwrap();
        assert_eq!(route.io.calls.len(), count);
    }

    #[test]
    fn unavailable_or_invalid_subscription_never_requests_a_connection() {
        for validity in [0, 0x80] {
            let mut route = router();
            route.io.events.push_back(AudioEvent::AmAvailable {
                available: 3,
                sink: 1,
                validity: Validity(validity),
            });
            assert!(!route.acquire(240));
            assert_eq!(route.io.calls, [(14, vec![])]);
        }
    }

    #[test]
    fn invalid_availability_retires_an_existing_route() {
        let mut route = router();
        route.available = true;
        route.routes.insert(240, Phase::Ready);
        route
            .event(AudioEvent::AmAvailable {
                available: 3,
                sink: 1,
                validity: Validity(0),
            })
            .unwrap();
        assert!(!route.ready(240));
        assert!(route.failed);
        assert_eq!(route.phase(240), Phase::Retiring);
        assert_eq!(route.io.calls, [(14, vec![]), (11, ints(&[240, 1]))]);
    }

    #[test]
    fn timeout_releases_once_and_late_grant_cannot_reopen_pcm() {
        let mut route = router();
        route.available = true;
        assert!(!route.acquire(240));
        assert_eq!(
            route.io.calls,
            [
                (14, vec![]),
                (12, ints(&[240, 1, 0])),
                (11, ints(&[240, 1]))
            ]
        );
        route.event(started(240)).unwrap();
        route.event(faded(240)).unwrap();
        assert!(!route.ready(240));
        assert!(!route.acquire(240));
        assert_eq!(
            route.io.calls.len(),
            3,
            "retiring label must not be requested twice"
        );
        route.event(stopped(240)).unwrap();
        assert_eq!(route.phase(240), Phase::Idle);
    }

    #[test]
    fn pause_resume_and_stop_do_not_take_another_clients_connection() {
        let mut route = router();
        route.available = true;
        route.routes.insert(240, Phase::Requested);
        route.event(started(240)).unwrap();
        route.event(faded(240)).unwrap();
        route
            .event(AudioEvent::PauseConnection {
                connection: 240,
                terminal: 1,
            })
            .unwrap();
        assert!(!route.ready(240));
        route.event(started(240)).unwrap();
        route.event(faded(240)).unwrap();
        assert!(route.ready(240));
        route.event(stopped(240)).unwrap();
        assert!(!route.ready(240));
        route.event(started(20)).unwrap();
        assert!(!route.routes.contains_key(&20));
        route.release_all();
        let count = route.io.calls.len();
        route.release_all();
        assert_eq!(route.io.calls.len(), count);
    }

    #[test]
    fn refusal_send_failure_and_service_loss_keep_routes_closed() {
        let mut route = router();
        route.available = true;
        route.routes.insert(240, Phase::Requested);
        route
            .event(AudioEvent::ErrorConnection {
                connection: 240,
                terminal: 1,
                error_code: 5,
            })
            .unwrap();
        assert!(!route.acquire(240));
        assert_eq!(route.phase(240), Phase::Retiring);
        route
            .event(AudioEvent::AmAvailable {
                available: 4,
                sink: 1,
                validity: Validity(1),
            })
            .unwrap();
        assert!(route.failed);
        assert!(!route.ready(240));
        let mut route = router();
        route.available = true;
        route.io.broken = true;
        assert!(!route.acquire(240));
        assert!(!route.ready(240));
    }

    #[derive(Default)]
    struct Output(Arc<Mutex<Vec<String>>>);
    impl MediaSink for Output {
        fn start(&mut self, c: u8, _session: i32, _config: u32) {
            self.0.lock().unwrap().push(format!("start {c}"));
        }
        fn media(&mut self, c: u8, _ts: Option<u64>, _data: &[u8]) {
            self.0.lock().unwrap().push(format!("pcm {c}"));
        }
        fn stop(&mut self, c: u8) {
            self.0.lock().unwrap().push(format!("stop {c}"));
        }
    }

    type Calls = Arc<Mutex<Vec<(u16, Vec<u8>)>>>;
    struct Bench {
        unit: UnitServices,
        peer: Option<TestPeer>,
        calls: Calls,
    }
    impl Bench {
        fn new(refuse: bool) -> Self {
            Self::policy(refuse, true)
        }
        fn policy(refuse: bool, fade_reply: bool) -> Self {
            let instance = InstanceRef::new(audio::REQUEST_UUID, 0);
            let calls = Arc::new(Mutex::new(Vec::new()));
            let seen = calls.clone();
            let peer = TestPeer::start(PeerSpec {
                agent_id: 100,
                epoch: 1,
                broker: Some(BrokerSpec {
                    stub_id: 4,
                    assign: None,
                    directory: HashMap::from([(instance, 100)]),
                }),
                services: vec![ServiceSpec {
                    instance,
                    stub_id: 6,
                    answers_attach: true,
                    behaviour: Box::new(move |method, args| {
                        seen.lock().unwrap().push((method, args.to_vec()));
                        match method {
                            14 => vec![(20, ints(&[3, 1, 0x81]))],
                            12 if refuse => vec![(4, [args[..8].to_vec(), ints(&[5])].concat())],
                            12 => vec![(18, args[..8].to_vec())],
                            5 if fade_reply => vec![(6, args.to_vec())],
                            11 => vec![(19, args.to_vec())],
                            _ => vec![],
                        }
                    }),
                }],
            });
            let config = super::super::UnitConfig {
                broker: peer.address.parse().unwrap(),
                key_panel: false,
                wait: Duration::from_secs(1),
                ..Default::default()
            };
            let (input, _queue) = aa_session::input_queue(|| {});
            let unit = UnitServices::connect(config, input).unwrap();
            Self {
                unit,
                peer: Some(peer),
                calls,
            }
        }
        fn emit(&self, method: u16, args: &[u8]) {
            self.peer.as_ref().unwrap().emit(
                InstanceRef::new(audio::REQUEST_UUID, 0),
                method,
                args,
            );
            // Acquire a reply fence on the same ordered link, not a sleep.
        }
    }
    impl Drop for Bench {
        fn drop(&mut self) {
            if let Some(peer) = self.peer.take() {
                peer.close();
                peer.join();
            }
        }
    }

    #[test]
    fn real_client_routes_media_guidance_voice_and_releases_on_drop() {
        let bench = Bench::new(false);
        let output = Output::default();
        let records = output.0.clone();
        let mut sink = bench.unit.route_audio(Box::new(output)).unwrap();
        assert!(sink.audio_focus(1));
        sink.start(MEDIA_AUDIO_CHANNEL, 1, 0);
        sink.media(MEDIA_AUDIO_CHANNEL, Some(0), &[1, 2]);
        assert!(sink.audio_focus(3));
        sink.start(SPEECH_AUDIO_CHANNEL, 2, 0);
        sink.media(SPEECH_AUDIO_CHANNEL, Some(0), &[3, 4]);
        assert!(sink.audio_focus(2));
        sink.media(SPEECH_AUDIO_CHANNEL, Some(0), &[3, 4]);
        assert!(sink.audio_focus(4));
        let before = records.lock().unwrap().len();
        sink.media(MEDIA_AUDIO_CHANNEL, Some(1), &[1, 2]);
        sink.media(SPEECH_AUDIO_CHANNEL, Some(1), &[1, 2]);
        assert_eq!(before, records.lock().unwrap().len());
        assert!(records.lock().unwrap().contains(&"pcm 5".into()));
        assert!(records.lock().unwrap().contains(&"pcm 4".into()));
        // Reacquisition must consume stop before making a new request.
        assert!(sink.audio_focus(1));
        drop(sink);
        // Flush all prior sends with a separate, owned broker request.
        bench
            .unit
            .broker
            .locate(
                &AudioManagementInterface::instance_id(0),
                Duration::from_secs(1),
            )
            .unwrap()
            .unwrap();
        let calls = bench.calls.lock().unwrap();
        let requested: Vec<_> = calls
            .iter()
            .filter(|(m, _)| *m == 12)
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(
            requested,
            [
                ints(&[240, 1, 0]),
                ints(&[242, 1, 0]),
                ints(&[243, 1, 0]),
                ints(&[240, 1, 0])
            ]
        );
        assert!(calls.contains(&(11, ints(&[240, 1]))));
        assert!(calls.contains(&(11, ints(&[242, 1]))));
        assert!(calls.contains(&(11, ints(&[243, 1]))));
    }

    #[test]
    fn real_native_refusal_drops_pcm_and_reports_focus_loss() {
        let bench = Bench::new(true);
        let output = Output::default();
        let records = output.0.clone();
        let mut sink = bench.unit.route_audio(Box::new(output)).unwrap();
        assert!(!sink.audio_focus(1));
        sink.start(MEDIA_AUDIO_CHANNEL, 1, 0);
        sink.media(MEDIA_AUDIO_CHANNEL, Some(0), &[1, 2]);
        assert!(records.lock().unwrap().is_empty());
        sink.start(3, 1, 0);
        sink.media(3, Some(0), &[1]);
        assert_eq!(*records.lock().unwrap(), ["start 3", "pcm 3"]);
    }

    #[test]
    fn real_native_pause_resume_and_disconnect_gate_the_output() {
        let bench = Bench::new(false);
        let output = Output::default();
        let records = output.0.clone();
        let mut sink = bench.unit.route_audio(Box::new(output)).unwrap();
        sink.start(MEDIA_AUDIO_CHANNEL, 1, 0);
        bench.emit(10, &ints(&[240, 1]));
        // A second acquisition provides a same-link round trip after pause.
        assert!(sink.audio_focus(3));
        sink.media(MEDIA_AUDIO_CHANNEL, Some(0), &[1]);
        assert!(!records.lock().unwrap().contains(&"pcm 5".into()));
        bench.emit(18, &ints(&[240, 1]));
        assert!(sink.audio_focus(1));
        sink.media(MEDIA_AUDIO_CHANNEL, Some(0), &[1]);
        assert!(records.lock().unwrap().contains(&"pcm 5".into()));
        bench.peer.as_ref().unwrap().close();
        let until = Instant::now() + Duration::from_secs(1);
        while !sink.routing.io.link.has_ended() {
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        let before = records
            .lock()
            .unwrap()
            .iter()
            .filter(|r| *r == "pcm 5")
            .count();
        sink.media(MEDIA_AUDIO_CHANNEL, Some(0), &[1]);
        assert_eq!(
            before,
            records
                .lock()
                .unwrap()
                .iter()
                .filter(|r| *r == "pcm 5")
                .count()
        );
    }
    fn native_pair(key_panel: bool, answers_attach: bool) -> (UnitServices, TestPeer, TestPeer) {
        let audio_instance = InstanceRef::new(audio::REQUEST_UUID, 0);
        let panel_instance = InstanceRef::new(eso_comm::keypanel::REQUEST_UUID, 0);
        let services = TestPeer::start(PeerSpec {
            agent_id: 400,
            epoch: 1,
            broker: None,
            services: vec![
                ServiceSpec {
                    instance: panel_instance,
                    stub_id: 9,
                    answers_attach: true,
                    behaviour: Box::new(|_, _| vec![]),
                },
                ServiceSpec {
                    instance: audio_instance,
                    stub_id: 6,
                    answers_attach,
                    behaviour: Box::new(|method, args| match method {
                        14 => vec![(20, ints(&[3, 1, 1]))],
                        12 => vec![(18, args[..8].to_vec())],
                        5 => vec![(6, args.to_vec())],
                        11 => vec![(19, args.to_vec())],
                        _ => vec![],
                    }),
                },
            ],
        });
        let broker = TestPeer::start(PeerSpec {
            agent_id: 100,
            epoch: 1,
            services: vec![],
            broker: Some(BrokerSpec {
                stub_id: 4,
                assign: None,
                directory: HashMap::from([(audio_instance, 400), (panel_instance, 400)]),
            }),
        });
        let config = super::super::UnitConfig {
            broker: broker.address.parse().unwrap(),
            peers: vec![(400, services.address.parse().unwrap())],
            key_panel,
            wait: Duration::from_secs(1),
            ..Default::default()
        };
        let (input, _queue) = aa_session::input_queue(|| {});
        let unit = UnitServices::connect(config, input).unwrap();
        (unit, services, broker)
    }

    #[test]
    fn native_audio_reuses_key_panel_link_and_only_closes_a_dedicated_link() {
        for key_panel in [false, true] {
            let (unit, services, broker) = native_pair(key_panel, true);
            let mut sink = unit.route_audio(Box::new(Output::default())).unwrap();
            let link = sink.routing.io.link.clone();
            assert!(sink.audio_focus(1));
            drop(sink);
            assert_eq!(link.has_ended(), !key_panel);
            unit.broker
                .locate(
                    &AudioManagementInterface::instance_id(0),
                    Duration::from_secs(1),
                )
                .unwrap()
                .unwrap();
            services.close();
            services.join();
            broker.close();
            broker.join();
        }
    }
    #[test]
    fn native_missing_fade_has_one_bounded_attempt_and_no_pcm() {
        let bench = Bench::policy(false, false);
        let output = Output::default();
        let records = output.0.clone();
        let mut sink = bench.unit.route_audio(Box::new(output)).unwrap();
        let begin = Instant::now();
        sink.start(MEDIA_AUDIO_CHANNEL, 1, 0);
        assert!(begin.elapsed() < Duration::from_secs(3));
        assert!(begin.elapsed() >= Duration::from_millis(500));
        for _ in 0..4 {
            sink.media(MEDIA_AUDIO_CHANNEL, Some(0), &[1]);
        }
        assert!(records.lock().unwrap().is_empty());
        bench
            .unit
            .broker
            .locate(
                &AudioManagementInterface::instance_id(0),
                Duration::from_secs(1),
            )
            .unwrap()
            .unwrap();
        let calls = bench.calls.lock().unwrap();
        assert_eq!(calls.iter().filter(|(m, _)| *m == 12).count(), 1);
        assert_eq!(calls.iter().filter(|(m, _)| *m == 11).count(), 1);
    }
    #[test]
    fn failed_native_attachment_closes_only_a_dedicated_audio_link() {
        for key_panel in [false, true] {
            let (unit, services, broker) = native_pair(key_panel, false);
            assert!(unit.route_audio(Box::new(Output::default())).is_err());
            if let Some((panel, link)) = &unit.key_panel {
                assert!(!link.has_ended());
                panel.subscribe_input().unwrap();
            } else {
                loop {
                    match services.received.recv_timeout(Duration::from_secs(1)) {
                        Ok(_) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            panic!("failed attachment left the dedicated audio peer alive")
                        }
                    }
                }
            }
            unit.broker
                .locate(
                    &AudioManagementInterface::instance_id(0),
                    Duration::from_secs(1),
                )
                .unwrap()
                .unwrap();
            services.close();
            services.join();
            broker.close();
            broker.join();
        }
    }
}
