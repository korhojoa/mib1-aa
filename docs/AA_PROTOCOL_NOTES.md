# Android Auto protocol notes (mib1-aa)

Findings from bringing up the receiver against a real phone (Samsung Galaxy
S21, SM-G991B, Android Auto 16.x) on a Raspberry Pi 2 (QNX 6.5,
real io-usb). Confidence tags: [V] verified on the wire in a bench run,
[I] inferred, [REF] from another repo.

[V] The phone projects to mib1-aa. Version, TLS, auth,
service discovery, all seven channel opens, AV setup on video and both audio
sinks, video start, video focus, a continuous 800x480 H.264 stream, and touch
input all work natively on QNX with mib1-aa's own TLS and USB transport.
The home screen capture lasted 45 seconds and contains 657 units. The
24-second capture shows two scripted taps: the launcher opens, then
YouTube Music. Both decode with a stock ffmpeg. The 40-second capture has a tap,
swipe, flick, pinch, long press and keys. Audio: the guidance sink has carried
data (the assistant's start tone, 10 units of 4096 bytes, 48 kHz mono);
the media sink has not (nothing was played). In that captured run the microphone open request
was answered but no microphone data was sent. The microphone code has host
tests only.

## Frame header: the message-type bit (the cause of the long stall)

Byte 1 of a frame: bits 0-1 frame type (FIRST 1, LAST 2, both = whole message),
bit 2 message type, bit 3 encrypted.

- [V] On channel 0 every message goes out with bit 2 CLEAR. With it set the
  phone ignores the version request.
- [V] On a service channel bit 2 selects the id space. The phone sends
  `ChannelOpenRequest` (0x0007) with bit 2 SET (flag byte 0x0f), and the head
  unit must answer `ChannelOpenResponse` (0x0008) on the same channel with bit
  2 SET. The service's own messages (0x8000 and up, media) use bit 2 clear
  (0x0b).
- [REF] aasdk builds the response with `MessageType::CONTROL` in every service
  channel class (`dhu/aasdk/src/Channel/*/*ServiceChannel.cpp`).
- [V] What a wrong bit looks like: mib1-aa sent the response with bit 2 clear.
  The phone completed everything up to and including its seven channel opens,
  asked for audio focus, answered pings for as long as the session ran, and
  never sent `AVChannelSetupRequest` (0x8000). No error is shown on either
  side. With the bit set, setup requests follow within 5 ms.
- A decode through aa-proxy-rs CANNOT show this: its log prints message ids
  and bodies, not the flag byte. A comparison of two head units through its
  log is blind to frame flags. Compare raw frames when a peer behaves
  differently with "identical" messages.

## Encryption is per frame, in wire order

- [V] After the TLS handshake each FRAME payload is its own TLS record (or
  records). A message larger than one frame is fragmented first and each
  fragment encrypted separately. The FIRST frame's 4-byte total is the
  PLAINTEXT message length. [REF] aasdk does the same.
- Frames of different channels interleave (a ping answer between the
  fragments of a video frame). The TLS record sequence follows the wire, so
  decrypt each frame as it arrives, then reassemble per channel. Reassembling
  ciphertext first and decrypting whole messages fails record authentication
  as soon as two channels interleave.
- rustls takes in about one record per `read_tls`/`process_new_packets` pass
  and stops reading while plaintext is undelivered; `TlsSession::decrypt`
  loops until its input is consumed.

## Protocol version

- [V] The head unit chooses the version: `VERSION_REQUEST (0x0001)` carries
  `major, minor` as big-endian u16. mib1-aa requests 1.7 and the phone answers
  `major=1 minor=7 status=0`. Status is `STATUS_SUCCESS=0`,
  `STATUS_NO_COMPATIBLE_VERSION=0xFFFF`.
- [V] Right after a USB re-enumeration the phone can send its
  VERSION_RESPONSE twice. The handshake skips a duplicate.
- [REF] The vendor MIB2 head unit requests 1.2 by default and 1.6 for
  navigation (gal-extender/AA_NAV_VERSION.md). Untested here.

## Opening handshake (verified end to end)

All on channel 0:
1. Head unit -> `VERSION_REQUEST`; phone -> `VERSION_RESPONSE`.
2. TLS 1.2 handshake inside `SSL_HANDSHAKE (0x0003)` messages. The head unit
   is the TLS client. Two rounds. Negotiated: TLSv1.2,
   TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256.
3. Head unit -> `AUTH_COMPLETE (0x0004)`, body `AuthCompleteIndication` with
   `status = 0`. An empty body is dropped by the phone.
4. Phone -> `SERVICE_DISCOVERY_REQUEST (0x0005)`; head unit ->
   `SERVICE_DISCOVERY_RESPONSE (0x0006)`. From here on everything is
   encrypted.

Message ids are two bytes, big-endian, at the front of the plaintext payload,
and are scoped to the channel (0x8001 is AV start on a media channel and the
sensor start request on the sensor channel).

## After service discovery (verified sequence, times from one bench run)

    +0 ms    head unit sends the service-discovery response
    +57 ms   phone: AudioFocusRequest(RELEASE) on ch 0   -> answer state LOSS
    +60 ms   phone: ChannelOpenRequest on ch 1..7        -> ChannelOpenResponse
    +62 ms   phone: SensorStartRequest (ch 1)            -> OK + driving status
    +64 ms   phone: AVChannelSetupRequest ch 2, 4, 5     -> setup response,
                                                            video focus on ch 2
    +65 ms   phone: InputBindingRequest (ch 3)           -> OK
    +68 ms   phone: AVChannelStartIndication (ch 2)
    +170 ms  phone: VideoFocusRequest (ch 2)             -> PROJECTED
    +260 ms  phone: first media (28 bytes: SPS + PPS, no timestamp, id 0x0001)
    then     media with timestamp (id 0x0000): 8 bytes big-endian, then one
             H.264 access unit in Annex B form. Each unit is acknowledged
             with AVMediaAckIndication carrying that channel's session id.

- The head unit pings at 1 Hz (`PING_REQUEST 0x000b`); the phone answers.
- [V] Video: H.264 Baseline, level 3.1, 800x480, one reference frame, no B
  frames (ffprobe on the capture). About 130 KiB/s on the animated home
  screen.
- [V] Touch: `InputEventIndication` (0x8001 on the input channel) with a
  `touch_event` of one `touch_location` and action PRESS (0) then RELEASE (1),
  coordinates in the advertised 800x480 touchscreen. The phone reacts within
  the next frames.

## The service-discovery response

mib1-aa sends the response of Google's Desktop Head Unit r02.1, field for
field (captured through aa-proxy-rs; full dump in
`docs/dhu-gold-sdr.txt`): sensor (location, night, driving status), one video
sink (H.264 BP, 800x480, MAIN display, `ui_config` present), touchscreen input
with 13 key codes, guidance and media audio sinks, a vendor-extension service,
and a 16 kHz mono microphone source, under the Desktop Head Unit identity.

- [V] This response projects.
- NOT established: which of its fields the phone needs. During the stall
  every field was a suspect and several were "found" to be the cause
  (`ui_config`, key codes, the identity strings, the missing ping). None of
  those conclusions was tested with the frame bit correct, so none stands.
  Before changing the response (own identity, other resolution, fewer
  services), change one thing per run and check that the phone still projects.

## USB / AOA

- [V] Switch: `GET_PROTOCOL` (51), six `SEND_STRING` (52) with manufacturer
  "Android", model and description "Android Auto", version "1.0", empty URI
  and serial, then `START` (53). The S21 leaves 04e8:6860 and returns as
  18d1:2d00 about 1.7 s later.
- [V] A phone keeps the 18d1:2d00 identity after its Android Auto session
  ends (after BYEBYE, or after the head-unit process dies). Its app no longer
  reads the pipe: the first bulk OUT times out (URB status 0x06000000).
  - Sending the AOA start again does nothing: the request is accepted and
    the phone does not re-enumerate.
  - Re-issuing SET_CONFIGURATION(1) makes Android leave accessory mode: the
    device is removed and returns as 04e8:6860 0.3 to 1.5 s after the
    removal, where the normal switch works. `UsbAoaStream::open_phone` does
    this for an accessory it finds before it has started one itself.
  - [V] The time from the re-issue to the removal is not constant (12
    re-issues): 0.05 to 4.3 s in the 9 cases where the earlier
    session had been closed with BYEBYE; 9.7 s and 19.9 s when the earlier
    receiver was killed in
    mid-session; and once no removal within 90 s, after a session whose first
    write the phone had not taken. The open therefore bounds the wait for the
    re-enumeration (30 s, `REENUMERATION_BOUND`) and fails when it passes;
    `--serve` then connects to io-usb again and starts over.
  - [I] Mechanism: the phone leaves accessory mode only when its Android
    Auto has let go of the accessory, which takes longer while it still
    believes in a session. Consistent with the numbers above, not read from
    this phone's firmware.
- [V] The first bulk OUT to a new accessory can run into its own time bound:
  seen once, on the S21 after about an hour without a session, the write URB
  ended with status 0x06000000 (completed with error + timeout) after its
  500 ms. [I] The phone's Android Auto had not opened the pipe yet. The first
  write used to treat that status as fatal; it now tries again until the
  phone takes the write or 30 s have passed, as it already did for
  DEV_NOANSWER. The retry has not been seen to succeed yet: the condition
  needs a phone that has been idle, and did not occur again in the 9 runs
  that followed.
- [V] Waiting for a phone does not poll: `Host::next_events` (qnx-usbdi)
  blocks on a condition variable that io-usb's insertion and removal
  callbacks signal. `UsbAoaStream::wait_for_phone` has no bound;
  `open_phone` is the same wait with one.
- [V] `BulkIn::read` (qnx-usbdi) returns one completed transfer per call and
  drops what does not fit the caller's buffer. `UsbAoaStream` therefore reads
  each transfer into a slot-sized buffer of its own and serves callers from
  it. Before that, every transfer above the framed reader's 8 KiB chunk lost
  its tail, which showed up as a TLS authentication failure at the first
  video frame over 8 KiB.
- `mib1-aa --hubcycle` does not work on the bench: the hub is owned by
  io-usb and `usbd_attach` returns EBUSY ("hub not found"). It is not needed
  any more.

## Input (verified against the phone on the bench)

- [V] The head unit reports raw pointer activity and the phone recognises
  gestures: a swipe, flick or pinch is a PRESS, a series of DRAG reports
  (every active pointer in each report) and a RELEASE; a second finger is
  POINTER_DOWN/POINTER_UP with `action_index` naming it. Maps pans and zooms
  with exactly that (`aa-session/src/input.rs`, `TouchTracker` and `Gesture`).
- [V] Keys are `button_event` entries, down then up: HOME (3) returns to the
  dashboard, SEARCH (84) opens the assistant, DPAD keys (19 to 23) move and
  activate the focus. A rotary step is a `relative_input_event` with scan code
  65536 and a signed delta; it moves the focus ring.
- [V] DPAD and rotary events were acted on by this phone even in a run whose
  advertised key list did not contain 19 to 23 or 65536, so the list is not
  what enables them here. The list now contains them.
- [V] The loop sends an input event within 1 ms of it being queued (the bench
  clock's resolution): the queue's sender ends the bulk IN wait through the
  transport's waker, and the 1 Hz ping is driven by a timer through the same
  waker. Pings leave at exactly 1.000 s spacing.

## Leaving and returning (verified sequence)

    user taps "Exit" in Android Auto's launcher
    +250 ms  phone: VideoFocusRequest mode 2 (NATIVE) on the video channel
                                     -> VideoFocusIndication mode 2, unrequested false
    +730 ms  phone: AVChannelStopIndication on the video channel; no more video.
             The session, pings and audio channels stay up.
    head unit wants the projection back (the user selected it on the unit):
             head unit: VideoFocusIndication mode 1 (PROJECTED), unrequested true
    +4 ms    phone: AVChannelStartIndication with the NEXT session id (1), then
             video again, starting with the codec configuration.

- [V] Media acknowledgements carry the channel's current session id, which
  changes at each start.
- In the receiver this is `MediaSink::video_focus(false / true)` (the unit
  side hides or shows its window) and `InputEvent::ShowProjection` pushed
  into the input queue (script form `show`).

The head unit can also take the screen back itself, with the phone still
connected (the user pressed one of the unit's own mode keys):

    head unit: VideoFocusIndication mode 2 (NATIVE), unrequested true
    +450 ms  phone: AVChannelStopIndication on the video channel; no more video.
             The session, pings and audio channels stay up.
    later    head unit: VideoFocusIndication mode 1 (PROJECTED), unrequested true
             -> video again, as above.

- [V] on the bench, five times over three runs: the video
  stopped after each hide and its units counted on after each show. A tap
  sent after the return went out on the input channel; its effect on the
  picture was not looked at.
- In the receiver: `InputEvent::HideProjection` (script form `hide`). The
  session sends each of the two only when it changes the state, and passes
  touch and key input to the phone only while the phone has the screen.
- On the unit the sources are: a mode key of the unit (`InputMapping::
  leave_keys`: media, phone, navigation, traffic, car, setup, radio, menu;
  the HMI gets the key too and changes its view) for hide, and the `menu:`
  line of the HMI's feed (the Android Auto entry) for show.

## Restarting the video stream (verified sequence)

The same two messages, sent without the unit's window being hidden, make the
phone send the stream again from a key frame. The receiver uses this when it
changes decoder in the middle of a stream (hardware to software):

    head unit: VideoFocusIndication mode 2 (NATIVE), unrequested true
    +520 ms  phone: AVChannelStopIndication on the video channel
             head unit: VideoFocusIndication mode 1 (PROJECTED), unrequested true
    +8 ms    phone: AVChannelStartIndication with the next session id, then the
             codec configuration and a key frame.

- [V] on the bench with the real phone (`AA_DECODE=1
  AA_HW_DECODE_FAIL=200`): the stand-in hardware decoder was given up after
  200 units, the software decoder took the restarted stream and showed 298
  pictures of the next 300 units; the one error is the unit that arrived
  between the switch and the stop. The picture is missing for about 0.5 s.
- In the receiver: `MediaSink::take_stream_restart_request`, asked by the
  session after every video unit; PROJECTED is sent when the stop arrives,
  not on a timer.

## Navigation focus

    phone: NavigationFocusRequest type 2 (PROJECTED) on ch 0, id 0x000d
                                    -> NavigationFocusResponse type 2, id 0x000e

- [V] The S21 sent it 23 s and 35 s into two sessions without anything
  being started by hand. The receiver grants what is asked.
- In the one run with the answer, the guidance audio channel (4) delivered
  its first unit 1.6 s after it. Whether the answer is what allowed that was
  not tested (one run, no control).
- The unit's own navigation is not told anything; a route guided by both at
  once is possible.

## Assistant, audio focus, microphone (verified sequence)

    key SEARCH down/up
    +200 ms  phone: VoiceSessionRequest type 1 (ch 0, id 0x0011)
             phone: AudioFocusRequest type 2 (GAIN_TRANSIENT)  -> state 2
    +250 ms  phone: AVInputOpenRequest open=true (mic ch, id 0x8005)
                                                     -> AVInputOpenResponse 0x8006
    +380 ms  phone: AVChannelStartIndication on the guidance sink, config 1
             (the second advertised configuration: 48 kHz mono), then PCM in
             4096-byte units, then AVChannelStopIndication
    on leaving: AVInputOpenRequest open=false, AudioFocusRequest RELEASE
             -> LOSS, VoiceSessionRequest type 2
