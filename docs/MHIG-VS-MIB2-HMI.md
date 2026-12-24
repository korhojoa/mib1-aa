# The MHIG HMI compared with the MIB2 HMI

Question: does the first-gen MIB High unit run a similar `lsd.jxe` to the
second-generation unit, so that the Java-in-HMI approach used there
(`lsd-extender`) carries over? Sources: the MHIG
decompile described in `MHIG-MIRRORLINK-HMI.md` section 0, the MIB2
decompile, the extracted `MHIG_EU_VW_K1550_MU0407` images, and the MIB2 unit
snapshot.
[V] = read or counted directly, [I] = inference.

## Same launcher, same VM, same loading

- [V] Both start the HMI from `/mnt/app/eso/hmi/lsd/lsd.sh` with the same launch sequence. Both run J9 in the background at priority 12,
  with the VM options, boot class path and HMI JXE. `JAVA_HOME` is `/ifs/jre`. MHIG `lsd.sh` lines 103 to 357; MIB2 `lsd.sh` lines 441 to 453.
- [V] The boot class path line has the same shape on both:
  `-Xbootclasspath/a` appends `/ifs/lsd.jxe`, `/ifs/jre/lib/charconv.zip`,
  the extensions from `FIXBOOTCLASSPATH_EXT` and `ONLINE_BCP`, and
  `lsd/jars/GEM.jar` from `BASE_DIR`, in that order. MIB2 appends two more JARs.
- [V] The same J9 runtime generation: `/ifs/jre/bin` holds `j9` and
  `libj9vm23.so`, `libj9gc23.so`, `libj9bcv23.so`, `libj9dyn23.so` ... on
  both (the same thirteen `*23.so` names in the first listing of each).
- [V] On the MIB2 unit a jar is put IN FRONT of `lsd.jxe` with a second
  option on the same command line, `-Xbootclasspath/p:<jar>`, added in
  `lsd.sh` (the snapshot's live `lsd.sh` line 452 does it for
  `NavActiveIgnore.jar`; `lsd-extender`'s loader block does it for its
  bundle). Classes in that jar replace the classes of the same name in
  `lsd.jxe`. That is in daily use on the vehicle.
- [I] The same edit in the MHIG `lsd.sh` loads a jar the same way: same
  launcher line, same VM. `lsd.sh` is on `/mnt/app`, which is mounted
  read-only (`MHIG-SINK-PATHS.md` section 1), so it is a remount and one
  edited line, as on MIB2. Not tried on a unit. This replaces the weaker
  statement in `MHIG-MIRRORLINK-HMI.md` section 9 A ("a jar appended there
  cannot replace a class"): prepending is the mechanism, appending is not.

## The code: the same family, an older generation

Class files by path (`find . -name '*.java' | sort`, `comm -12`, `LC_ALL=C`):

    all classes        MHIG 15280   MIB2 26546   same path in both 9624
    de/vw/mib          MHIG  5663   MIB2 12134   common 3131
    de/esolutions/fw   MHIG  2352   MIB2  3652   common 2118
    org/dsi/ifc        MHIG   840   MIB2  1259   common  799
    de/eso             MHIG   600   MIB2  1119   common  486
    generated/de       MHIG  4030   MIB2  3801   common 1468

- [V] 63 % of the MHIG's classes exist under the same name on MIB2; for the
  middleware (`de/esolutions/fw`) and the DSI interfaces (`org/dsi/ifc`) it
  is 90 % and 95 %. A same name does not mean the same content; contents
  were not compared.
- [V] Present on MIB2 and absent on the MHIG: `de/vw/mib/input/` (16
  classes; the touch input layer), `de/vw/mib/asl/internal/androidauto/`
  (37), `carplay/` (42), `smartphoneintegration/` (34),
  `de/vw/mib/asl/framework/api/dsiproxy/DSIProxy*`.
- [V] Present on both: `de/vw/mib/asl/internal/mirrorlink/` (42 and 47
  classes), `AslTargetSystemKeyPanelHandling`, `SystemKeyUtil`,
  `org/dsi/ifc/keypanel/DSIKeyPanelListener`, `de/vw/mib/event/`,
  `de/vw/mib/genericevents/`.

## What that means for lsd-extender

`lsd-extender` does not run on the MHIG as it is. HMI classes its features
import, checked against the MHIG class list:

    core     24 imported HMI classes, 14 absent on the MHIG
             (DSIProxy / DSIProxyFactory / DSIServiceStateListener, the media
             source services, the smartphoneintegration classes)
    keys      3 imported, 1 absent (smartphoneintegration HsmTarget)
    touch     3 imported, 3 absent (the whole de.vw.mib.input layer; the
             feature works by replacing its TouchInputDeviceHandler)
    dsispy    9 imported, 4 absent

The approach carries over; the code has to be written against the MHIG's
own classes.

## Touch on the MHIG, inside the HMI

- [V] The HMI's key-panel listener on the MHIG is
  `de.vw.mib.asl.internal.system.AslTargetSystemKeyPanelHandling`, and its
  touch entry is `updateGesture` (decompile line 667). It takes eight
  integers: `i`, `j`, `k`, `l`, `i1`, `j1`, `k1`, and `l1`.
  It passes the first seven to `processTouchEvent` only when `l1` is 1.
  `updateGesture2` has an empty body.
- [I] So one replaced class, loaded by a prepended jar, can do on the MHIG
  what the touch feature does on MIB2: hand every gesture to the native
  receiver (over a loopback socket, as the MIB2 feed on port 5310 does) and
  not pass it to `processTouchEvent` while the projection is on the screen
  (the "touch grab"). On MIB2 the grab was needed because the HMI kept
  reacting to touches under a native window; nothing native can stop that.
  The same class sees `updateKey` and `updateEncoder`, so the hard keys and
  the knob can be held back and forwarded the same way.
- [I] The same jar is where the main-menu MirrorLink entry can be given an
  effect (`MHIG-MIRRORLINK-HMI.md`: the entry is listed only in a test mode
  and its press runs an empty transition) and where the display context can
  be switched by the HMI itself, which avoids the HMI switching it back.

## Consequence for the design

A native receiver alone (touch through its own key-panel client,
`aa-services-mhig`) cannot keep the HMI from reacting to the same touches,
and cannot make the menu entry work. A small Java part inside the HMI can do
both, and the mechanism to load it is the one already used on the MIB2 car.
The native key-panel client stays useful as the path that needs no HMI
change, for a first test and as a fallback.
