//! Owned MIC capture. All native handles stay on the thread that opens them.

use super::{validate_info, Api, AudioError, PcmInfo};
use aa_session::{MicrophonePacket, MicrophoneSource};
use std::ffi::c_void;
use std::io;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const TAPS: usize = 63;
static CAPTURING: AtomicBool = AtomicBool::new(false);

// The lease belongs to the worker, not its session or JoinHandle. Even a
// timed-out, detached worker prevents a later session from reopening MIC.
struct CaptureLease {
    released: bool,
}
impl CaptureLease {
    fn acquire() -> io::Result<Self> {
        CAPTURING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self { released: true })
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "previous MIC capture is still active",
                )
            })
    }
}
impl Drop for CaptureLease {
    fn drop(&mut self) {
        if self.released {
            CAPTURING.store(false, Ordering::Release);
        }
    }
}

struct CaptureHandle {
    api: Api,
    pointer: *mut c_void,
}
impl CaptureHandle {
    fn close(&mut self) -> bool {
        let pointer = std::mem::replace(&mut self.pointer, std::ptr::null_mut());
        if pointer.is_null() {
            return true;
        }
        let status = unsafe { (self.api.close)(pointer) };
        if status != 0 {
            super::log(format_args!(
                "MIC native close failed status={status}; capture remains disabled"
            ));
        }
        status == 0
    }
}
impl Drop for CaptureHandle {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Low-pass FIR at 7 kHz followed by 3:1 decimation to 16 kHz mono PCM.
/// Filter history, byte alignment and decimation phase survive fragment cuts.
pub struct MicrophoneConverter {
    coefficients: [f64; TAPS],
    history: [f64; TAPS],
    position: usize,
    phase: usize,
    byte: Option<u8>,
}

impl Default for MicrophoneConverter {
    fn default() -> Self {
        let mut coefficients = [0.0; TAPS];
        let center = i32::try_from(TAPS / 2).expect("small filter");
        for (i, coefficient) in coefficients.iter_mut().enumerate() {
            let x = f64::from(i32::try_from(i).expect("small filter") - center);
            let cutoff = 7_000.0 / 48_000.0;
            let sinc = if x == 0.0 {
                2.0 * cutoff
            } else {
                (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x)
            };
            let window = 0.54
                - 0.46
                    * (2.0
                        * std::f64::consts::PI
                        * f64::from(u32::try_from(i).expect("small filter"))
                        / 62.0)
                        .cos();
            *coefficient = sinc * window;
        }
        let sum: f64 = coefficients.iter().sum();
        for value in &mut coefficients {
            *value /= sum;
        }
        Self {
            coefficients,
            history: [0.0; TAPS],
            position: 0,
            phase: 0,
            byte: None,
        }
    }
}

impl MicrophoneConverter {
    /// Convert little-endian input, retaining a partial sample for the next call.
    #[must_use]
    pub fn convert(&mut self, pcm: &[u8]) -> Vec<u8> {
        let mut result = Vec::with_capacity(pcm.len() / 3 + 2);
        for &byte in pcm {
            let Some(low) = self.byte.take() else {
                self.byte = Some(byte);
                continue;
            };
            self.history[self.position] = f64::from(i16::from_le_bytes([low, byte]));
            self.position = (self.position + 1) % TAPS;
            self.phase += 1;
            if self.phase == 3 {
                self.phase = 0;
                let value: f64 = self
                    .coefficients
                    .iter()
                    .enumerate()
                    .map(|(i, c)| c * self.history[(self.position + TAPS - 1 - i) % TAPS])
                    .sum();
                // Filter output is finite, rounded and explicitly saturated.
                #[allow(clippy::cast_possible_truncation)]
                let sample = value
                    .round()
                    .clamp(f64::from(i16::MIN), f64::from(i16::MAX))
                    as i16;
                result.extend_from_slice(&sample.to_le_bytes());
            }
        }
        result
    }
}

struct Worker {
    stop: Arc<AtomicBool>,
    packets: mpsc::Receiver<MicrophonePacket>,
    done: mpsc::Receiver<()>,
    thread: JoinHandle<()>,
}

/// A bounded source opened only while the phone requests its microphone.
/// A native call that violates its documented timeout is retained, and a new
/// capture is refused until cleanup can be completed. The library stays loaded.
pub struct MicrophoneCapture {
    wake: Arc<dyn Fn() + Send + Sync>,
    worker: Option<Worker>,
    close_timeout: Duration,
}

impl MicrophoneCapture {
    /// `wake` must end only the projection loop's read wait.
    #[must_use]
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            wake: Arc::new(wake),
            worker: None,
            close_timeout: Duration::from_secs(2),
        }
    }

    fn close(&mut self) -> io::Result<()> {
        let Some(worker) = self.worker.take() else {
            return Ok(());
        };
        worker.stop.store(true, Ordering::Release);
        if worker.done.recv_timeout(self.close_timeout).is_err() && !worker.thread.is_finished() {
            self.worker = Some(worker);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "MIC capture has not stopped",
            ));
        }
        let _ = worker.thread.join();
        Ok(())
    }
}

