# mib1-aa

Android Auto for the first-generation Audi/VW MIB High unit (MIB1, NVIDIA
Tegra 2, QNX 6.5.0).

This unit has no Android Auto from the factory. mib1-aa adds a receiver that
shows a phone on the screen of the unit through the USB data cable. It also
adds an **Android Auto** entry to the main menu.

This project is not complete. The phone picture operated on a head unit. Read
[Status](#status) before you install it.

## Status

"Head unit" is a VW MIB High unit with firmware `MHIG_EU_VW_K1550 MU0407`, part
`5G0035044B`. "Test bench" is a Raspberry Pi 2 with QNX 6.5. The bench has no
NVIDIA decoder and no MIB audio system.

| Function | Head unit | Test bench |
| --- | --- | --- |
| USB connection and phone picture | Operated (version 0.1.4, OnePlus BE2013) | Operated (Samsung SM-G991B) |
| NVIDIA H.264 decoder | Operated: 298 pictures from 300 video units | Not available |
| Software H.264 decoder | Not tested | Operated with a phone |
| Touch, keys and knob to the phone | Not tested. The unit sent these inputs to the extension | Operated with a phone |
| Android Auto entry in the main menu | Not tested | Operated in the MHIG menu software, without a phone |
| Sound | Did not start (version 0.1.4). The new audio path is not tested | Not available |
| Microphone | Not tested | Not tested |
| EV data and cluster arrows (off) | Not tested | Not tested |

This version has not run on a head unit or on the test bench. The table shows
the results of earlier versions. The build runs the automatic tests of each
version on a computer. There is no test on an emulator. Other firmware versions
are not tested.

## Install

You need an SD card, a computer with `bash`, and a shell on the unit.

The installation adds one block to the start script of the HMI. The block loads
the extension from the SD card. If the card or the extension file is absent,
the HMI waits for a maximum of 5 seconds and then starts as before.

1. Get `mib1-aa-mhig.zip` from the Releases page of this project. Extract it on
   the computer. It contains the folders `lsd-extender` and `bootstrap`.
2. Copy the `lsd-extender` folder from the ZIP to the top level of the SD card.
   The `bootstrap` folder stays on the computer.
3. Copy `/mnt/app/eso/hmi/lsd/lsd.sh` from the unit to the `bootstrap` folder on
   the computer. Name the copy `lsd.sh.original`. Keep it.
4. On the computer, run this command in the `bootstrap` folder. Read
   `lsd.sh.diff`. It must show only the added block.

   ```sh
   bash make-lsd-sh.sh lsd.sh.original lsd.sh.patched lsd.sh.diff
   ```

5. Copy `lsd.sh.patched` to the `lsd-extender` folder on the card. Insert the
   card in the slot that the unit shows as `/fs/sda0`.
6. In the shell on the unit, check the new script. Continue only if the last
   line is `all checks passed`.

   ```sh
   dir=/fs/sda0/lsd-extender
   lsd=/mnt/app/eso/hmi/lsd/lsd.sh
   sh "$dir/check-lsd-sh.sh" "$dir/lsd.sh.patched" "$lsd"
   ```

7. Make a backup on the unit and install the new script. If `lsd.sh.bu` is
   already there, stop and keep that backup.

   ```sh
   test ! -e "$lsd.bu" && test ! -L "$lsd.bu" &&
       mount -uw /mnt/app &&
       cp -p "$lsd" "$lsd.bu" &&
       cp "$dir/lsd.sh.patched" "$lsd" &&
       sh "$dir/check-lsd-sh.sh" "$lsd" "$lsd.bu"
   ```

8. If this check does not pass, do the steps in [Remove](#remove) before you
   restart the unit. If it passes, run these commands.

   ```sh
   sync
   mount -ur /mnt/app
   ```

9. Restart the unit. Connect the phone with the USB data cable. Select
   **Android Auto** in the main menu.

The receiver starts with the unit and waits for a phone. A session continues
until you disconnect the phone.

## Remove

Run these commands in the shell on the unit. Then restart the unit.

```sh
lsd=/mnt/app/eso/hmi/lsd/lsd.sh
test -s "$lsd.bu" &&
    mount -uw /mnt/app &&
    cp -p "$lsd.bu" "$lsd" &&
    sync &&
    mount -ur /mnt/app
```

If `lsd.sh.bu` is absent, copy your `lsd.sh.original` to the card. Use its path
in place of `"$lsd.bu"`.

Switch off the unit before you remove the card.

## Sound

Sound is experimental and off. Sound did not start in the head unit test. The
audio path is new since then. To try it, replace `unset AA_AUDIO` in
`vehicle.env` on the card with `export AA_AUDIO=mhig`. Set a low volume first.
If sound does not start, the picture continues without it.

## Problems and reports

The receiver writes to the system log. Run `sloginfo` in the shell on the unit
to read it. In a report, include the firmware version of the unit, the version
of the receiver, the phone model, the result and the log. Remove personal data
from the log first.

To find a problem, you can also start the receiver from the shell, without the
menu entry. Do this only if the start script does not have the block. In
`vehicle.env`, replace the `AA_UNIT`, `AA_HMI_FEED` and `AA_MENU_ENTRY` lines
with `unset AA_UNIT AA_HMI_FEED AA_MENU_ENTRY`. Then run:

```sh
sh /fs/sda0/lsd-extender/start-android-auto.sh
```

Press Ctrl+C to stop it.

## Optional functions

`unit/vehicle.env.example` in the source has the settings for EV data and
cluster arrows. `lsdextender.vehicle.enabled=true` and
`lsdextender.guidance.enabled=true` in `lsd-extender.conf` start the related
parts of the extension.

## Build

The workflows in `.forgejo` and `.github` build and test the project in the
`qnx650-compiler` image. `scripts/compiler-image.txt` names the image.

- `scripts/check-ci.sh` builds and tests the crates on the host.
- `scripts/build-ci-release.sh` builds FFmpeg, the receiver and the extension.
  It writes `build/release/mib1-aa-mhig.zip`.

The Tegra 2 has no NEON unit and no registers d16 to d31.
`scripts/check-tegra2-instructions.sh` refuses a receiver that uses them.

## Source

| Crate | Function |
| --- | --- |
| `mib1-aa` | The receiver program |
| `aa-frame`, `aa-transport`, `aa-control` | Frames, connection and control messages |
| `aa-proto` | Message types from the `open-android-auto` schema |
| `aa-tls` | The TLS 1.2 session. OpenSSL on the unit is too old for it |
| `aa-session` | The handshake and the phone session |
| `aa-usb` | The USB accessory connection |
| `aa-video`, `aa-video-omx`, `aa-video-ffmpeg` | Video: common parts, NVIDIA decoder, software decoder |
| `aa-display-mhig` | The screen of the unit |
| `aa-audio-mhig` | The audio output of the unit |
| `aa-services-mhig`, `eso-comm` | Keys, touch, display and audio services of the unit |

`deps` has the source of the shared crates and the extension. `docs` has the
design, the facts about the firmware and the protocol notes.
