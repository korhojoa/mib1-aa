//! The mib1-aa receiver binary.
//!
//! `--project` switches a real phone into accessory mode over the unit's
//! `io-usb`, runs the opening handshake and then one projection session:
//! the phone's video and audio go to a [`MediaSink`] (a file capture, a
//! decoder with or without a screen, the unit's audio; see `media_sink`),
//! and input events are pushed into the session's input queue by a gesture
//! script (`AA_INPUT`), by the unit's key panel (`AA_UNIT`) or by the HMI's
//! feed (`AA_HMI_FEED`). `--serve` is the same, kept up: one session per
//! phone connection, for as long as the process lives. `--selftest` runs the
//! handshake against an in-process phone peer over loopback, which proves
//! rustls + `RustCrypto`, prost and the framing on armv7 QNX 6.5 with no phone.

use std::net::{TcpListener, TcpStream};
use std::process::ExitCode;
#[cfg(target_os = "nto")]
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[cfg(any(target_os = "nto", test))]
mod instance;

// Keep diagnostics from every receiver branch on the same native log route.
// Host stdout remains usable for protocol tools; native diagnostics go to
// shared slog even when the launcher's stdout/stderr are /dev/null.
macro_rules! eprintln {
    ($($arg:tt)*) => { aa_session::diagnostic("receiver", format_args!($($arg)*)) };
}
#[cfg(target_os = "nto")]
macro_rules! println {
    ($($arg:tt)*) => { aa_session::diagnostic("receiver", format_args!($($arg)*)) };
}



mod sdp;

use aa_proto::data::{
    AudioConfig, AvChannel, AvInputChannel, ChannelDescriptor, ConnectionConfiguration,
    HeadUnitInfo, InputChannelConfig, Insets, PingConfiguration, Sensor, SensorChannel,
    TouchScreenConfig, UiConfig, VendorExtensionChannel, VideoConfig,
};
use aa_proto::messages::{ServiceDiscoveryRequest, ServiceDiscoveryResponse};
use aa_session::input::key;
use aa_session::{
    input_queue, serve_phone_handshake, HeadUnitSession, InputSender, MediaSink, NullSink,
    ScriptedInput, TeeSink, INPUT_CHANNEL, MEDIA_AUDIO_CHANNEL, MIC_CHANNEL, POLL_TICK,
    SENSOR_CHANNEL, SPEECH_AUDIO_CHANNEL, VENDOR_EXTENSION_CHANNEL, VIDEO_CHANNEL,
};

/// The bulk IN read timeout during projection, in milliseconds. Nothing
/// depends on it for timing (wakes end the read); it bounds a wait in which
/// the phone sends nothing at all, not even its answer to the 1 Hz ping.
#[cfg(target_os = "nto")]
const QUIET_READ_TIMEOUT_MS: u32 = 5_000;
#[cfg(target_os = "nto")]
use aa_services_mhig::{feed::HmiFeed, InputMapping, UnitConfig, UnitServices};
use aa_transport::FramedConn;


// The service-discovery response below reproduces the captured response of
// Google's Desktop Head Unit field for field (`docs/dhu-gold-sdr.txt`). It is
// verified to project. Which of its fields the phone actually needs is NOT
// established (see `AA_PROTOCOL_NOTES.md`): change one thing per bench run.

