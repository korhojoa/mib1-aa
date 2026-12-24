//! Play media through a private io-media trackplayer graph.

use std::io;

#[cfg(target_os = "nto")]
const OUTPUT: &str = "mixer:MIX_MP1_O";
const BLOCK_BYTES: usize = 38_400; // 200 ms, 48 kHz stereo S16LE.

fn wave(pcm: &[u8]) -> Vec<u8> {
    let len = u32::try_from(pcm.len()).expect("bounded PCM block");
    let mut bytes = Vec::with_capacity(44 + pcm.len());
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&48_000u32.to_le_bytes());
    bytes.extend_from_slice(&192_000u32.to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(pcm);
    bytes
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    InputEof(u64),
    Finished(u64),
    Error,
}

fn events(mut bytes: &[u8], emit: &mut dyn FnMut(Event)) -> io::Result<()> {
    while !bytes.is_empty() {
        let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid io-media event");
        let (header, _) = bytes.split_at_checked(8).ok_or_else(invalid)?;
        let size = u32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
        let kind = u32::from_le_bytes(header[4..].try_into().unwrap());
        if size < 8 || size > bytes.len() {
            return Err(invalid());
        }
        let next = size.checked_add(7).ok_or_else(invalid)? & !7;
        if next > bytes.len() {
            return Err(invalid());
        }
        if kind == 8 {
            emit(Event::Error);
        } else if kind == 1 || kind == 5 {
            let data = bytes.get(8..size).ok_or_else(invalid)?;
            let id = u64::from_le_bytes(data.try_into().map_err(|_| invalid())?);
            emit(if kind == 1 {
                Event::InputEof(id)
            } else {
                Event::Finished(id)
            });
        }
        bytes = &bytes[next..];
    }
    Ok(())
}

trait Graph {
    type Track;

    fn attach(&mut self, id: u64, pcm: &[u8]) -> io::Result<Self::Track>;
    fn detach(&mut self) -> io::Result<()>;
    fn play(&mut self) -> io::Result<()>;
    fn read_events(&mut self, emit: &mut dyn FnMut(Event)) -> io::Result<()>;
}

struct WaveFile(std::path::PathBuf);

impl WaveFile {
    fn write(path: std::path::PathBuf, pcm: &[u8]) -> io::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt as _;

        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let track = Self(path);
        file.write_all(&wave(pcm))?;
        Ok(track)
    }
}

impl Drop for WaveFile {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.0) {
            report(format_args!("cannot remove owned PCM file: {error}"));
        }
    }
}

struct Player<G: Graph> {
    graph: G,
    input: Option<G::Track>,
    last_id: u64,
    playing: bool,
}

impl<G: Graph> Player<G> {
    fn new(graph: G) -> Self {
        Self {
            graph,
            input: None,
            last_id: 0,
            playing: false,
        }
    }

    fn queue(&mut self, data: &[u8]) -> io::Result<()> {
        self.last_id += 1;
        self.input = Some(self.graph.attach(self.last_id, data)?);
        Ok(())
    }

    fn start_queued(&mut self) -> io::Result<()> {
        if !self.playing {
            self.graph.play()?;
            self.playing = true;
        }
        Ok(())
    }

