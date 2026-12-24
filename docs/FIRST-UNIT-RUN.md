# First run on a first-generation MIB High unit

A phone completed the handshake and showed its picture through the USB port
and the NVIDIA decoder of an MHIG unit. This document has the results, the USB
facts and the start commands.

## Files

`scripts/build-ci-release.sh` makes the stripped `mib1-aa` program and
`mib1-aa.build-info`. The program must pass
`scripts/check-tegra2-instructions.sh`, because the Tegra 2 has no NEON unit
and no registers d16 to d31.
`unit/start-android-auto.sh` starts the receiver. Its header lists its effects.
Keep the program and the build-info file beside it, on a file system that
permits programs. `AA_ROOT` selects a different folder. The script does not
copy the program to RAM, change a mount or change the firmware. It refuses a
missing build-info file, a different target or a different checksum.

An optional `vehicle.env` in the same folder is shell code. Read it before you
use it. `unit/vehicle.env.example` lists the settings.

## Unit results

The unit has firmware MHIG_EU_VW_K1550, SW MU 0407, part 5G0035044B.

- Displayable 64 creates buffers and does its first swap.
- The Tegra shader compiler needs the stock C++ runtime in the global
  namespace. Without `LD_PRELOAD=/lib/libecpp-ne.so.4`, it reports unresolved
  C++ type-info symbols, and shader compilation fails with an empty log.
- OMX.Nvidia.h264.decode accepts the 800x480 configuration.
- `nvaudio_pcm_open("MPL1")` fails, because the channel has an owner. The
  firmware shows that the stock mixer opens it. See
  `crates/aa-audio-mhig/STOCK-MEDIA-INTERNALS.md` for the route that the
  receiver uses now. That route has not run on a unit.
- An exclusive USB attach to the phone fails with EBUSY (16). The next section
  has the solution.

The picture run used receiver 0.1.4+2, a OnePlus BE2013, displayable 64,
automatic decoder selection, the C++ preload and no sound. NVIDIA OMX decoded
298 pictures from 300 video units with zero errors. The 45-second run sent
BYEBYE, closed the USB pipes and removed window 64.

On the same unit, the startup block passed `check-lsd-sh.sh`. After a restart,
the extension JAR loaded from sda0 and logged keys, encoder and touch. The
picture run did not use the extension feed. A run with `AA_UNIT=1` and no feed
stopped at the key-panel lookup. For the menu entry, set
`AA_HMI_FEED=127.0.0.1:5310` with `AA_UNIT=1` and `AA_MENU_ENTRY=1`.

The software decoder, sound, touch to the phone, the menu entry and the return
to the unit's own menus have not run on a unit.

## USB controller and ownership

`/bin/usb` shows the OnePlus BE2013 phone (05c6:f000) on
/dev/io-usb/io-usb, controller 0, address 3. Its configuration 1 has MTP
on interface 0 (ff/ff/00) and mass storage on interface 1 (08/06/50).
Address 2 is the internal SMSC 0424:4040 card reader. A second endpoint,
/dev/io-usb/io-usb1, exists. Its devices were not listed.

[QNX usbd_attach](https://www.qnx.com/developers/docs/6.5.0SP1/ddk_en/usb/usbd_attach.html)
defines EBUSY as a conflict between shared and exclusive use. A shared
connection can still send synchronous control requests through EP0.

### Solution: shared EP0, then exclusive accessory

When an exclusive attach returns EBUSY, the receiver opens a second connection
without callbacks to the same device. It reads the cached descriptor and skips
the internal hub and card reader. It sends the accessory requests GET_PROTOCOL,
SEND_STRING and START through EP0. It does not open bulk pipes through this
connection, and it does not change the configuration or the interface. The
phone then disconnects and comes back as an accessory. The receiver attaches to
the accessory exclusively and opens the bulk pair.

The driver that owned the interface stays attached until the phone disconnects.
The receiver stops no media process, enumerator or USB controller.

In `libusbdi`, `usbd_io` at 0x8738 examines the connection at 0x8754-0x8784 and
refuses other endpoints. EP0 continues to the synchronous path at
0x8838-0x8870.

Bench results on QNX 6.5:

- With a network interface that has a driver, the exclusive attach returns
  EBUSY. The shared attach and EP0 GET_STATUS succeed, and the driver continues.
- With a Samsung phone that a different client holds, receiver 0.1.4+2 gets
  EBUSY, switches the phone through shared EP0, attaches to the accessory
  18d1:2d00, completes TLS 1.2 and service discovery, and receives video.

### Other routes

These routes are not in use. The EP0 solution does not need them.

**Exclude the phone in the firmware configuration.** /etc/enum-usb.conf accepts
an `Ignore` clause with a vendor and product number.
[QNX documents this clause](https://www.qnx.com/developers/docs/6.5.0SP1/neutrino/utilities/e/enum-usb.html#Ignore)
for a device that a different driver claims. `unit/usb-phone-ignore.conf` is an
example for 05c6:f000 and the accessory identities 18d1:2d00 and 18d1:2d01. It
has not run on a unit. In `enum-usb`, `uenum_insertion` at 0x1020c0 calls
`parse_cfg_file`. Its `Ignore` check at 0x1020dc-0x102110 returns before
`usbd_attach` at 0x10212c. A change does not stop a driver that already runs.

**Stop only the client of this phone.** The MTP rule of the firmware starts one
`drvrlimit`/`io-fs-media` command for each device, with the bus, device and
interface numbers. `drvrlimit` sends the termination to its child and cleans
its semaphores. The receiver does not stop a process.

**Prevent the driver start with an enum-devices rule.** A rule
`device(usb, ven=05c6, dev=f000)` can have priority over the general MTP rule.
The `Ignore` clause is more direct, because it also prevents the attach of the
enumerator.

## Check and start

This command changes nothing. It examines the syntax of the configuration and
the program, build-info and USB paths. It does not start the receiver:

    sh start-android-auto.sh --check --project /dev/io-usb/io-usb

This command switches the phone to accessory mode and runs one session until
the phone disconnects:

    sh start-android-auto.sh --project /dev/io-usb/io-usb

This command keeps the receiver on for later phone connections. It is the
default:

    sh start-android-auto.sh --serve /dev/io-usb/io-usb

The receiver runs in the foreground. It registers a QNX name before it uses
USB, so a second receiver stops before it attaches. The receiver writes to the
system log and makes no log file. Read the log with `sloginfo`.

## Menu entry settings

The `vehicle.env` in the ZIP has the settings for the menu entry.
`AA_MENU_ENTRY=1` also needs `AA_UNIT=1`, `AA_HMI_FEED` with the port of the
extension, and `AA_SCREEN` with the number of the receiver window. The receiver
refuses `AA_MENU_ENTRY=1` without the other settings. The extension needs
`lsdextender.androidauto.entry.enabled=true` and a logo file.

`AA_VIDEO_DECODE=auto` uses the hardware decoder first and the software decoder
if the hardware decoder fails. `AA_VIDEO_DECODE=software` uses only the software
decoder.