impl MicrophoneSource for MicrophoneCapture {
    fn set_open(&mut self, open: bool) -> io::Result<()> {
        self.close()?;
        if !open {
            return Ok(());
        }
        let lease = CaptureLease::acquire()?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let wake = Arc::clone(&self.wake);
        let (tx, packets) = mpsc::sync_channel(32);
        let (ready, opened) = mpsc::channel();
        let (finish, done) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("microphone-MIC".into())
            .spawn(move || {
                let mut lease = lease;
                // A panic or failed native close leaves capture disabled for
                // the process; only a completed cleanup releases the lease.
                lease.released = false;
                lease.released = run(&stopped, &wake, &tx, &ready);
                drop(lease);
                let _ = finish.send(());
            })?;
        self.worker = Some(Worker {
            stop,
            packets,
            done,
            thread,
        });
        match opened.recv_timeout(Duration::from_secs(2)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                let _ = self.close();
                Err(io::Error::other(error))
            }
            Err(error) => {
                let _ = self.close();
                Err(io::Error::other(error))
            }
        }
    }

    fn next_packet(&mut self) -> Option<MicrophonePacket> {
        let worker = self.worker.as_ref()?;
        if worker.stop.load(Ordering::Acquire) {
            return None;
        }
        worker.packets.try_recv().ok()
    }
}