    fn pump(&mut self) -> io::Result<()> {
        let mut incoming = Vec::new();
        self.graph.read_events(&mut |event| incoming.push(event))?;
        for event in incoming {
            match event {
                Event::Error => return Err(io::Error::other("io-media graph stopped on error")),
                Event::InputEof(id) | Event::Finished(id) if id == self.last_id => {
                    // io-media has copied this track into its playback buffers.
                    if self.input.is_some() {
                        self.graph.detach()?;
                        self.input = None;
                    }
                    if matches!(event, Event::Finished(_)) {
                        self.playing = false;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "nto")]
mod native {
    use super::{events, Event, Graph, WaveFile, OUTPUT};
    use std::ffi::{c_int, c_void, CString};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt as _;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    // QNX 6.5 SDK iomedia API as used by MU0407 mme-generic.
    // These calls operate on the graph that this code creates.
    const AUTO_DESTROY: c_int = 0xc004_0f00u32.cast_signed();
    const ATTACH_INPUT: c_int = 0x8004_0f01u32.cast_signed();
    const DETACH_INPUT: c_int = 0x0f02;
    const PLAY: c_int = 0x0f06;
    const STOP: c_int = 0x0f07;
    const ATTACH_OUTPUT: c_int = 0x8008_0f20u32.cast_signed();
    const IOM_AUDIO: u32 = 1;
    const KERNEL_TIMEOUT: u64 = 500_000_000;
    const CLOCK_MONOTONIC: c_int = 2;
    const TIMEOUT_SEND_REPLY: c_int = (1 << 4) | (1 << 6);
    static SERIAL: AtomicU32 = AtomicU32::new(0);

    #[repr(C)]
    struct IoVec {
        base: *const c_void,
        len: usize,
    }

    #[repr(C)]
    struct ReadRequest {
        kind: u16,
        size: u16,
        bytes: u32,
        extended_type: u32,
        zero: u32,
    }

    extern "C" {
        fn devctl(
            fd: c_int,
            command: c_int,
            data: *mut c_void,
            len: usize,
            value: *mut c_int,
        ) -> c_int;
        fn devctlv(
            fd: c_int,
            command: c_int,
            send_parts: c_int,
            reply_parts: c_int,
            send: *const IoVec,
            reply: *mut IoVec,
            value: *mut c_int,
        ) -> c_int;
        fn MsgSend(
            fd: c_int,
            send: *const c_void,
            send_bytes: c_int,
            reply: *mut c_void,
            reply_bytes: c_int,
        ) -> c_int;
        fn TimerTimeout(
            clock: c_int,
            flags: c_int,
            event: *const c_void,
            nanos: *const u64,
            previous: *mut u64,
        ) -> c_int;
    }

    fn arm_timeout() -> io::Result<()> {
        // SAFETY: the timeout is relative and the null event specifies SIGEV_UNBLOCK.
        let nanos = KERNEL_TIMEOUT;
        let rc = unsafe {
            TimerTimeout(
                CLOCK_MONOTONIC,
                TIMEOUT_SEND_REPLY,
                std::ptr::null(),
                &raw const nanos,
                std::ptr::null_mut(),
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn status(rc: c_int) -> io::Result<()> {
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(rc))
        }
    }

    pub(super) struct StockGraph {
        file: File,
        name: String,
        read_confirmed: bool,
    }

    impl StockGraph {
        pub(super) fn open() -> io::Result<Self> {
            let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
            let name = format!("mib1-aa-{}-{serial}", std::process::id());
            let path = format!("/dev/io-media/graphs/trackplayer/{name}");
            arm_timeout()?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            if let Err(error) = Self::auto_destroy(&file) {
                let _ = arm_timeout();
                if let Err(cleanup) = std::fs::remove_file(&path) {
                    super::report(format_args!("{name}: cannot remove owned graph: {cleanup}"));
                }
                return Err(error);
            }
            let graph = Self {
                file,
                name,
                read_confirmed: false,
            };
            let output = CString::new(OUTPUT).expect("fixed output");
            let mut output_id = -1;
            graph.send(
                ATTACH_OUTPUT,
                &IOM_AUDIO.to_le_bytes(),
                &output,
                &mut output_id,
            )?;
            if output_id < 0 {
                return Err(io::Error::other("io-media returned no output ID"));
            }
            super::report(format_args!(
                "{}: attached {OUTPUT}, output {output_id}",
                graph.name
            ));
            Ok(graph)
        }

        fn auto_destroy(file: &File) -> io::Result<()> {
            let mut auto = 1u32;
            arm_timeout()?;
            // SAFETY: the four-byte automatic-destroy payload is live for devctl.
            status(unsafe {
                devctl(
                    file.as_raw_fd(),
                    AUTO_DESTROY,
                    (&raw mut auto).cast(),
                    size_of::<u32>(),
                    std::ptr::null_mut(),
                )
            })
        }

        fn command(&self, command: c_int) -> io::Result<()> {
            arm_timeout()?;
            // SAFETY: these commands on the owned graph have no payload.
            status(unsafe {
                devctl(
                    self.file.as_raw_fd(),
                    command,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                )
            })
        }

        fn send(
            &self,
            command: c_int,
            number: &[u8],
            text: &std::ffi::CStr,
            value: &mut c_int,
        ) -> io::Result<()> {
            let vectors = [
                IoVec {
                    base: number.as_ptr().cast(),
                    len: number.len(),
                },
                IoVec {
                    base: text.as_ptr().cast(),
                    len: text.to_bytes_with_nul().len(),
                },
            ];
            arm_timeout()?;
            // SAFETY: both vectors and the result integer are live for devctlv.
            status(unsafe {
                devctlv(
                    self.file.as_raw_fd(),
                    command,
                    2,
                    0,
                    vectors.as_ptr(),
                    std::ptr::null_mut(),
                    value,
                )
            })
        }
    }

    impl Graph for StockGraph {
        type Track = WaveFile;

        fn attach(&mut self, id: u64, pcm: &[u8]) -> io::Result<Self::Track> {
            let path = format!("/ramdisk/{}-{id}.wav", self.name);
            let owned = WaveFile::write(PathBuf::from(&path), pcm)?;
            let url = CString::new(format!("file://{path}")).expect("owned ASCII path");
            let mut reply = 0;
            self.send(ATTACH_INPUT, &id.to_le_bytes(), &url, &mut reply)?;
            Ok(owned)
        }

        fn detach(&mut self) -> io::Result<()> {
            self.command(DETACH_INPUT)
        }

        fn play(&mut self) -> io::Result<()> {
            self.command(PLAY)?;
            super::report(format_args!(
                "{}: playback requested on {OUTPUT}",
                self.name
            ));
            Ok(())
        }

        fn read_events(&mut self, emit: &mut dyn FnMut(Event)) -> io::Result<()> {
            let mut buffer = [0u64; 1024];
            let capacity = c_int::try_from(size_of_val(&buffer)).expect("bounded event buffer");
            let header_size = c_int::try_from(size_of::<ReadRequest>()).expect("fixed request");
            let request = ReadRequest {
                kind: 0x0101,
                size: 16,
                bytes: capacity.cast_unsigned(),
                extended_type: 0x4000, // _IO_XFLAG_NONBLOCK.
                zero: 0,
            };
            arm_timeout()?;
            // SAFETY: request and reply are live, and the latter is aligned to eight bytes.
            let rc = unsafe {
                MsgSend(
                    self.file.as_raw_fd(),
                    (&raw const request).cast(),
                    header_size,
                    buffer.as_mut_ptr().cast(),
                    capacity,
                )
            };
            if rc < 0 {
                let error = io::Error::last_os_error();
                return if error.kind() == io::ErrorKind::WouldBlock {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            let len = usize::try_from(rc).unwrap_or(0);
            if len > size_of_val(&buffer) {
                return Err(io::Error::other(
                    "io-media returned an oversized event buffer",
                ));
            }
            // SAFETY: the initialized reply owns at least len bytes.
            let reply = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast(), len) };
            events(reply, &mut |event| {
                match event {
                    Event::InputEof(id) if !self.read_confirmed => {
                        self.read_confirmed = true;
                        super::report(format_args!("{}: renderer read track {id}", self.name));
                    }
                    _ => {}
                }
                emit(event);
            })
        }
    }

    impl Drop for StockGraph {
        fn drop(&mut self) {
            if let Err(error) = self.command(STOP) {
                super::report(format_args!("{}: io-media stop failed: {error}", self.name));
            } else {
                super::report(format_args!(
                    "{}: stopped private io-media graph",
                    self.name
                ));
            }
            // The owned file closes next; bound its resource-manager call.
            let _ = arm_timeout();
        }
    }
}

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn report(args: std::fmt::Arguments<'_>) {
    let wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    super::log(format_args!("wall_ms={wall} {args}"));
}

#[derive(Default)]
struct Pending {
    generation: u64,
    active: bool,
    shutdown: bool,
    pcm: VecDeque<u8>,
    last_pcm: Option<Instant>,
    dropped: usize,
    last_drop_report: Option<Instant>,
}

type Shared = Arc<(Mutex<Pending>, Condvar)>;

pub(super) struct StockOutput {
    shared: Shared,
    worker: Option<JoinHandle<()>>,
}

impl StockOutput {
    #[cfg(target_os = "nto")]
    pub(super) fn new() -> io::Result<Self> {
        Self::start(native::StockGraph::open)
    }

    fn start<G: Graph>(open: impl FnMut() -> io::Result<G> + Send + 'static) -> io::Result<Self> {
        let shared = Shared::default();
        let receiver = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("mhig-trackplayer".into())
            .spawn(move || playback(&receiver, open))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub(super) fn set_active(&self, active: bool) {
        let (lock, wake) = &*self.shared;
        let mut pending = lock.lock().unwrap();
        pending.generation += 1;
        pending.active = active;
        pending.pcm.clear();
        pending.last_pcm = None;
        pending.dropped = 0;
        pending.last_drop_report = None;
        wake.notify_one();
    }

    pub(super) fn push(&self, data: &[u8]) {
        let (lock, wake) = &*self.shared;
        let mut pending = lock.lock().unwrap();
        if !pending.active || data.is_empty() {
            return;
        }
        if data.len().is_multiple_of(4) && data.len() <= BLOCK_BYTES * 4 - pending.pcm.len() {
            pending.pcm.extend(data);
            pending.last_pcm = Some(Instant::now());
            wake.notify_one();
        } else {
            pending.dropped = pending.dropped.saturating_add(1);
            if pending
                .last_drop_report
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
            {
                pending.last_drop_report = Some(Instant::now());
                let count = pending.dropped;
                drop(pending);
                report(format_args!("stock PCM queue rejected {count} chunk(s)"));
            }
        }
    }
}

impl Drop for StockOutput {
    fn drop(&mut self) {
        let (lock, wake) = &*self.shared;
        lock.lock().unwrap().shutdown = true;
        wake.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn playback<G: Graph>(shared: &Shared, mut open: impl FnMut() -> io::Result<G>) {
    let (lock, wake) = &**shared;
    let mut player: Option<Player<G>> = None;
    let mut generation = 0;
    let mut failed = false;
    loop {
        let mut pending = lock.lock().unwrap();
        if pending.shutdown {
            break;
        }
        if generation != pending.generation {
            generation = pending.generation;
            drop(pending);
            player = None;
            failed = false;
            continue;
        }
        let input_ready = pending.active
            && !failed
            && !pending.pcm.is_empty()
            && player.as_ref().is_none_or(|value| value.input.is_none());
        // After a gap, play a short partial block while the route is active.
        let partial_wait = if input_ready && pending.pcm.len() < BLOCK_BYTES {
            pending
                .last_pcm
                .map(|last| Duration::from_millis(40).saturating_sub(last.elapsed()))
        } else {
            None
        };
        let block = if input_ready && partial_wait.is_none_or(|wait| wait.is_zero()) {
            let size = pending.pcm.len().min(BLOCK_BYTES);
            Some(pending.pcm.drain(..size).collect::<Vec<_>>())
        } else {
            None
        };
        let playing = player.as_ref().is_some_and(|value| value.playing);
        if block.is_none() && !playing {
            if let Some(wait) = partial_wait {
                drop(wake.wait_timeout(pending, wait).unwrap());
            } else {
                drop(wake.wait(pending).unwrap());
            }
            continue;
        }
        drop(pending);
        let result = if let Some(block) = block {
            (|| -> io::Result<()> {
                if player.is_none() {
                    player = Some(Player::new(open()?));
                }
                let route_current = || {
                    let pending = lock.lock().unwrap();
                    !pending.shutdown && pending.generation == generation
                };
                let player = player.as_mut().unwrap();
                if route_current() {
                    player.queue(&block)?;
                    if route_current() {
                        player.start_queued()?;
                    }
                }
                Ok(())
            })()
        } else {
            let result = player.as_mut().unwrap().pump();
            thread::sleep(Duration::from_millis(10));
            result
        };
        if let Err(error) = result {
            report(format_args!("stock media graph refused playback: {error}"));
            player = None;
            failed = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Sender};

    static PCM_BLOCK: [u8; BLOCK_BYTES] = [0; BLOCK_BYTES];

    struct TrackGraph {
        path: PathBuf,
        events: Sender<&'static str>,
        busy: bool,
    }

    impl Graph for TrackGraph {
        type Track = WaveFile;

        fn attach(&mut self, _: u64, data: &[u8]) -> io::Result<WaveFile> {
            WaveFile::write(self.path.clone(), data)
        }

        fn play(&mut self) -> io::Result<()> {
            self.events.send("play").unwrap();
            if self.busy {
                return Err(io::Error::from_raw_os_error(16));
            }
            Ok(())
        }

        fn detach(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn read_events(&mut self, _: &mut dyn FnMut(Event)) -> io::Result<()> {
            Ok(())
        }
    }

    impl Drop for TrackGraph {
        fn drop(&mut self) {
            let _ = self.events.send("graph closed");
        }
    }

    #[test]
    fn busy_stock_player_preserves_every_video_frame() {
        use aa_session::{MediaSink, TeeSink, MEDIA_AUDIO_CHANNEL, VIDEO_CHANNEL};
        use std::{cell::RefCell, rc::Rc};

        struct Pictures(Rc<RefCell<Vec<[Vec<u8>; 3]>>>);
        impl aa_video::FrameOutput for Pictures {
            fn frame(&mut self, frame: &aa_video::Yuv420Frame<'_>, _: Option<u64>) {
                assert_eq!((frame.width, frame.height), (800, 480));
                self.0
                    .borrow_mut()
                    .push([frame.y.to_vec(), frame.u.to_vec(), frame.v.to_vec()]);
            }
        }

        let path = std::env::temp_dir().join(format!("mib1-aa-busy-{}.wav", std::process::id()));
        let (send, receive) = mpsc::channel();
        let worker_path = path.clone();
        let output = StockOutput::start(move || {
            Ok(TrackGraph {
                path: worker_path.clone(),
                events: send.clone(),
                busy: true,
            })
        })
        .unwrap();
        let audio = super::super::AudioSink {
            outputs: std::collections::BTreeMap::new(),
            stock_media: Some(output),
        };
        let with_audio = Rc::default();
        let picture_only = Rc::default();
        let decoder = |pictures| {
            aa_video::DecodingSink::new(Pictures(pictures), aa_video_ffmpeg::software_decoder(1))
                .unwrap_or_else(|(error, _)| panic!("{error}"))
        };
        let mut sink = TeeSink(vec![
            Box::new(decoder(Rc::clone(&with_audio))),
            Box::new(audio),
        ]);
        let mut baseline = decoder(Rc::clone(&picture_only));
        let sample = include_bytes!("../../aa-video-ffmpeg/tests/data/aa-800x480-40-frames.h264");
        sink.start(VIDEO_CHANNEL, 0, 0);
        baseline.start(VIDEO_CHANNEL, 0, 0);
        for (index, unit) in aa_video_ffmpeg::split_access_units(sample)
            .iter()
            .enumerate()
        {
            if index == 10 {
                sink.start(MEDIA_AUDIO_CHANNEL, 0, 0);
                sink.media(MEDIA_AUDIO_CHANNEL, None, &PCM_BLOCK);
                let bound = Duration::from_secs(2);
                assert_eq!(receive.recv_timeout(bound).unwrap(), "play");
                assert_eq!(receive.recv_timeout(bound).unwrap(), "graph closed");
            }
            sink.media(VIDEO_CHANNEL, Some(index as u64), unit);
            baseline.media(VIDEO_CHANNEL, Some(index as u64), unit);
        }
        assert_eq!(with_audio.borrow().len(), 40);
        assert_eq!(*with_audio.borrow(), *picture_only.borrow());
        drop(sink);
        assert!(!path.exists());
        println!("Stock player busy: all 40 decoded pictures match the audio-off baseline");
    }

    #[test]
    fn playback_worker_retires_graph_and_wav_on_busy_stop_drop_and_term() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);

        for mode in ["busy", "stream stop", "exit", "SIGTERM"] {
            let path = std::env::temp_dir().join(format!(
                "mib1-aa-test-{}-{}.wav",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let (send, receive) = mpsc::channel();
            let worker_path = path.clone();
            let output = StockOutput::start(move || {
                Ok(TrackGraph {
                    path: worker_path.clone(),
                    events: send.clone(),
                    busy: mode == "busy",
                })
            })
            .unwrap();
            output.set_active(true);
            output.push(&PCM_BLOCK);
            let bound = Duration::from_secs(2);
            assert_eq!(receive.recv_timeout(bound).unwrap(), "play");
            if mode != "busy" {
                assert!(path.exists());
            }
            match mode {
                "busy" => {}
                "stream stop" => output.set_active(false),
                "SIGTERM" => {
                    extern "C" {
                        fn raise(signal: std::ffi::c_int) -> std::ffi::c_int;
                    }
                    qnx_stop::install().unwrap();
                    // SAFETY: the installed handler sets the process stop flag.
                    assert_eq!(unsafe { raise(qnx_stop::SIGTERM) }, 0);
                    assert_eq!(qnx_stop::signal(), Some(qnx_stop::SIGTERM));
                    drop(output);
                    assert_eq!(receive.recv_timeout(bound).unwrap(), "graph closed");
                    assert!(!path.exists());
                    continue;
                }
                _ => {
                    drop(output);
                    assert_eq!(receive.recv_timeout(bound).unwrap(), "graph closed");
                    assert!(!path.exists());
                    continue;
                }
            }
            assert_eq!(receive.recv_timeout(bound).unwrap(), "graph closed");
            // The receiver remains live after a refused graph or a stream stop.
            let deadline = Instant::now() + bound;
            while path.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(!path.exists());
        }
    }

    #[test]
    fn wav_describes_the_existing_stereo_pcm_bytes() {
        let data = [1, 0, 0xfe, 0xff, 3, 0, 4, 0];
        let bytes = wave(&data);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[4..8], &44u32.to_le_bytes());
        assert_eq!(&bytes[8..16], b"WAVEfmt ");
        assert_eq!(&bytes[20..24], &[1, 0, 2, 0]);
        assert_eq!(&bytes[24..28], &48_000u32.to_le_bytes());
        assert_eq!(&bytes[28..32], &192_000u32.to_le_bytes());
        assert_eq!(&bytes[32..36], &[4, 0, 16, 0]);
        assert_eq!(&bytes[36..44], b"data\x08\x00\x00\x00");
        assert_eq!(&bytes[44..], &data);
    }

    #[derive(Default)]
    struct FakeGraph {
        events: VecDeque<Event>,
        calls: Vec<(&'static str, u64)>,
    }

    impl Graph for FakeGraph {
        type Track = u64;

        fn attach(&mut self, id: u64, _: &[u8]) -> io::Result<u64> {
            self.calls.push(("attach", id));
            Ok(id)
        }

        fn detach(&mut self) -> io::Result<()> {
            self.calls.push(("detach", 0));
            Ok(())
        }

        fn play(&mut self) -> io::Result<()> {
            self.calls.push(("play", 0));
            Ok(())
        }

        fn read_events(&mut self, emit: &mut dyn FnMut(Event)) -> io::Result<()> {
            self.events.drain(..).for_each(emit);
            Ok(())
        }
    }

    #[test]
    fn preloads_the_next_track_without_restarting_current_playback() {
        let mut player = Player::new(FakeGraph::default());
        player.queue(&[0; 4]).unwrap();
        player.start_queued().unwrap();
        player.graph.events.push_back(Event::InputEof(5));
        player.pump().unwrap();
        assert_eq!(player.input, Some(1));

        player.graph.events.push_back(Event::InputEof(1));
        player.pump().unwrap();
        assert!(player.input.is_none());
        player.queue(&[0; 4]).unwrap();
        player.start_queued().unwrap();
        player.graph.events.push_back(Event::Finished(1));
        player.pump().unwrap();
        assert_eq!(player.input, Some(2));
        assert_eq!(
            player.graph.calls,
            [("attach", 1), ("play", 0), ("detach", 0), ("attach", 2)]
        );
    }

    #[test]
    fn restarts_after_the_graph_reports_finished() {
        let mut player = Player::new(FakeGraph::default());
        player.queue(&[0; 4]).unwrap();
        player.start_queued().unwrap();
        player.graph.events.push_back(Event::InputEof(1));
        player.graph.events.push_back(Event::Finished(1));
        player.pump().unwrap();
        assert!(!player.playing);
        player.queue(&[0; 4]).unwrap();
        player.start_queued().unwrap();
        assert_eq!(
            player.graph.calls,
            [
                ("attach", 1),
                ("play", 0),
                ("detach", 0),
                ("attach", 2),
                ("play", 0)
            ]
        );
        player.graph.events.push_back(Event::Error);
        assert!(player.pump().is_err());
    }

    #[test]
    fn reads_aligned_io_media_events_and_refuses_a_truncated_event() {
        let mut wire = vec![12, 0, 0, 0, 99, 0, 0, 0, 1, 2, 3, 4, 0, 0, 0, 0];
        wire.extend_from_slice(&[16, 0, 0, 0, 1, 0, 0, 0]);
        wire.extend_from_slice(&7u64.to_le_bytes());
        let mut decoded = Vec::new();
        events(&wire, &mut |event| decoded.push(event)).unwrap();
        assert_eq!(decoded, [Event::InputEof(7)]);
        assert!(events(&wire[..wire.len() - 1], &mut |_| {}).is_err());
    }
}