/// Build an audio-sink channel descriptor.
fn audio_channel(channel: u8, audio_type: i32, configs: Vec<AudioConfig>) -> ChannelDescriptor {
    ChannelDescriptor {
        channel_id: Some(i32::from(channel)),
        av_channel: Some(AvChannel {
            stream_type: Some(1), // AUDIO (wire field 1 == available_type AUDIO_PCM)
            audio_type: Some(audio_type),
            audio_configs: configs,
            // DHU's audio sinks do NOT set available_while_in_call.
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The display density reported to the phone: `AA_DPI`, else 160 (the DHU
/// value). A lower density makes the phone draw its UI smaller (more
/// content per screen); values outside 80..=400 are ignored.
fn dpi() -> u32 {
    std::env::var("AA_DPI")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|d| (80..=400).contains(d))
        .unwrap_or(160)
}

/// The projected main-display video sink, matching the captured DHU video
/// service (see `AA_PROTOCOL_NOTES.md`): H.264 baseline, 800x480,
/// `DISPLAY_TYPE_MAIN` with `display_id` 0, and the codec / `real_density` /
/// `viewing_distance` fields. The density is [`dpi`].
fn video_channel() -> ChannelDescriptor {
    let dpi = dpi();
    let video = VideoConfig {
        video_resolution: Some(1), // VIDEO_800x480 (the MIB1 panel)
        video_fps: Some(1),        // VIDEO_FPS_60 (DHU value)
        margin_width: Some(0),
        margin_height: Some(0),
        dpi: Some(dpi),
        decoder_additional_depth: Some(0),
        viewing_distance: Some(500),
        pixel_aspect_ratio_e4: Some(10000),
        real_density: Some(dpi),
        codec: Some(3), // MEDIA_CODEC_VIDEO_H264_BP
        // DHU's values: zero margins, empty insets, UI_THEME_AUTOMATIC.
        ui_config: Some(UiConfig {
            margins: Some(Insets {
                top: Some(0),
                bottom: Some(0),
                left: Some(0),
                right: Some(0),
            }),
            content_insets: Some(Insets::default()),
            stable_content_insets: Some(Insets::default()),
            ui_theme: Some(0), // UI_THEME_AUTOMATIC
        }),
    };
    ChannelDescriptor {
        channel_id: Some(i32::from(VIDEO_CHANNEL)),
        av_channel: Some(AvChannel {
            // DHU's video sink sets NEITHER stream_type (field 1) NOR
            // available_while_in_call (field 5); only video_configs, display_id,
            // display_type. Setting those two was a mib1-aa invention.
            video_configs: vec![video],
            channel_id: Some(0),   // display_id = main
            display_type: Some(0), // DISPLAY_TYPE_MAIN
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The MAIN input service (touchscreen + keycodes), DHU id3.
fn input_channel() -> ChannelDescriptor {
    ChannelDescriptor {
        channel_id: Some(i32::from(INPUT_CHANNEL)),
        input_channel: Some(InputChannelConfig {
            // The desktop head unit's list (home, back, call, end call,
            // search, media transport, media/navigation/phone) plus what the
            // unit's rotary knob needs: the direction pad, select, and the
            // rotary controller code that tells the phone a rotary exists.
            supported_keycodes: [
                key::HOME,
                key::BACK,
                key::CALL,
                key::ENDCALL,
                key::DPAD_UP,
                key::DPAD_DOWN,
                key::DPAD_LEFT,
                key::DPAD_RIGHT,
                key::DPAD_CENTER,
                key::SEARCH,
                key::MEDIA_PLAY_PAUSE,
                key::MEDIA_NEXT,
                key::MEDIA_PREVIOUS,
                key::MEDIA_PLAY,
                key::MEDIA_PAUSE,
                key::ROTARY_CONTROLLER,
                key::MEDIA,
                key::NAVIGATION,
                key::TEL,
            ]
            .into_iter()
            .filter_map(|code| i32::try_from(code).ok())
            .collect(),
            display_id: Some(0), // associate the touchscreen with the MAIN display
            touch_screen_configs: vec![TouchScreenConfig {
                width: 800,
                height: 480,
                touchscreen_type: Some(2), // RESISTIVE (DHU value)
                is_secondary: Some(false),
            }],
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The sensor service (DHU id1): location + night + driving-status, left-hand
/// fuel type, matching the captured DHU SDR.
fn sensor_channel() -> ChannelDescriptor {
    ChannelDescriptor {
        channel_id: Some(i32::from(SENSOR_CHANNEL)),
        sensor_channel: Some(SensorChannel {
            sensors: vec![
                Sensor { r#type: Some(1) },  // LOCATION
                Sensor { r#type: Some(10) }, // NIGHT_DATA
                Sensor { r#type: Some(13) }, // DRIVING_STATUS
            ],
            location_characterization: Some(256),
            fuel_types: vec![1], // FUEL_TYPE_UNLEADED (DHU value)
            ..Default::default()
        }),
        ..Default::default()
    }
}



/// Load optional per-vehicle EV configuration before sending discovery.
fn configured_descriptor<S: std::io::Read + std::io::Write>(
    session: &mut HeadUnitSession<S>,
) -> Result<ServiceDiscoveryResponse, Box<dyn std::error::Error>> {
    let (descriptor, ev) = discovery_configuration()?;
    if let Some(config) = ev {
        session.configure_ev(config);
    }
    Ok(descriptor)
}

fn discovery_configuration(
) -> Result<(ServiceDiscoveryResponse, Option<aa_session::ev::EvConfig>), Box<dyn std::error::Error>>
{
    let mut descriptor = head_unit_descriptor();
    let mut ev = None;
    if std::env::var("AA_NAV").as_deref() == Ok("1") {
        descriptor.channels.push(ChannelDescriptor {
            channel_id: Some(i32::from(aa_session::NAVIGATION_CHANNEL)),
            navigation_channel: Some(aa_proto::data::NavigationChannel {
                minimum_interval_ms: Some(500),
                r#type: Some(1),
                ..Default::default()
            }),
            ..Default::default()
        });
    }
    if let Some(path) = std::env::var_os("AA_EV_MODEL") {
        let capacity = std::env::var("AA_EV_CAPACITY_WH")?.parse()?;
        let connectors = std::env::var("AA_EV_CONNECTORS")?
            .split(',')
            .map(str::parse)
            .collect::<Result<Vec<i32>, _>>()?;
        #[allow(unused_mut)]
        let mut config = aa_session::ev::EvConfig::new(std::fs::read(path)?, capacity, connectors)?;
        let sensor = descriptor
            .channels
            .iter_mut()
            .find_map(|channel| channel.sensor_channel.as_mut())
            .ok_or("no sensor service")?;
        sensor.sensors.push(Sensor { r#type: Some(23) });
        sensor.fuel_types = vec![10];
        sensor.ev_connectors.clone_from(&config.connectors);
        ev = Some(config);
    }
    Ok((descriptor, ev))
}

/// The vendor-extension service (DHU id6 -- the `EchoVendorExtension` example),
/// with exactly DHU's name and package allow-list.
fn vendor_extension_channel() -> ChannelDescriptor {
    ChannelDescriptor {
        channel_id: Some(i32::from(VENDOR_EXTENSION_CHANNEL)),
        vendor_extension_channel: Some(VendorExtensionChannel {
            name: Some("com.example.android.projection.protocol.EchoVendorExtension".to_owned()),
            package_white_list: vec!["com.example.echovendor".to_owned()],
            data: None,
        }),
        ..Default::default()
    }
}

fn media_channels() -> (ChannelDescriptor, Vec<ChannelDescriptor>) {
    // Media sink (DHU id5): gold is 48 kHz stereo, and 2-channel 48 kHz
    // 16-bit PCM is MANDATORY in every advertisement (AA MediaCodecType:
    // PCM is the universal fallback). Experiment runs replace the media
    // advertisement declaratively through `AA_SDP=file.json` (sdp.rs):
    // either one sink with an AudioConfig menu, or `media_sinks`, one sink
    // service per codec. The phone negotiates exactly one codec per sink,
    // so multichannel-in-every-codec means extra sink channels.
    let sdp = sdp::SdpOverride::from_env().unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let mandatory_pcm = AudioConfig {
        sample_rate: Some(48000),
        bit_depth: Some(16),
        channel_count: Some(2),
    };
    let mut extra_media_sinks: Vec<ChannelDescriptor> = Vec::new();
    let media_codec = sdp.as_ref().and_then(|s| s.media_codec).unwrap_or(1);
    let media_configs = match sdp.as_ref().and_then(|s| s.media_sinks.as_ref()) {
        // Complete multi-sink advertisement: the first sink takes the media
        // channel id, the rest ride their own ids (9+). The phone must always
        // find the mandatory PCM stereo sink; sdp.rs validated it exists.
        Some(sinks) => {
            let mut it = sinks.iter();
            let first = it.next().expect("validated non-empty");
            for sink in it {
                extra_media_sinks.push(audio_channel(
                    sink.channel,
                    3, // MEDIA
                    sink.configs
                        .iter()
                        .map(|c| AudioConfig {
                            sample_rate: Some(c.sample_rate),
                            bit_depth: Some(c.bit_depth),
                            channel_count: Some(c.channel_count),
                        })
                        .collect(),
                ));
                if let Some(av) = extra_media_sinks
                    .last_mut()
                    .and_then(|cd| cd.av_channel.as_mut())
                {
                    av.stream_type = Some(sink.codec);
                }
            }
            first
                .configs
                .iter()
                .map(|c| AudioConfig {
                    sample_rate: Some(c.sample_rate),
                    bit_depth: Some(c.bit_depth),
                    channel_count: Some(c.channel_count),
                })
                .collect()
        }
        None => sdp
            .as_ref()
            .and_then(|s| s.media_configs.as_ref())
            .map_or_else(
                || vec![mandatory_pcm],
                |configs| {
                    configs
                        .iter()
                        .map(|c| AudioConfig {
                            sample_rate: Some(c.sample_rate),
                            bit_depth: Some(c.bit_depth),
                            channel_count: Some(c.channel_count),
                        })
                        .collect()
                },
            ),
    };
    let media_codec = match sdp.as_ref().and_then(|s| s.media_sinks.as_ref()) {
        Some(sinks) => sinks.first().expect("validated non-empty").codec,
        None => media_codec,
    };
    let mut media_audio = audio_channel(MEDIA_AUDIO_CHANNEL, 3, media_configs); // MEDIA
    if media_codec != 1 {
        if let Some(av) = media_audio.av_channel.as_mut() {
            av.stream_type = Some(media_codec);
        }
    }
    let has_mandatory = media_audio.av_channel.as_ref().is_some_and(|av| {
        av.stream_type.unwrap_or(1) == 1 && av.audio_configs.contains(&mandatory_pcm)
    }) || extra_media_sinks.iter().any(|cd| {
        cd.av_channel.as_ref().is_some_and(|av| {
            av.stream_type.unwrap_or(1) == 1 && av.audio_configs.contains(&mandatory_pcm)
        })
    });
    if !has_mandatory {
        eprintln!("descriptor omits the mandatory 48000/16/2 PCM media config; refusing");
        std::process::exit(2);
    }
    eprintln!(
        "media sink advertised: codec={media_codec} configs={:?} extra_sinks={}",
        media_audio.av_channel.as_ref().map(|av| &av.audio_configs),
        extra_media_sinks.len()
    );
    (media_audio, extra_media_sinks)
}

#[allow(clippy::too_many_lines)]
fn head_unit_descriptor() -> ServiceDiscoveryResponse {
    let video_channel = video_channel();
    let input_channel = input_channel();
    let sensor_channel = sensor_channel();
    let vendor_extension = vendor_extension_channel();
    // Guidance sink (DHU id4): TWO audio configs -- 16 kHz mono and 48 kHz mono.
    let speech_audio = audio_channel(
        SPEECH_AUDIO_CHANNEL,
        1, // GUIDANCE
        vec![
            AudioConfig {
                sample_rate: Some(16000),
                bit_depth: Some(16),
                channel_count: Some(1),
            },
            AudioConfig {
                sample_rate: Some(48000),
                bit_depth: Some(16),
                channel_count: Some(1),
            },
        ],
    );
    let (media_audio, mut extra_media_sinks) = media_channels();
    // Google's Desktop Head Unit identity (the phone projects to it) and the
    // captured DHU channel order: sensor, video, input, guidance, media, mic.
    ServiceDiscoveryResponse {
        head_unit_name: Some("Google".to_owned()), // field 2 (make)
        car_model: Some("Desktop Head Unit".to_owned()), // field 3 (model)
        car_year: Some("2015".to_owned()),         // field 4
        car_serial: Some("20150101".to_owned()),   // field 5 (vehicle id)
        driver_position: Some(0),                  // field 6 LEFT
        headunit_manufacturer: Some("Google".to_owned()), // field 7
        headunit_model: Some("Desktop Head Unit".to_owned()), // field 8
        sw_build: Some("2022-12-15-495552137".to_owned()), // field 9 (DHU build)
        sw_version: Some("2.1-linux".to_owned()),  // field 10 (DHU version)
        // The working DHU SDR carries ALL of these; mib1-aa must match it exactly.
        session_configuration: Some(0),    // field 13
        display_name: Some(String::new()), // field 14
        probe_for_support: Some(false),    // field 15
        connection_configuration: Some(ConnectionConfiguration {
            // DHU's exact ping configuration (field 16).
            ping_configuration: Some(PingConfiguration {
                timeout_ms: Some(3000),
                interval_ms: Some(1000),
                high_latency_threshold_ms: Some(200),
                tracked_ping_count: Some(5),
            }),
            config_type: None,
        }),
        headunit_info: Some(HeadUnitInfo {
            // field 17, mirroring the top-level identity (as DHU does).
            make: Some("Google".to_owned()),
            model: Some("Desktop Head Unit".to_owned()),
            year: Some("2015".to_owned()),
            vehicle_id: Some("20150101".to_owned()),
            head_unit_make: Some("Google".to_owned()),
            head_unit_model: Some("Desktop Head Unit".to_owned()),
            head_unit_software_build: Some("2022-12-15-495552137".to_owned()),
            head_unit_software_version: Some("2.1-linux".to_owned()),
            vehicle_type: None,
        }),
        // DHU channel order: sensor(1) video(2) input(3) guidance(4) media(5)
        // vendor_extension(6) mic(7), plus any experiment media sinks (9+).
        channels: {
            let mut channels = vec![
                sensor_channel,
                video_channel,
                input_channel,
                speech_audio,
                media_audio,
                vendor_extension,
                mic_channel(),
            ];
            channels.append(&mut extra_media_sinks);
            channels
        },
        ..Default::default()
    }
}

/// The microphone source (media source service, DHU id7): 16 kHz mono PCM.
/// DHU does NOT set `available_while_in_call` here.
fn mic_channel() -> ChannelDescriptor {
    ChannelDescriptor {
        channel_id: Some(i32::from(MIC_CHANNEL)),
        av_input_channel: Some(AvInputChannel {
            stream_type: Some(1), // AUDIO (wire field 1 == available_type PCM)
            audio_config: Some(AudioConfig {
                sample_rate: Some(16000),
                bit_depth: Some(16),
                channel_count: Some(1),
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A sink that appends each stream to its own file: `<prefix>ch<N>.h264` for
/// the video channel (a playable Annex B elementary stream) and
/// `<prefix>ch<N>.pcm` for the audio channels. For bring-up: it proves what
/// the phone sends before a decoder is involved.
struct FileSink {
    prefix: String,
    files: std::collections::BTreeMap<u8, std::fs::File>,
}

impl MediaSink for FileSink {
    fn media(&mut self, channel: u8, _timestamp_us: Option<u64>, data: &[u8]) {
        use std::io::Write as _;
        let prefix = &self.prefix;
        let file = self.files.entry(channel).or_insert_with(|| {
            let video = channel == VIDEO_CHANNEL || matches!(channel, 239 | 240);
            let ext = if video { "h264" } else { "pcm" };
            let path = format!("{prefix}ch{channel}.{ext}");
            std::fs::File::create(&path).unwrap_or_else(|e| {
                eprintln!("capture: cannot create {path}: {e}");
                std::process::exit(1);
            })
        });
        if let Err(e) = file.write_all(data) {
            eprintln!("capture: write for ch {channel} failed: {e}");
            return;
        }
    }
}

/// Set up the picture independently of the unit audio route.
///
/// Call it on the thread that runs the projection loop: the screen's GL
/// context belongs to the thread that opened it.
fn media_sink() -> Result<Box<dyn MediaSink>, Box<dyn std::error::Error>> {
    let video = video_sink()?;
    match std::env::var("AA_AUDIO").as_deref() {
        Ok("mhig") => Ok(video),
        Ok(other) => Err(format!(
            "AA_AUDIO={other:?}: the known audio output is \"mhig\""
        )
        .into()),
        Err(_) => Ok(video),
    }
}



/// Keep the video sink when audio cannot open its devices or route.
#[cfg(any(target_os = "nto", test))]
fn append_mhig_audio(
    outputs: &mut Vec<Box<dyn MediaSink>>,
    audio: Result<Box<dyn MediaSink>, Box<dyn std::error::Error>>,
) -> bool {
    match audio {
        Ok(audio) => {
            outputs.push(audio);
            true
        }
        Err(error) => {
            eprintln!("MHIG audio unavailable; continuing with picture: {error}");
            false
        }
    }
}

/// The routed unit audio mode also binds its microphone on phone request.
#[cfg(target_os = "nto")]
fn configure_microphone<S: std::io::Read + std::io::Write>(
    session: &mut HeadUnitSession<S>,
    sender: &InputSender,
    audio: bool,
) {
    if audio {
        let sender = sender.clone();
        session.configure_microphone(Box::new(aa_audio_mhig::MicrophoneCapture::new(move || {
            sender.wake_projection();
        })));
    }
}

/// The video (or capture) sink for a projection run:
///
/// * `AA_SCREEN=<displayable id>`: decode the video in software and show it
///   in a window of the unit's display manager with that id (first-gen MIB
///   High only; anywhere else opening the window fails with a message);
/// * otherwise `AA_DECODE` set: decode the video in software and show
///   nothing, to measure the decoder in a live session on the bench;
/// * otherwise `AA_CAPTURE=<path prefix>`: write the streams to files;
/// * otherwise nothing.
fn video_sink() -> Result<Box<dyn MediaSink>, Box<dyn std::error::Error>> {
    if let Ok(id) = std::env::var("AA_SCREEN") {
        let id: i32 = id
            .parse()
            .map_err(|_| format!("AA_SCREEN={id:?} is not a displayable id"))?;
        let screen = aa_display_mhig::Screen::open(id)?;
        return decoding_sink(screen, Some(unit_hardware_decoder()));
    }
    if std::env::var_os("AA_DECODE").is_some() {
        // With `AA_HW_DECODE_FAIL` a second software decoder stands in for
        // the hardware one, so the fall-back can be exercised with a real
        // phone on a machine that has no hardware decoder.
        let stand_in = hardware_fault_after().map(|_| aa_video_ffmpeg::software_decoder(1));
        return decoding_sink(aa_video::NoOutput, stand_in);
    }
    Ok(match std::env::var("AA_CAPTURE") {
        Ok(prefix) => Box::new(FileSink {
            prefix,
            files: std::collections::BTreeMap::new(),
        }),
        Err(_) => Box::new(NullSink),
    })
}

/// How the video is decoded, from `AA_VIDEO_DECODE`:
/// `auto` (the default): the hardware decoder, and the software decoder if
/// the hardware one cannot be opened, reports a failure or shows no picture;
/// `hardware`: the hardware decoder only (no picture if it does not work);
/// `software`: libavcodec only.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DecodeChoice {
    Auto,
    Hardware,
    Software,
}

fn decode_choice() -> Result<DecodeChoice, String> {
    match std::env::var("AA_VIDEO_DECODE").as_deref() {
        Err(_) | Ok("auto") => Ok(DecodeChoice::Auto),
        Ok("hardware") => Ok(DecodeChoice::Hardware),
        Ok("software") => Ok(DecodeChoice::Software),
        Ok(other) => Err(format!(
            "AA_VIDEO_DECODE={other:?}: the choices are \"auto\", \"hardware\" and \"software\""
        )),
    }
}

/// `AA_HW_DECODE_FAIL=<n>`, for testing the fall-back: the hardware video
/// path reports a failure once it has been given `n` video units; with 0 it
/// is given the stream and never shows a picture.
fn hardware_fault_after() -> Option<u64> {
    std::env::var("AA_HW_DECODE_FAIL")
        .ok()
        .and_then(|n| n.parse().ok())
}

/// The software decoder (libavcodec) into `output`.
fn software_sink<O: aa_video::FrameOutput>(output: O) -> Result<aa_video::DecodingSink<O>, String> {
    aa_video::DecodingSink::new(output, aa_video_ffmpeg::software_decoder(1))
        .map_err(|(fault, _)| format!("the software decoder cannot be opened: {fault}"))
}

/// A sink that decodes the video into `output`: with `hardware` first and
/// libavcodec as the fall-back (see [`DecodeChoice`]), or with libavcodec
/// alone when there is no hardware decoder to try.
fn decoding_sink<O: aa_video::FrameOutput + 'static>(
    output: O,
    hardware: Option<aa_video::OpenDecoder>,
) -> Result<Box<dyn MediaSink>, Box<dyn std::error::Error>> {
    let choice = decode_choice()?;
    let Some(hardware) = hardware.filter(|_| choice != DecodeChoice::Software) else {
        if choice == DecodeChoice::Hardware {
            return Err("AA_VIDEO_DECODE=hardware: this build has no hardware decoder here".into());
        }
        return Ok(Box::new(software_sink(output)?));
    };
    match aa_video::DecodingSink::new(output, hardware) {
        Ok(hardware) if choice == DecodeChoice::Hardware => Ok(Box::new(hardware)),
        Ok(hardware) => {
            let hardware = FaultInjected {
                inner: hardware,
                fail_after: hardware_fault_after(),
                units: 0,
            };
            Ok(Box::new(aa_video::FallbackSink::new(
                hardware,
                Box::new(
                    |hardware: FaultInjected<aa_video::DecodingSink<O>>, _reason| {
                        let software = software_sink(hardware.inner.into_output())?;
                        Ok(Box::new(software) as Box<dyn MediaSink>)
                    },
                ),
            )))
        }
        Err((fault, _)) if choice == DecodeChoice::Hardware => {
            Err(format!("the hardware decoder cannot be opened: {fault}").into())
        }
        Err((fault, output)) => {
            eprintln!(
                "{} [video] the hardware decoder cannot be opened: {fault}; software decode is used",
                aa_session::stamp()
            );
            Ok(Box::new(software_sink(output)?))
        }
    }
}


/// The unit's hardware H.264 decoder: `OMX.Nvidia.h264.decode` through the
/// unit's `OpenMAX` core (`docs/MHIG-OMX-DECODE.md`). `AA_OMX_LIBRARY` and
/// `AA_OMX_COMPONENT` override the library and component names. One
/// decoder is opened and closed when the receiver starts, to show that it
/// can be; after that a decoder exists only while a video stream runs.
/// Where the library is missing, or the decoder fails, libavcodec decodes.
fn unit_hardware_decoder() -> aa_video::OpenDecoder {
    let mut config = aa_video_omx::OmxConfig::default();
    if let Ok(library) = std::env::var("AA_OMX_LIBRARY") {
        config.library = library;
    }
    if let Ok(component) = std::env::var("AA_OMX_COMPONENT") {
        config.component = component;
    }
    aa_video_omx::hardware_decoder(config)
}

/// A hardware video sink with the test fault of [`hardware_fault_after`]
/// (none when that is `None`).
struct FaultInjected<H> {
    inner: H,
    fail_after: Option<u64>,
    units: u64,
}

impl<H: MediaSink> MediaSink for FaultInjected<H> {
    fn start(&mut self, channel: u8, session: i32, config: u32) {
        self.inner.start(channel, session, config);
    }

    fn media(&mut self, channel: u8, timestamp_us: Option<u64>, data: &[u8]) {
        if channel == VIDEO_CHANNEL {
            self.units += 1;
            // "Never shows a picture": the stream stops here.
            if self.fail_after == Some(0) {
                return;
            }
        }
        self.inner.media(channel, timestamp_us, data);
    }

    fn stop(&mut self, channel: u8) {
        self.inner.stop(channel);
    }

    fn video_focus(&mut self, projected: bool) {
        self.inner.video_focus(projected);
    }

    fn take_stream_restart_request(&mut self) -> bool {
        self.inner.take_stream_restart_request()
    }
}

impl<H: aa_video::HardwareVideoSink> aa_video::HardwareVideoSink for FaultInjected<H> {
    fn failure(&self) -> Option<String> {
        self.inner.failure().or_else(|| {
            self.fail_after
                .filter(|&n| n > 0 && self.units >= n)
                .map(|n| format!("AA_HW_DECODE_FAIL: test fault after {n} unit(s)"))
        })
    }

    fn pictures(&self) -> u64 {
        self.inner.pictures()
    }
}

/// How the unit's touch coordinates and keys become Android Auto input:
/// the defaults, with the coordinate range from `AA_TOUCH_RANGE` (`WxH`,
/// default `800x480`) when it is set.
#[cfg(target_os = "nto")]
fn input_mapping() -> Result<InputMapping, String> {
    let mut mapping = InputMapping::default();
    if let Ok(text) = std::env::var("AA_TOUCH_RANGE") {
        let range = text
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
        let (width, height) = range.ok_or_else(|| format!("AA_TOUCH_RANGE={text:?} is not WxH"))?;
        mapping.touch_width = width;
        mapping.touch_height = height;
    }
    Ok(mapping)
}

/// Connect to the HMI input feed when `AA_HMI_FEED` is set (an address or 1
/// for the default). The HMI also gets each input sample.
#[cfg(target_os = "nto")]
fn hmi_feed(sender: InputSender) -> Result<Option<HmiFeed>, Box<dyn std::error::Error>> {
    let Ok(value) = std::env::var("AA_HMI_FEED") else {
        if std::env::var("AA_MENU_ENTRY").as_deref() == Ok("1") {
            return Err("AA_MENU_ENTRY=1 requires AA_HMI_FEED".into());
        }
        return Ok(None);
    };
    let address = if value == "1" {
        aa_services_mhig::feed::DEFAULT_FEED
    } else {
        value.as_str()
    };
    if std::env::var("AA_MENU_ENTRY").as_deref() == Ok("1") {
        if std::env::var_os("AA_UNIT").is_none() {
            return Err("AA_MENU_ENTRY=1 requires AA_UNIT display-context management".into());
        }
        let displayable = std::env::var("AA_SCREEN")
            .map_err(|_| "AA_MENU_ENTRY=1 requires AA_SCREEN for the actual window")?
            .parse()
            .map_err(|_| "AA_SCREEN is not a displayable id")?;
        return Ok(Some(HmiFeed::connect_with_entry(
            address,
            input_mapping()?,
            sender,
            displayable,
        )?));
    }
    Ok(Some(HmiFeed::connect(address, input_mapping()?, sender)?))
}

/// Passive HMI feed and optional guidance output; never suppresses native input.
#[cfg(target_os = "nto")]
struct HmiFeedSink(HmiFeed);

#[cfg(target_os = "nto")]
impl MediaSink for HmiFeedSink {
    fn navigation(&mut self, guidance: &aa_session::navigation::Guidance) {
        if std::env::var("AA_NAV").as_deref() == Ok("1") {
            self.0.guidance(guidance);
        }
    }
    fn media(&mut self, _channel: u8, _timestamp_us: Option<u64>, _data: &[u8]) {}
}

/// Connect to the unit's own services when `AA_UNIT` is set (first-gen MIB
/// High only): the key panel's touch, keys and rotary go into `sender`
/// (unless `AA_HMI_FEED` supplies the input), and the returned handle shows
/// and hides the receiver's window.
///
/// What it changes on the unit: it announces a further agent to the unit's
/// broker, subscribes to key-panel notifications, and (when the phone takes
/// video focus) declares one more display context and switches to it, then
/// switches back when the phone gives focus up or the receiver ends.
///
/// Settings, all optional: `AA_UNIT_AGENT` (agent id, default the spare
/// "testclient" 503), `AA_UNIT_BROKER` (endpoint, default
/// `/dev/eso/broker`), `AA_UNIT_PEERS` (`id=endpoint` pairs separated by
/// `,` for agents with no built-in endpoint), `AA_TOUCH_RANGE` (`WxH`, the
/// range of the key panel's touch coordinates, default `800x480`),
/// `AA_UNIT_CONTEXT` (display context id to declare, default 17). The
/// displayable id is the one given in `AA_SCREEN` (default 56).
#[cfg(target_os = "nto")]
fn unit_services(sender: InputSender) -> Result<Option<UnitServices>, Box<dyn std::error::Error>> {
    if std::env::var_os("AA_UNIT").is_none() && std::env::var("AA_AUDIO").as_deref() != Ok("mhig") {
        return Ok(None);
    }
    let mut config = UnitConfig::default();
    let setting = |name: &str| std::env::var(name).ok();
    if let Some(text) = setting("AA_UNIT_AGENT") {
        config.agent_id = text
            .parse()
            .map_err(|_| format!("AA_UNIT_AGENT={text:?} is not an agent id"))?;
    }
    if let Some(text) = setting("AA_UNIT_BROKER") {
        config.broker = text.parse()?;
    }
    if let Some(text) = setting("AA_UNIT_PEERS") {
        for pair in text.split(',').filter(|p| !p.trim().is_empty()) {
            let (id, endpoint) = pair
                .split_once('=')
                .ok_or_else(|| format!("AA_UNIT_PEERS entry {pair:?} is not id=endpoint"))?;
            let id = id
                .trim()
                .parse()
                .map_err(|_| format!("AA_UNIT_PEERS entry {pair:?}: bad agent id"))?;
            config.peers.push((id, endpoint.trim().parse()?));
        }
    }
    config.mapping = input_mapping()?;
    // With the HMI's feed as the input, this process does not attach to the
    // key panel itself.
    config.key_panel =
        std::env::var_os("AA_UNIT").is_some() && std::env::var_os("AA_HMI_FEED").is_none();
    if let Some(text) = setting("AA_UNIT_CONTEXT") {
        config.context_id = text
            .parse()
            .map_err(|_| format!("AA_UNIT_CONTEXT={text:?} is not a context id"))?;
    }
    if let Some(text) = setting("AA_SCREEN") {
        config.displayable_id = text
            .parse()
            .map_err(|_| format!("AA_SCREEN={text:?} is not a displayable id"))?;
    }
    Ok(Some(UnitServices::connect(config, sender)?))
}

#[cfg(target_os = "nto")]
fn add_unit_outputs(
    outputs: &mut Vec<Box<dyn MediaSink>>,
    sender: &InputSender,
) -> Result<bool, Box<dyn std::error::Error>> {
    let display = std::env::var_os("AA_UNIT").is_some();
    let unit = match unit_services(sender.clone()) {
        Ok(Some(unit)) => unit,
        Ok(None) => return Ok(false),
        Err(error) if !display => return Ok(append_mhig_audio(outputs, Err(error))),
        Err(error) => return Err(error),
    };
    let mut audio = false;
    if std::env::var("AA_AUDIO").as_deref() == Ok("mhig") {
        let mut config = aa_audio_mhig::AudioConfig::default();
        if let Ok(name) = std::env::var("AA_AUDIO_MEDIA") {
            config.media_channel = name;
        }
        if let Ok(name) = std::env::var("AA_AUDIO_GUIDANCE") {
            config.guidance_channel = name;
        }
        let route = (|| -> Result<Box<dyn MediaSink>, Box<dyn std::error::Error>> {
            let sink = aa_audio_mhig::AudioSink::open(&config)?;
            Ok(Box::new(unit.route_audio(Box::new(sink))?))
        })();
        audio = append_mhig_audio(outputs, route);
    }
    outputs.push(Box::new(UnitFocus {
        services: unit,
        manage_display: display,
    }));
    Ok(audio)
}

/// Shows the receiver's window on the unit while the phone holds video focus
/// and gives the screen back to the unit's HMI when the phone releases it
/// (the user chose "Exit" in Android Auto).
#[cfg(target_os = "nto")]
struct UnitFocus {
    services: UnitServices,
    manage_display: bool,
}

#[cfg(target_os = "nto")]
impl MediaSink for UnitFocus {
    fn media(&mut self, _channel: u8, _timestamp_us: Option<u64>, _data: &[u8]) {}

    fn video_focus(&mut self, projected: bool) {
        if !self.manage_display {
            return;
        }
        let result = if projected {
            self.services.show()
        } else {
            self.services.hide()
        };
        if let Err(e) = result {
            eprintln!("{} [unit] {e}", aa_session::stamp());
        }
    }
}

/// Start the bench input: the gesture script in `AA_INPUT`, played into
/// `sender` on its own thread from now. Entries are `MS:GESTURE` separated by
/// `;`, for example `6000:tap:43,439;9000:swipe:400,380:400,120;12000:key:4`
/// (forms in `aa_session::input::Gesture::parse`). It proves the input channel
/// against a real phone before the unit's touchscreen is bound. Call it right
/// before the projection loop starts. No variable, no input.
fn play_scripted_input(sender: InputSender) -> Result<(), String> {
    let script = ScriptedInput::parse(&std::env::var("AA_INPUT").unwrap_or_default())?;
    if script.remaining() > 0 {
        script.play(sender);
    }
    Ok(())
}

/// The optional session limit `AA_RUN_SECS`. Without it, a session has no limit.
fn run_bound() -> Option<Duration> {
    let secs = std::env::var("AA_RUN_SECS").ok()?;
    secs.parse().ok().map(Duration::from_secs)
}

fn selftest() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "nto")]
    {
        instance::selftest()?;
        eprintln!("native USB singleton selftest OK: duplicate refused and registration released");
    }
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let phone = thread::spawn(move || -> Result<ServiceDiscoveryResponse, String> {
        let (stream, _) = listener.accept().map_err(|e| e.to_string())?;
        let mut conn = FramedConn::new(stream);
        let request = ServiceDiscoveryRequest {
            device_name: Some("bench-phone".to_owned()),
            device_brand: Some("mib1-aa".to_owned()),
            ..Default::default()
        };
        serve_phone_handshake(&mut conn, &request).map_err(|e| e.to_string())
    });

    let conn = FramedConn::connect(addr)?;
    let mut session = HeadUnitSession::new(conn)?;
    let descriptor = configured_descriptor(&mut session)?;
    let request = session.run_handshake(&descriptor)?;
    let response = phone.join().map_err(|_| "phone thread panicked")??;

    println!(
        "selftest OK: handshake complete; phone device_name={:?}, head unit answered head_unit_name={:?}",
        request.device_name.as_deref(),
        response.head_unit_name.as_deref()
    );
    Ok(())
}

/// Run the opening handshake over the real USB/AOA transport (the unit's
/// `io-usb`, or `devu-vaa` on the bench) against a connected phone.
#[cfg(target_os = "nto")]
fn run_usb(mountpoint: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let stream = aa_usb::UsbAoaStream::open(mountpoint, 30_000)?;
    let conn = FramedConn::new(stream);
    let mut session = HeadUnitSession::new(conn)?;
    let descriptor = configured_descriptor(&mut session)?;
    let request = session.run_handshake(&descriptor)?;
    println!(
        "usb handshake OK: phone -> device_name={:?} device_brand={:?}",
        request.device_name.as_deref(),
        request.device_brand.as_deref()
    );
    Ok(())
}

/// Switch a real Android phone into AOA accessory mode over `io-usb` and run
/// the opening handshake against it. `mountpoint` defaults to the unit's real
/// USB controller (`/dev/io-usb`), where the phone enumerates; unlike `--usb`,
/// this path performs the AOA control-request switch (51/52/53) itself rather
/// than expecting a device already in accessory mode.
#[cfg(target_os = "nto")]
fn run_aoa(mountpoint: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    // None -> qnx-usbdi's DEFAULT_PATH (/dev/io-usb/io-usb). Bound the switch
    // and re-enumeration wait; this also covers the user approving Android Auto
    // on the phone the first time.
    let stream = aa_usb::UsbAoaStream::open_phone(mountpoint, 60_000)?;
    let conn = FramedConn::new(stream);
    let mut session = HeadUnitSession::new(conn)?;
    let descriptor = configured_descriptor(&mut session)?;
    let request = session.run_handshake(&descriptor)?;
    println!(
        "aoa handshake OK: phone -> device_name={:?} device_brand={:?}",
        request.device_name.as_deref(),
        request.device_brand.as_deref()
    );
    Ok(())
}






/// Switch a real phone into AOA mode, run the opening handshake, then run the
/// projection loop: accept the video channel open/setup, grant focus, and
/// receive the H.264 stream. Loops until the phone disconnects.
#[cfg(target_os = "nto")]
fn run_project(mountpoint: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let video = media_sink()?;
    let stream = aa_usb::UsbAoaStream::open_phone(mountpoint, 60_000)?;
    // The projection loop blocks in the bulk IN read. An input event and the
    // loop's ping timer end that wait through the stream's waker, so the read
    // timeout only has to bound a silence in which even the phone's answer to
    // a ping is missing.
    let (sender, input) = input_queue(stream.waker());
    // The unit's own services (AA_UNIT): its touch, keys and rotary feed the
    // same queue, and its display context follows the phone's video focus.
    let mut sink = TeeSink(vec![video]);
    let audio = add_unit_outputs(&mut sink.0, &sender)?;
    // Or input from the HMI feed (AA_HMI_FEED).
    if let Some(feed) = hmi_feed(sender.clone())? {
        sink.0.push(Box::new(HmiFeedSink(feed)));
    }
    let conn = FramedConn::new(stream);
    let mut session = HeadUnitSession::new(conn)?;
    let descriptor = configured_descriptor(&mut session)?;
    let request = session.run_handshake(&descriptor)?;
    println!(
        "handshake OK: phone -> device_name={:?} device_brand={:?}; starting projection",
        request.device_name.as_deref(),
        request.device_brand.as_deref()
    );
    session
        .conn_mut()
        .get_mut()
        .set_read_timeout_ms(QUIET_READ_TIMEOUT_MS);
    // Also bound the OUT direction: after the pipe is primed, a bulk write
    // that blocks for seconds means the phone stopped draining (a
    // dead phone parked the loop in a ping write for the full 30 s default).
    session.conn_mut().get_mut().set_io_timeout_ms(2_000);
    configure_microphone(&mut session, &sender, audio);
    play_scripted_input(sender)?;
    let outcome = session.project(run_bound(), &mut sink, &input);
    if let Err(e) = &outcome {
        eprintln!("projection ended: {e}");
    }
    match session.byebye() {
        Ok(()) => println!("BYEBYE sent"),
        Err(e) => eprintln!("BYEBYE send failed: {e}"),
    }
    outcome?;
    Ok(())
}

/// How long `--serve` waits before it looks for a phone again after a
/// session that did not get as far as projecting, or after io-usb refused the
/// connection: it bounds how often a phone that keeps failing is switched.
#[cfg(target_os = "nto")]
const SERVE_RETRY_PAUSE: Duration = Duration::from_secs(5);

/// Stay up: wait for a phone, run a projection session with it until it is
/// unplugged or ends the session, give the screen back, and wait again.
///
/// The sinks and the unit's services are opened once and live as long as the
/// process: the window (`AA_SCREEN`), the audio channels (`AA_AUDIO`), the
/// display context and key panel (`AA_UNIT`), the HMI's feed (`AA_HMI_FEED`).
/// Between sessions the process sleeps in the wait for io-usb's insertion
/// event; it polls nothing.
///
/// While a phone is connected: the phone's own request shows Android Auto;
/// one of the unit's mode keys (menu, radio, media, ...) gives the screen
/// back to the HMI and the phone stays connected. The Android Auto entry of
/// the extension shows it again. "Exit" in Android Auto gives the screen back
/// as well.
///
/// `AA_RUN_SECS`, when set, bounds every session (for the bench: the next
/// session then starts with the phone still plugged in). `AA_INPUT` is
/// played at the start of every session.
#[cfg(target_os = "nto")]
fn run_serve(mountpoint: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    type Wake = Box<dyn Fn() + Send + Sync>;
    let mut sink = TeeSink(vec![media_sink()?]);
    // One input queue for the life of the process. Its wake function reaches
    // the transport of the session in progress, and nothing between sessions.
    let current_wake: Arc<Mutex<Option<Wake>>> = Arc::new(Mutex::new(None));
    let (sender, input) = input_queue({
        let current_wake = Arc::clone(&current_wake);
        move || {
            if let Some(wake) = lock_ignoring_poison(&current_wake).as_ref() {
                wake();
            }
        }
    });
    let audio = add_unit_outputs(&mut sink.0, &sender)?;
    if let Some(feed) = hmi_feed(sender.clone())? {
        sink.0.push(Box::new(HmiFeedSink(feed)));
    }
    let bound = run_bound();
    let mut sessions = 0u32;
    while !aa_usb::stop::requested() {
        eprintln!(
            "{} [serve] waiting for a phone ({} session(s) so far)",
            aa_session::stamp(),
            sessions
        );
        let stream = match aa_usb::UsbAoaStream::wait_for_phone(mountpoint) {
            Ok(stream) => stream,
            Err(_) if aa_usb::stop::requested() => break,
            Err(e) => {
                eprintln!(
                    "{} [serve] no phone session: {e}; looking again after {} s",
                    aa_session::stamp(),
                    SERVE_RETRY_PAUSE.as_secs()
                );
                thread::sleep(SERVE_RETRY_PAUSE);
                continue;
            }
        };
        sessions += 1;
        *lock_ignoring_poison(&current_wake) = Some(Box::new(stream.waker()));
        let outcome = serve_session(stream, &mut sink, &input, &sender, bound, audio);
        *lock_ignoring_poison(&current_wake) = None;
        // However the session ended, the unit gets its screen and its input
        // back and every stream is closed.
        sink.video_focus(false);
        for channel in [VIDEO_CHANNEL, SPEECH_AUDIO_CHANNEL, MEDIA_AUDIO_CHANNEL] {
            sink.stop(channel);
        }
        if aa_usb::stop::requested() {
            break;
        }
        if let Ok(true) = outcome {
            eprintln!("{} [serve] session {sessions} ended", aa_session::stamp());
        } else {
            if let Err(e) = &outcome {
                eprintln!(
                    "{} [serve] session {sessions} ended: {e}",
                    aa_session::stamp()
                );
            }
            // It did not get as far as projecting, or it ended with an
            // error (the usual one: the phone was unplugged). Do not
            // switch the same phone again at once.
            thread::sleep(SERVE_RETRY_PAUSE);
        }
    }
    Ok(())
}

/// One phone session of [`run_serve`]: the handshake, then projection until
/// the transport ends or `bound` passes. `Ok(true)` when projection ran and
/// ended without an error (only `bound` does that).
#[cfg(target_os = "nto")]
fn serve_session(
    stream: aa_usb::UsbAoaStream,
    sink: &mut dyn MediaSink,
    input: &aa_session::InputQueue,
    sender: &InputSender,
    bound: Option<Duration>,
    audio: bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    let conn = FramedConn::new(stream);
    let mut session = HeadUnitSession::new(conn)?;
    let descriptor = configured_descriptor(&mut session)?;
    let request = session.run_handshake(&descriptor)?;
    eprintln!(
        "{} [serve] handshake OK: phone device_name={:?} device_brand={:?}; projecting",
        aa_session::stamp(),
        request.device_name.as_deref(),
        request.device_brand.as_deref()
    );
    session
        .conn_mut()
        .get_mut()
        .set_read_timeout_ms(QUIET_READ_TIMEOUT_MS);
    session.conn_mut().get_mut().set_io_timeout_ms(2_000);
    configure_microphone(&mut session, sender, audio);
    play_scripted_input(sender.clone())?;
    session.project(bound, sink, input)?;
    // Only the bound ends projection without an error: close the phone's
    // session so the next one starts clean.
    if let Err(e) = session.byebye() {
        eprintln!("{} [serve] BYEBYE send failed: {e}", aa_session::stamp());
    }
    Ok(true)
}

/// Lock `mutex`; a panic on another thread while it held the lock does not
/// make the value unusable here.
#[cfg(target_os = "nto")]
fn lock_ignoring_poison<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// USB<->TCP transport relay: expose the phone's raw Android Auto accessory
/// byte stream on a TCP socket so a tool on another host (e.g. aa-proxy-rs for
/// decrypted MITM logging) can drive the phone while it stays plugged into this
/// unit. Listens on `listen`, and on the first client: switches the phone into
/// AOA accessory mode, then relays raw bytes both ways until either side
/// closes. Reusable for any remote-transport debugging, not just projection.
#[cfg(target_os = "nto")]
fn run_bridge(listen: &str, mountpoint: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{ErrorKind, Read as _, Write as _};
    let listener = TcpListener::bind(listen)?;
    println!("bridge: listening on {listen}; waiting for a client...");
    let (mut tcp, peer) = listener.accept()?;
    println!("bridge: client {peer} connected; switching phone to AOA accessory...");
    let mut usb = aa_usb::UsbAoaStream::open_phone(mountpoint, 60_000)?;
    // Short read windows so the single-threaded poll stays responsive both ways.
    usb.set_read_timeout_ms(20);
    tcp.set_read_timeout(Some(Duration::from_millis(20)))?;
    tcp.set_nodelay(true).ok();
    println!("bridge: phone in accessory mode; relaying raw AA bytes USB<->TCP");
    let mut ubuf = vec![0u8; 32768];
    let mut tbuf = vec![0u8; 32768];
    let (mut from_usb, mut from_tcp) = (0u64, 0u64);
    loop {
        match usb.read(&mut ubuf) {
            Ok(0) => {}
            Ok(n) => {
                tcp.write_all(&ubuf[..n])?;
                from_usb += n as u64;
            }
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(e) => {
                eprintln!("bridge: USB read ended: {e}");
                break;
            }
        }
        match tcp.read(&mut tbuf) {
            Ok(0) => {
                println!("bridge: client closed the connection");
                break;
            }
            Ok(n) => {
                usb.write_all(&tbuf[..n])?;
                from_tcp += n as u64;
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {}
            Err(e) => {
                eprintln!("bridge: TCP read ended: {e}");
                break;
            }
        }
    }
    println!("bridge: done ({from_usb} bytes USB->TCP, {from_tcp} bytes TCP->USB)");
    Ok(())
}

/// Diagnostic: run the head-unit session over a TCP connection instead of USB,
/// connecting to `addr` as the head unit (TLS client). Used with aa-proxy-rs as
/// the phone (phone on USB -> aa-proxy mitm -> this on :5277), so aa-proxy logs
/// mib1-aa's decrypted session exactly as it logs DHU. Runs on the host; no USB.
fn run_hu_tcp(addr: &str) -> Result<(), Box<dyn std::error::Error>> {
    let stream = TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let conn = FramedConn::new(stream);
    let mut session = HeadUnitSession::new(conn)?;
    let descriptor = configured_descriptor(&mut session)?;
    let request = session.run_handshake(&descriptor)?;
    println!(
        "hu-tcp handshake OK: phone -> device_name={:?} device_brand={:?}; starting projection",
        request.device_name.as_deref(),
        request.device_brand.as_deref()
    );
    // A TCP read has nothing that can end its wait, so this diagnostic
    // transport keeps a short read timeout and the loop sends input and pings
    // between reads (see `POLL_TICK`).
    session
        .conn_mut()
        .get_mut()
        .set_read_timeout(Some(POLL_TICK))?;
    let (sender, input) = input_queue(|| {});
    let mut sink = TeeSink(vec![media_sink()?]);
    #[cfg(target_os = "nto")]
    {
        let audio = add_unit_outputs(&mut sink.0, &sender)?;
        configure_microphone(&mut session, &sender, audio);
    }
    play_scripted_input(sender)?;
    let outcome = session.project(run_bound(), &mut sink, &input);
    if let Err(e) = &outcome {
        eprintln!("projection ended: {e}");
    }
    match session.byebye() {
        Ok(()) => println!("BYEBYE sent"),
        Err(e) => eprintln!("BYEBYE send failed: {e}"),
    }
    outcome?;
    Ok(())
}

/// Act as the phone: TCP-connect to `addr` (the devu-vaa bridge, or any peer
/// speaking raw AA framing) and serve the opening handshake. The bench
/// stand-in for a real phone over the virtual-USB device.
fn run_phone(addr: &str) -> Result<(), Box<dyn std::error::Error>> {
    let stream = TcpStream::connect(addr)?;
    let mut conn = FramedConn::new(stream);
    let request = ServiceDiscoveryRequest {
        device_name: Some("mib1-aa-bench-phone".to_owned()),
        device_brand: Some("mib1-aa".to_owned()),
        ..Default::default()
    };
    let response = serve_phone_handshake(&mut conn, &request)?;
    println!(
        "phone: handshake served; head unit answered head_unit_name={:?} car_model={:?}",
        response.head_unit_name.as_deref(),
        response.car_model.as_deref()
    );
    Ok(())
}

/// Keep devu-vaa's wireless policy fresh so it presents the virtual USB
/// device on a bench with no real Bluetooth phone. devu-vaa shows the device
/// only while `VAA_CONTROL_DIR/policy` names a selected+allowed address whose
/// `updated_ms` is within `LEASE_MS` (10 s); the live wireless flow refreshes
/// it from btsvcd. This stands in for btsvcd: it rewrites `<dir>/policy` and
/// `<dir>/session` for `addr` every few seconds until killed. QNX `date` has no
/// `%s`, which is why this computes the epoch milliseconds itself. Formats are
/// from Raspberry-QNX `rust/vchiq/vusb/src/wireless_policy.rs`.
fn run_policy(dir: &str, addr: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::time::{SystemTime, UNIX_EPOCH};

    // No mkdir: on QNX `/tmp` is `/dev/shmem` and has no subdirectories, so the
    // control dir must be an existing directory and the files are written flat
    // (VAA_CONTROL_DIR=/tmp -> /tmp/policy, since control_path is <dir>/policy).
    let policy_path = format!("{dir}/policy");
    let session_path = format!("{dir}/session");
    println!("policy: refreshing {policy_path} + session for {addr} every 3s (kill to stop)");
    loop {
        let now_ms = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())
            .unwrap_or(u64::MAX);
        // PPS attribute syntax (`name::value`): devu-vaa's read_control runs
        // pps::decode, which flattens this to the `name=value` form the policy
        // parser wants. Writing the flat form directly is rejected by decode.
        let policy = format!(
            "version::1\nrevision::1\nepoch::1\nupdated_ms::{now_ms}\nenabled::1\nselected::{addr}\nallow::{addr}\nend::1\n"
        );
        let session = format!(
            "version::1\nepoch::1\nupdated_ms::{now_ms}\npeer::{addr}\nsession::1\nend::1\n"
        );
        std::fs::write(&policy_path, policy)?;
        std::fs::write(&session_path, session)?;
        std::thread::sleep(Duration::from_secs(3));
    }
}

fn report(label: &str, result: Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{label} FAILED: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Print the exact encoded `ServiceDiscoveryResponse` (the plaintext the phone
/// parses) as hex, for byte-by-byte protocol validation. Host-runnable, no USB.
fn dump_sdr() -> Result<(), Box<dyn std::error::Error>> {
    use prost::Message as _;
    let bytes = discovery_configuration()?.0.encode_to_vec();
    let mut hex = String::new();
    for b in &bytes {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    std::println!("SDR {} bytes:\n{hex}", bytes.len());
    Ok(())
}

fn main() -> ExitCode {
    // One clock origin for the session log and the USB transport's log.
    #[cfg(target_os = "nto")]
    {
        aa_session::set_clock(aa_usb::clock_ms);
        if aa_usb::set_log_sink(aa_session::native_log_line).is_err() {
            eprintln!("USB diagnostic sink was already installed");
            return ExitCode::FAILURE;
        }
    }
    let args: Vec<String> = std::env::args().collect();
    #[cfg(target_os = "nto")]
    if matches!(
        args.get(1).map(String::as_str),
        Some("--project" | "--serve")
    ) {
        println!("mib1-aa {}", env!("CARGO_PKG_VERSION"));
        aa_usb::stop::install_handlers("mib1-aa");
    }
    #[cfg(target_os = "nto")]
    let _usb_registration = if instance::uses_usb(args.get(1).map_or("", String::as_str)) {
        match instance::Registration::acquire() {
            Ok(registration) => Some(registration),
            Err(error) => {
                eprintln!("USB process registration failed before attach: {error}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    match args.get(1).map(String::as_str).unwrap_or_default() {
        "--selftest" => report("selftest", selftest()),
        "--dump-sdr" => report("dump-sdr", dump_sdr()),
        #[cfg(target_os = "nto")]
        "--usb" => report("usb", run_usb(args.get(2).map(String::as_str))),
        #[cfg(target_os = "nto")]
        "--aoa" => report("aoa", run_aoa(args.get(2).map(String::as_str))),
        #[cfg(target_os = "nto")]
        "--project" => report("project", run_project(args.get(2).map(String::as_str))),
        #[cfg(target_os = "nto")]
        "--serve" => report("serve", run_serve(args.get(2).map(String::as_str))),
        #[cfg(target_os = "nto")]
        "--bridge" => {
            let listen = args.get(2).map_or("0.0.0.0:9999", String::as_str);
            report("bridge", run_bridge(listen, None))
        }
        "--hu-tcp" => {
            if let Some(addr) = args.get(2) {
                report("hu-tcp", run_hu_tcp(addr))
            } else {
                eprintln!("usage: mib1-aa --hu-tcp <connect-addr>");
                ExitCode::FAILURE
            }
        }
        "--phone" => {
            if let Some(addr) = args.get(2) {
                report("phone", run_phone(addr))
            } else {
                eprintln!("usage: mib1-aa --phone <connect-addr>");
                ExitCode::FAILURE
            }
        }
        "--policy" => {
            let dir = args.get(2).map_or("/tmp", String::as_str);
            let addr = args.get(3).map_or("01:23:45:67:89:AB", String::as_str);
            report("policy", run_policy(dir, addr))
        }
        _ => {
            println!("mib1-aa (Android Auto receiver for first-gen MIB)");
            println!(
                "usage: mib1-aa --selftest | --dump-sdr | --usb [mountpoint] | --aoa [mountpoint] | --project [mountpoint] | --serve [mountpoint] | --bridge [listen-addr] | --hu-tcp <addr> | --phone <addr> | --policy [dir] [bt-addr]"
            );
            ExitCode::SUCCESS
        }
    }
}

#[cfg(test)]
mod video_tests {
    use super::*;
    use std::cell::RefCell;
    use std::io::Write;
    use std::rc::Rc;

    #[derive(Default)]
    struct OutputState {
        shown: bool,
        hidden_frames: u32,
        shown_frames: u32,
    }
    struct Output(Rc<RefCell<OutputState>>);
    impl aa_video::FrameOutput for Output {
        fn frame(&mut self, frame: &aa_video::Yuv420Frame<'_>, _: Option<u64>) {
            assert_eq!((frame.width, frame.height), (800, 480));
            let mut state = self.0.borrow_mut();
            if state.shown {
                state.shown_frames += 1;
            } else {
                state.hidden_frames += 1;
            }
        }
        fn set_shown(&mut self, shown: bool) {
            self.0.borrow_mut().shown = shown;
        }
    }

    // Runs unchanged on the QNX bench, where the unit's Tegra decoder is
    // absent. The actual production selection must open FFmpeg and retain
    // the same output while the native HMI hides and shows the receiver.
    #[test]
    fn unavailable_unit_hardware_decodes_and_keeps_focus() {
        let mut hardware = unit_hardware_decoder();
        assert!(
            hardware().is_err(),
            "this case needs unavailable unit hardware"
        );
        assert!(decode_choice().unwrap() == DecodeChoice::Auto);
        let state = Rc::new(RefCell::new(OutputState::default()));
        let mut sink =
            decoding_sink(Output(Rc::clone(&state)), Some(unit_hardware_decoder())).unwrap();
        let sample = include_bytes!("../../aa-video-ffmpeg/tests/data/aa-800x480-40-frames.h264");
        let units = aa_video_ffmpeg::split_access_units(sample);
        sink.start(VIDEO_CHANNEL, 0, 0);
        sink.video_focus(false);
        for (n, unit) in units.iter().enumerate() {
            if n == units.len() / 2 {
                sink.video_focus(true);
            }
            sink.media(VIDEO_CHANNEL, Some(n as u64), unit);
        }
        let result = state.borrow();
        assert!(result.hidden_frames > 0 && result.shown_frames > 0);
        assert_eq!(result.hidden_frames + result.shown_frames, 40);
        assert!(result.shown);
        println!("PASS actual production fallback: 40 software frames, {} hidden, {} shown; output retained through return", result.hidden_frames, result.shown_frames);
    }

    #[test]
    fn failed_mhig_audio_open_keeps_every_video_frame() {
        let state = Rc::new(RefCell::new(OutputState::default()));
        let video = software_sink(Output(Rc::clone(&state))).unwrap();
        let mut sink = TeeSink(vec![Box::new(video)]);
        let config = aa_audio_mhig::AudioConfig {
            library: String::from("/nonexistent/mhig-audio-library.so"),
            media_channel: String::from("unavailable"),
            ..Default::default()
        };
        let audio = aa_audio_mhig::AudioSink::open(&config)
            .map(|output| Box::new(output) as Box<dyn MediaSink>)
            .map_err(Into::into);
        assert!(!append_mhig_audio(&mut sink.0, audio));
        let stream = include_bytes!("../../aa-video-ffmpeg/tests/data/aa-800x480-40-frames.h264");
        sink.start(VIDEO_CHANNEL, 0, 0);
        sink.video_focus(true);
        for (index, unit) in aa_video_ffmpeg::split_access_units(stream)
            .iter()
            .enumerate()
        {
            sink.media(VIDEO_CHANNEL, Some(index as u64), unit);
        }
        assert_eq!(state.borrow().shown_frames, 40);
        assert_eq!(state.borrow().hidden_frames, 0);
        println!("MHIG audio open failed; all 40 generated pictures reached the video output");
    }

    // The same output and selection used by AA_SCREEN, with the Pi's
    // existing displayinit adapter instead of the Tegra window library.
    // This proves EGL output, not the unit's display-context switching.
    #[test]
    #[ignore = "requires the native screen and unavailable unit decoder"]
    fn unavailable_unit_hardware_draws_software_video() {
        struct NativeOutput(Rc<RefCell<aa_display_mhig::Screen>>);
        impl aa_video::FrameOutput for NativeOutput {
            fn frame(&mut self, frame: &aa_video::Yuv420Frame<'_>, timestamp: Option<u64>) {
                self.0.borrow_mut().frame(frame, timestamp);
            }
        }
        assert!(unit_hardware_decoder()().is_err());
        assert!(decode_choice().unwrap() == DecodeChoice::Auto);
        let screen = Rc::new(RefCell::new(
            aa_display_mhig::Screen::open(64).expect("open actual native screen"),
        ));
        let mut sink = decoding_sink(
            NativeOutput(Rc::clone(&screen)),
            Some(unit_hardware_decoder()),
        )
        .unwrap();
        let sample = include_bytes!("../../aa-video-ffmpeg/tests/data/aa-800x480-40-frames.h264");
        sink.start(VIDEO_CHANNEL, 0, 0);
        sink.video_focus(true);
        for (n, unit) in aa_video_ffmpeg::split_access_units(sample)
            .iter()
            .enumerate()
        {
            sink.media(VIDEO_CHANNEL, Some(n as u64), unit);
        }
        assert_eq!(screen.borrow().frames(), 40);
        println!("SCREEN READY: production software fallback drew 40 frames to native EGL output");
        std::io::stdout().flush().unwrap();
        // The host takes a composited frame while the native window is alive.
        // The finite hold also ends if host observation is lost.
        thread::sleep(Duration::from_secs(12));
        sink.video_focus(false);
        drop(sink);
        drop(screen);
        println!("PASS production screen closed after native software playback");
    }
}