impl Drop for MicrophoneCapture {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn run(
    stop: &AtomicBool,
    wake: &Arc<dyn Fn() + Send + Sync>,
    packets: &mpsc::SyncSender<MicrophonePacket>,
    ready: &mpsc::Sender<Result<(), AudioError>>,
) -> bool {
    let api = match Api::load(c"libnvaudio.so") {
        Ok(api) => api,
        Err(error) => {
            let _ = ready.send(Err(error));
            return true;
        }
    };
    run_with_api(api, stop, wake, packets, ready)
}

fn run_with_api(
    api: Api,
    stop: &AtomicBool,
    wake: &Arc<dyn Fn() + Send + Sync>,
    packets: &mpsc::SyncSender<MicrophonePacket>,
    ready: &mpsc::Sender<Result<(), AudioError>>,
) -> bool {
    let mut handle: *mut c_void = std::ptr::null_mut();
    // All pointers and buffers use the retained MIC recipe's exact layout.
    unsafe {
        if (api.open)(&raw mut handle, c"MIC".as_ptr()) != 0 || handle.is_null() {
            let _ = ready.send(Err(AudioError("MIC channel could not be opened".into())));
            return true;
        }
        let mut owned = CaptureHandle {
            api,
            pointer: handle,
        };
        let mut info: PcmInfo = std::mem::zeroed();
        let rc = (api.info)(handle, &raw mut info);
        if let Err(error) = validate_info(rc, &info, 1, true) {
            let _ = ready.send(Err(error));
            return owned.close();
        }
        if ready.send(Ok(())).is_err() {
            stop.store(true, Ordering::Release);
        }
        let mut filter = MicrophoneConverter::default();
        let mut samples = 0u64;
        let mut buffer = [0u8; 1024];
        let mut dropped = 0u64;
        let mut drop_report = None::<Instant>;
        while !stop.load(Ordering::Acquire) {
            match (api.read)(handle, buffer.as_mut_ptr().cast(), 1024, 15) {
                0 => {
                    let pcm = filter.convert(&buffer);
                    let frames = u64::try_from(pcm.len() / 2).unwrap_or(0);
                    let packet =
                        MicrophonePacket::new(samples.saturating_mul(1_000_000) / 16_000, pcm);
                    samples = samples.saturating_add(frames);
                    if let Ok(packet) = packet {
                        match packets.try_send(packet) {
                            Ok(()) => wake(),
                            Err(mpsc::TrySendError::Full(_)) => {
                                dropped += 1;
                                if drop_report
                                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
                                {
                                    super::log(format_args!(
                                        "MIC protocol queue full, {dropped} fragment(s) dropped"
                                    ));
                                    drop_report = Some(Instant::now());
                                }
                            }
                            Err(mpsc::TrySendError::Disconnected(_)) => break,
                        }
                    }
                }
                3 => {}
                code => {
                    super::log(format_args!("MIC read failed status={code}"));
                    break;
                }
            }
        }
        stop.store(true, Ordering::Release);
        owned.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timed_out_worker_lease_survives_source_drop_and_blocks_fresh_session() {
        let lease = CaptureLease::acquire().unwrap();
        let (release, released) = mpsc::channel();
        let (tx, packets) = mpsc::sync_channel(32);
        let (finish, done) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut lease = lease;
            let _ = released.recv_timeout(Duration::from_secs(2));
            drop(tx);
            lease.released = true;
            drop(lease);
            let _ = finish.send(());
        });
        let mut source = MicrophoneCapture::new(|| {});
        source.close_timeout = Duration::from_millis(1);
        source.worker = Some(Worker {
            stop: Arc::new(AtomicBool::new(false)),
            packets,
            done,
            thread,
        });
        assert_eq!(
            source.set_open(false).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        drop(source);
        let mut fresh = MicrophoneCapture::new(|| {});
        assert_eq!(
            fresh.set_open(true).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        release.send(()).unwrap();
        // Await lease release without acquiring the native device.
        let deadline = Instant::now() + Duration::from_secs(1);
        while CAPTURING.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let mut next = CaptureLease::acquire().unwrap();
        next.released = true;
    }
    fn bytes(samples: impl IntoIterator<Item = i16>) -> Vec<u8> {
        samples.into_iter().flat_map(i16::to_le_bytes).collect()
    }
    #[test]
    fn fragment_boundaries_and_partial_samples_do_not_change_filter_output() {
        let input = bytes((0..1536).map(|i| if i % 4 == 0 { 20000 } else { -12000 }));
        let expected = MicrophoneConverter::default().convert(&input);
        let mut filter = MicrophoneConverter::default();
        let actual: Vec<u8> = input
            .chunks(127)
            .flat_map(|part| filter.convert(part))
            .collect();
        assert_eq!(actual, expected);
        assert_eq!(actual.len(), 1024);
    }
    #[test]
    fn dc_is_preserved_and_above_nyquist_signal_is_attenuated() {
        let dc = MicrophoneConverter::default().convert(&bytes([12000; 1536]));
        assert!(dc[128..]
            .as_chunks::<2>()
            .0
            .iter()
            .all(|p| (i16::from_le_bytes(*p) - 12000).abs() <= 1));
        let high =
            MicrophoneConverter::default().convert(&bytes([12000, 0, -12000, 0].repeat(384)));
        assert!(high[128..]
            .as_chunks::<2>()
            .0
            .iter()
            .all(|p| i16::from_le_bytes(*p).abs() < 120));
    }

    #[test]
    fn native_fragment_recipe_bounds_queue_and_closes_after_stop_or_bad_info() {
        use std::sync::atomic::AtomicUsize;
        static STOP: AtomicBool = AtomicBool::new(false);
        static READS: AtomicUsize = AtomicUsize::new(0);
        static CLOSES: AtomicUsize = AtomicUsize::new(0);
        static BAD: AtomicBool = AtomicBool::new(false);
        unsafe extern "C" fn open(out: *mut *mut c_void, name: *const std::ffi::c_char) -> i32 {
            assert_eq!(unsafe { std::ffi::CStr::from_ptr(name) }, c"MIC");
            unsafe {
                *out = std::ptr::dangling_mut::<u8>().cast();
            }
            0
        }
        unsafe extern "C" fn info(_: *mut c_void, out: *mut PcmInfo) -> i32 {
            let mut value: PcmInfo = unsafe { std::mem::zeroed() };
            value.num_samples = 512;
            value.num_channels = 1;
            value.sample_size = 2;
            value.num_fragments = 3;
            value.sample_rate = 48_000;
            value.read = 1;
            if BAD.load(Ordering::Relaxed) {
                value.read = 0;
            }
            unsafe {
                *out = value;
            }
            0
        }
        unsafe extern "C" fn read(
            _: *mut c_void,
            data: *mut c_void,
            bytes: u32,
            timeout: u32,
        ) -> i32 {
            assert_eq!((bytes, timeout), (1024, 15));
            if READS.fetch_add(1, Ordering::Relaxed) == 40 {
                STOP.store(true, Ordering::Release);
                return 3;
            }
            unsafe {
                std::ptr::write_bytes(data, 0, 1024);
            }
            0
        }
        unsafe extern "C" fn close(_: *mut c_void) -> i32 {
            CLOSES.fetch_add(1, Ordering::Relaxed);
            0
        }
        unsafe extern "C" fn metadata(
            _: *mut c_void,
            _: *const super::super::MetadataSource,
            _: *mut u8,
        ) -> i32 {
            0
        }
        unsafe extern "C" fn write(
            _: *mut c_void,
            _: *const c_void,
            _: u32,
            _: *const u8,
            _: u32,
        ) -> i32 {
            0
        }
        let api = Api {
            open,
            info,
            read,
            close,
            create_metadata: metadata,
            write,
        };
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&wakes);
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        let (tx, rx) = mpsc::sync_channel(32);
        let (ready, opened) = mpsc::channel();
        run_with_api(api, &STOP, &wake, &tx, &ready);
        assert!(opened.try_recv().unwrap().is_ok());
        assert_eq!(rx.try_iter().count(), 32);
        assert_eq!(wakes.load(Ordering::Relaxed), 32);
        assert_eq!(CLOSES.load(Ordering::Relaxed), 1);
        BAD.store(true, Ordering::Relaxed);
        run_with_api(api, &STOP, &wake, &tx, &ready);
        assert!(opened.try_recv().unwrap().is_err());
        assert_eq!(CLOSES.load(Ordering::Relaxed), 2);
        assert_eq!(READS.load(Ordering::Relaxed), 41);
    }
}
