# First-gen MIB internals (verified)

Facts established by inspecting the `MHIG_EU_VW_K1550 MU0407` update
(`MHIG_EU_VW_K1550_MU0407`, extracted images under
`MHIG_EU_VW_K1550_MU0407-ifs`). Each line is read from the firmware
unless marked otherwise. Confidence is stated where it is not a direct read.

## Identity

- Release `MHIG_EU_VW_K1550`, MU version `0407`, vendor HARMAN (HAD), region
  Europe, image label `SOP4_VW_EU_048PROD`. Manifest dated 2016-07-05.
- Supported trains: `MHIG_EU_VW_*` (P0050 through K1550).
- Part number `5G0035044B` is in the update's own part list
  (`MuTnrRef/.../tnrref.csv` maps `5G0035044` to `5G0035044B`), so this release
  covers that unit.
- This is the first MIB High generation (`Product = mmx`, `Framework = 5.7.4
  MIB1MAIN`), distinct from MIB2 (`mmx2`), which is what `gal-extender` targets.

## Processors and OS

- MMX1 (graphics, media, navigation, HMI): NVIDIA Tegra 2, AP20 family.
  Boot carries `io-init-nvidia-tegra2-mmx`, `display-init-nvidia-tegra2-mmx`,
  `devc-ser8250-tegra2`; startup built from `boards/nvidia-tegra2`; codec
  firmware built for target `nvap20`. Kernel: `procnto-smp-instr`, QNX 6.5.0,
  build stamp 2013/06/21.
- RCC (radio, vehicle buses, audio DSP): TI Jacinto 5. Image carries
  `startup-jacinto5`, `i2c-jacinto5.so`, `dev-spi-dra6xx`. Kernel:
  `procnto-j5-instr`, QNX 6.5.0, build stamp 2011/11/22.
- The exact Tegra SKU is not in the firmware; `devg-nvsku` reads it from the
  chip at runtime.

## Hardware video decode (the receiver's video sink target)

Tegra 2 decodes on its AVP coprocessor, one firmware file per codec under
`MMX1/app .../avp`. Shipped firmware:

- Video decode: H.264, MPEG-4, VC-1.
- Image: JPEG decode, JPEG encode.
- Audio decode: AAC, ADTS, MP3, MP2, WMA.

The H.264 firmware (`nvmm_h264dec.axf`) is built with CABAC, CAVLC and the 8x8
transform (Main and High profile tools). It rejects interlaced streams that use
CAVLC or weighted prediction. No resolution or level limit string was found in
the binaries. NVIDIA's published Tegra-2 figure is 1080p H.264 (from general
knowledge, not read from this firmware).

OMX exposure: `libnvomx.so` registers `OMX.Nvidia.h264.decode` (and h264ext,
mp4, vc1, mpeg2v, etc.), consumed by `io-media-nvidia` and `libnmsdk.so`.

The user has confirmed H.264 video plays on this unit, so the decode-plus-display
path works in practice.

## Middleware present (so the receiver talks to real services, not emulations)

The e.solutions / DSI framework is present on first-gen MIB: `libcomm`,
`libosal`, `libiplcommon`, `libutil`, `libdsicommon`, `libservmngt`,
`libdisplayinit`, plus the services `persistenceTNG_mibhigh`,
`connectionmanager`, `systemservices`, and `eso/bin/broker`. OpenSSL
(`libssl.so.2`, `libcrypto.so.2`), USB (`io-usb`, `libusbdi.so.2`),
`libnvaudio`, the C++ runtime (`libecpp-ne.so.4`) and `libc.so.3` are all
present. This is the opposite of the Pi, which has none of the eso middleware.

## The vendor AA engine (for reference only, not used here)

MIB2's receiver is the vendor `gal` binary plus `libautoreceiver.so` and
`libprotobuf-lite.so`. Those two libraries are MIB2-only (not in this firmware),
armv7 / VFPv3-D16, and their only `DT_NEEDED` are `libecpp-ne.so.4` and
`libc.so.3`. `libautoreceiver` imports protobuf and OpenSSL symbols from the
global namespace (not via its NEEDED) and references no eso or NVIDIA symbol.
mib1-aa does not use these; it builds the receiver on `open-android-auto`.

## OpenSSL on the unit: too old for Android Auto's TLS (a hard constraint)

Read from the extracted firmware:

- `mmx1-eifs/lib/libcrypto.so.2` and `libssl.so.2`: OpenSSL 1.0.0e, 6 Sep 2011.
- `mmx1-app/armle/usr/lib/libcrypto.so.1` and `libssl.so.1`: OpenSSL 0.9.8m,
  25 Feb 2010.

TLS 1.2 was first added to OpenSSL in 1.0.1 (March 2012). Both versions on the
unit predate that: 1.0.0e tops out at TLS 1.0, and 0.9.8m is older still.
Android Auto requires a TLS 1.2 session (open-android-auto
`docs/channels/architecture.md`). So the unit's bundled OpenSSL cannot perform
the AA handshake, and linking it from aa-tls is not an option.

Consequence: aa-tls carries its own statically linked TLS 1.2 implementation,
independent of the unit's libraries. The current crates/aa-tls/Cargo.toml and
implementation use rustls with the local RustCrypto adapter in
`crates/aa-tls/PROVIDER.md`, not the openssl crate or
the firmware's old OpenSSL. This stack completed a phone session on the unit
(FIRST-UNIT-RUN.md).

This also means a straight transplant of the MIB2 `gal` binary would hit the
same wall: `gal` dynamically needs `libssl.so.2`, which on first-gen is 1.0.0e.

Caveat: these versions are from the `MHIG_EU_VW_K1550 MU0407` reference image.
The actual unit may run a different firmware train; confirm its
`libcrypto.so` version banner before committing to an approach.
