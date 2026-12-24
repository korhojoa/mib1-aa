# Architecture

## Shape

mib1-aa is a Rust process on the MMX1 (Tegra 2) side of the unit. It holds an
Android Auto session with a phone over USB and uses the hardware of the unit:

    phone --USB(AOA)--> mib1-aa receiver --+--> video: H.264 -> Tegra decoder (libnvomx / AVP) -> screen
                                           +--> audio: PCM -> stock mixer (media), libnvaudio (guidance)
                                           +--> input: touch / keys / knob -> Android Auto input channel
                                           +--> eso: display contexts, audio route

The receiver core (transport, TLS, control protocol, channels) does not depend
on the unit. Only the video, audio, input and HMI parts are for the
first-generation unit.

## Protocol source

The receiver uses `open-android-auto` and not the vendor library
`libautoreceiver`. The project is open, and each field has a confidence level
and recordings from real head units. The vendor library has a closed C++ ABI and
exists only for MIB2.

## Parts from other projects

- Protocol: `open-android-auto` (message schema, channel documents and
  recordings).
- Control-channel reference: the Google Desktop Head Unit and `aasdk`.
- QNX bindings: `Raspberry-QNX` (USB, system log and messages).
- Compiler: the `qnx650-compiler` image, target `armv7-unknown-nto-qnx650`
  with the soft-float calling ABI. `scripts/check-tegra2-instructions.sh`
  refuses NEON instructions and registers d16 to d31.
- EV model data: gal-extender `crates/aa-wire-patch`. The model is for one
  vehicle and is supplied separately.
- Extension JAR in the HMI: `lsd-extender`, `units/mhig`.

## Stages

1. Transport and control: USB accessory mode, frames, TLS 1.2, version and
   service discovery. The TLS library is part of the receiver, because OpenSSL
   on the unit (1.0.0e / 0.9.8m) is older than TLS 1.2.
2. Video: H.264 to the Tegra decoder and to the screen.
3. Audio: media and guidance output, microphone input.
4. Input: touch, keys and knob.
5. HMI: menu entry, display contexts and source changes.

Stages 1 and 2 operated on a head unit. The README has the test status of each
function.
