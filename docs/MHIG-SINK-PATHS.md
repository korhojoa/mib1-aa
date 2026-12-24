# MHIG sink paths (display, decode, audio, input, USB, boot, debug)

Source: `MHIG_EU_VW_K1550_MU0407-ifs/` (extracted images) and
`MHIG_EU_VW_K1550_MU0407/` (raw update). Tools: `strings`, `readelf`,
`grep -a`, `file`, and disassembly for the audio and display libraries.

Tags: [V] read directly from the named file. [I] inference, reasoning given.
Paths are relative to the `-ifs` directory unless they start with `RAW/`
(= the raw update directory).

Method note that matters for every script citation below: the MMX1 system
flash image `RAW/MMX1/efs-sys/40/default/efs-system.img` (2 MB, magic
`QSSL_F3S`, mount name `/mnt/system`) is NOT extracted to a tree. It is
uncompressed, so its files were read with `strings -n 4`. `strings` drops
lines shorter than 4 characters (`fi`, `}`, `;;`), so script text quoted from
it is complete in commands but not in block structure. Cited as `EFS-SYS:<file>`.
On the unit `/etc` is a symlink to `/mnt/system/etc`
(`mmx1-mifs-stage1/etc -> /mnt/system/etc`) [V], so `EFS-SYS:` files are the
unit's `/etc`. The `/60/` variant of the image (board revision >= 600) differs
in bytes; only `/40/` was read.

## 1. Boot and process launch

Boot chain on MMX1:

- [V] `mmx1-mifs-stage1/proc/boot/startup.script` starts
  `devc-ser8250-tegra2` at 115200 baud with `0x70006300^2,122`
  for `/dev/ser1`. It starts `slogger` with a 500k buffer and
  `devg-nvsku`. It passes `0x3FE00000`, `0x3880000` and 1572864 to
  `splash_inflate`, starts `devg-nvrm` and waits for
  `/dev/shmem/nvrm.finished`. It then starts `io-init-nvidia-tegra2-mmx`,
  `display-init-nvidia-tegra2-mmx` with `-p`, and `devg-nvgpio`.
  It starts `ooc` at priority 19 with I2C priority 25, calls
  `/usr/sbin/pci-starter.sh` through ksh, starts `devc-pty`, and calls
  `/usr/sbin/startup.sh` through ksh. It sets `NV_ENV_AVP_FILEPATH` to
  `/var/avp`, `OEM` to VW, `REGION` to EU, `BUILD_MODE` to production,
  and `FIRST_TIER_SUPPLIER` to HARMAN.
- [V] `mmx1-mifs-stage1/usr/sbin/pci-starter.sh`: `io-pkt-v4-hc`, `pci-bios`,
  `mmx-pcie-init`, mounts `devnp-mib-mmx.so` as `mmx0` = 10.0.0.15/24, then
  qnet (`lsm-qnet.so bind=mmx0`), waits for `/net/mmx` and `/net/rcc`. The
  MMX1 <-> RCC link is Ethernet-over-PCIe plus qnet. Hostname `mmx`, domain
  `mibhigh.net`.
- [V] `mmx1-mifs-stage1/usr/sbin/startup.sh`: `ifsloader -a 10878976 -m / -v`
  (loads the stage-2 IFS over `/`), starts the eMMC driver
  `devb-mmcsd-devlite ... disk name=mnand`, the NOR driver
  `devf-tegra2-mmx -s0xd0000000,64M -r ...`, waits for `/etc/boot/boot.sh`,
  runs `mount -ur /mnt/system` (remount the NOR system partition read-only to avoid bad blocks), starts `tinit` in the background and runs `/etc/boot/boot.sh` with `sh`.
- [V] `EFS-SYS:boot/boot.sh`: exports `IPL_CONFIG_DIR=/etc/eso/production`,
  `COREFILES_DIR=/mnt/ota/system/core`, `LOGFILES_DIR=/mnt/ota/system/logs`;
  starts `dumper`, `pipe`, `cpu_heartbeat_counter`; waits for
  `/mnt/persist/etc/ffs3.2ver`; runs `sh /etc/boot/startup.sh`.
- [V] `EFS-SYS:boot/startup.sh` is the main launcher. It reads the run mode
  from `/dev/ooc/startup` (`normal`, `swdl`, `hb_production`, `eso_screening`,
  `hb_testmode`) and the board revision from `/dev/nvsku/rev`.
  `normal_startup` order: `set_environment_variables`, `start_early_framework &`
  (broker + displaymanager), `start_early_drivers` (`devg-nvtmon`),
  `mount_filesystems`, `start_drivers &`, `create_ramdisk 20`, `check_sop`,
  `start_nvcapture &`, `start_network &`, `start_framework`
  (`/eso/bin/servicemgrmibhigh &`, traceserver after 40 s), `start_hmi &`
  (`bin/runHMI.sh`), `start_system_services &` (enum-devices, mcd),
  `start_autorunner &`, `start_system_tools` (jobctrl, challenge, IRCOutpost,
  cartimeprovider, systracker, heartbeat, slf), `start_dvdrom_driver`.
- [V] `EFS-SYS:boot/startup.sh` `set_environment_variables`: PATH includes
  `/mnt/app/armle/{bin,sbin,usr/bin,usr/sbin}`; `LD_LIBRARY_PATH=
  /mnt/app/root/lib-target:/eso/lib:/mnt/app/usr/lib:/mnt/app/armle/lib:
  /mnt/app/armle/lib/dll:/mnt/app/armle/usr/lib`; `SSP_AUDIO_OUT_BACKEND=nvaudio`,
  `SSP_AUDIO_IN_BACKEND=nvaudio`, `NV_ENV_AUDIO_DTCP=2`,
  `NV_ENV_AUDIO_DTCP_CONFIG_FILE=/etc/emi.cfg`, `AUTOCONNECT=1`, `HMI3D=false`.
- [V] Drivers started by `start_drivers` (same file): second UART
  `devc-ser8250-tegra2 -u 3 ... -b57600 0x70006000^2,68`, `i2c-tegra2 -c1`,
  the two `io-usb` instances (section 6), SD slots `devb-mmcsd-devlite ...
  disk name=sda` / `name=sdb`, `io-sdio-mib` (WLAN), `TelitStarter`,
  `/root/bin-target/deva-nvaudio -p 21 -i 26` (section 4),
  `/root/bin-target/i2c-smsc_bridge -r --b40000 --u8`.

eso process management:

- [V] `EFS-SYS:eso/production/framework.json` (`"procs"` list) names every
  framework process with its exec path, numeric id, resman path under
  `/dev/eso` and TCP port 21000+id. On MMX: traceserver(1), broker(100),
  ooc(101), servicemgr(102), displaymanagementProc(103), persistence_mibhigh
  (104), coverflow(106), hmi(200), speechProc(300), browserProc(301),
  medialauncher(307), media(308), telephoneProc(309), organizerProc(310),
  navigationProc(311), bluetoothProc(312), messagingProc(313),
  connectivityProc(314), connectivity_launcher(315), connectionmanager(316),
  explorerProc(317), swdlclient(318), MMXDiagService(319), gemmiProc(325,
  `/gemib/gemib_launcher`), MMXFecService(326), rdv_controller(327),
  streetviewProc(328), voice_encoder_app(330), systemservices(332),
  videoovermost(333), esosearchProc(336). On RCC: MIBRoot(400).
  Entries with `"servicemgr":{"singleapp":true,"name":...}` are spawned by
  `servicemgrmibhigh`.
- [V] `EFS-SYS:eso/production/dsistartup.json` holds the start sequences
  (`on_startup_normal`: persistence, medialauncher, connectivity_launcher,
  diagnosis, fec, swdlclient, systemservices) and the `"launcher"` map of
  DSIStartup domains to apps. The domain list enables `always_ack` for
  `mirrorlink` and `exboxm`, with no launcher app bound to either domain.
- [V] `EFS-SYS:eso/production/medialauncher.json`: medialauncher starts and
  supervises `pps -m /ramdisk/pps`, `devc-ser8250-mib` (iPod serial,
  `/dev/ser13`), `mmcsdpub`, `usbpub`, `cdpub`, `devm-nvavp -p 16`
  (registers `/dev/nvavp`, env `NV_ENV_AVP_FILEPATH=/var/avp`),
  `io-media-nvidia -c /etc/iom.cfg -G mixer,verbose=0` (registers
  `/dev/io-media`), `mme-generic -c /etc/mme.conf`, `qdb`, `io-fs-media`
  (iPod), `gracenote_srvr`, and the eso `media` app.
- [V] `EFS-SYS:eso/production/connectivity.json`: connectivity_launcher starts
  telephone, connectivity_al, bluetooth, connectionmanager, messaging,
  dev-avrcp, dev-upnp, bthsWrapper, `Parrot/ParrotCK.exe` (BT stack).

Storage (what is writable and persistent):

- [V] `EFS-SYS:fstab` (mounted by `mount_filesystems` for every
  `/dev/mnand*` line): `/dev/mnand0t177 /mnt/app qnx6 ro`;
  `t178 /mnt/boardbook ro`; `t178.1 /mnt/speech rw`; `t178.2 /mnt/gracenotedb
  ro`; `t178.3 /mnt/mmebackup ro`; `t178.4 /mnt/icab rw`; `t178.5 /mnt/adb rw`;
  `t178.6 /mnt/gecache rw`; `t178.7 /mnt/ols rw`; `t178.8 /mnt/navdb ro`;
  `t178.9 /mnt/media ro`; `/dev/mnand0t179 /mnt/ota qnx6 rw`.
- [V] NOR flash (64 MB at 0xd0000000, `devf-tegra2-mmx`) carries
  `/mnt/system` (F3S, remounted read-only at boot by
  `mmx1-mifs-stage1/usr/sbin/startup.sh`) and `/mnt/persist` (F3S, image
  `RAW/MMX1/efs-pers/*/efs-persist.img`, mount name string `/mnt/persist`).
  `/var -> /mnt/persist/var` (`mmx1-mifs-stage1/var`), so `/var` is the small
  persistent read-write NOR area (4 MB image).
- [V] `/tmp -> /dev/shmem` (`mmx1-mifs-stage1/tmp`); `/ramdisk` is a qnx4
  RAM disk (`create_ramdisk 20` = 20 MB in normal mode); PPS root is
  `/ramdisk/pps` (medialauncher.json).
- [V] `/eso -> /mnt/app/eso`, `/armle -> /mnt/app/armle`, `/root ->
  /mnt/app/root`, `/gemib -> /mnt/app/gemib`, `/navigation`, `/speech`,
  `/streetview`, `/scripts -> /mnt/app/eso/hmi/engdefs/scripts`
  (`mmx1-mifs-stage1/` symlinks). All of these are on the read-only qnx6
  `/mnt/app`.
- [V] Paths the firmware itself uses for read-write files on eMMC:
  `/mnt/ota/system/core`, `/mnt/ota/system/logs` (boot.sh),
  `/mnt/ota/system/jobs/jobA` (string in `mmx1-mifs-stage2/sbin/jobctrl`).

How a new process could be started at boot (what the firmware shows):

- [V] There is no drop-in directory. Every launcher is one of: the IFS boot
  script, `EFS-SYS:boot/startup.sh` (NOR `/mnt/system`, read-only mounted),
  `framework.json` + `dsistartup.json` (same NOR partition), or
  `medialauncher.json` / `connectivity.json` (same).
- [V] `/mnt/app` has a firmware-supported overlay hook for the media stack:
  medialauncher env `CUSTOMER_UPDATE_ROOT=/eso/bin/apps/customerupdate_media`,
  flags `/var/customerupdate_media_available` (framework.json), and
  `start_enum_devices` prepends
  `/eso/bin/apps/customerupdate_media/lib/dll` to `LD_LIBRARY_PATH` and
  `/eso/bin/apps` to PATH (startup.sh). Its content rules were not examined.
- [I] The least invasive persistent launch points are therefore (a) a line
  added to `/mnt/system/etc/boot/startup.sh` after `mount -uw /mnt/system`
  (root can remount; the script itself does `mount -ur`), pointing at a
  binary kept on a read-write qnx6 partition such as `/mnt/ota` or
  `/mnt/ols`, or (b) a `framework.json` proc entry with a `servicemgr`
  block so servicemgr spawns and supervises it. Reasoning: those are the
  only two mechanisms the firmware uses; neither was tested. Free space on
  each partition is unknown from the images.
- [V] The engineering menu (GEM, "green menu") runs shell scripts: `.esd`
  screen definitions under `mmx1-app/eso/hmi/engdefs/` contain `script`
  entries with paths such as `/scripts/listCorefiles.sh`
  (`Debugging_prod.esd`); the HMI is started with
  `-Dde.audi.gem.path.scriptfifo=/var` and
  `-Dde.audi.gem.path.esdfiles=/eso/hmi/engdefs`
  (`mmx1-app/eso/hmi/lsd/lsd.sh`), and startup.sh creates the FIFO
  `/var/script.fifo` for the engineering menu. Which process reads the
  FIFO was not identified in this pass.

## 2. Display stack

Graphics system:

- [V] There is no QNX `io-display` and no `devg-*` graphics driver for `gf`
  anywhere in the images (file index of all four MMX1 trees). The `devg-nv*`
  binaries are NVIDIA resource managers, not gf drivers: `devg-nvrm`,
  `devg-nvsku`, `devg-nvgpio`, `devg-nvtmon`, `devg-nvcapture`,
  `devg-nvbootprofiler`. `libgf.so.1` exists
  (`mmx1-app/armle/usr/lib/`) but its only user found is the image plugin
  `mmx1-app/armle/lib/dll/mme-imgprc-gf.so`.
- [V] The stack is NVIDIA's Tegra one: `libnvrm*`, `libnvos`,
  `libnvddk_disp`, `libnvodm_disp`, `libnvdispmgr_impl_d.so` (stage 1),
  client side `libnvdispmgr_d.so`, `libnvddk_2d.so`, `libnvddk_2d_v2.so`,
  `libnvwsi.so`, `libnvcwm.so`, `libKD.so` (OpenKODE with NVIDIA window
  manager extensions), `libEGL.so`, `libGLESv2.so`
  (`mmx1-mifs-stage2/lib/`), plus `libGLESv1_CM.so`, `libOpenVG.so`,
  `libnvwinsys.so` in `mmx1-app/root/lib-target/`.
- [V] Boot splash: `display-init-nvidia-tegra2-mmx -p` (stage-1 boot script)
  draws through `NvDispMgrOverlayCreate/SetSurface` (strings). The `-p` option assumes the image is already in the framebuffer.

Who owns the screen:

- [V] `mmx1-mifs-stage2/eso/bin/apps/displaymanager` (eso "early_dm",
  source path string `graphics/services/displaymanager/early_dm/
  GuiManager.cxx`). NEEDED: `libnvdispmgr_d.so libKD.so libGLESv2.so
  libEGL.so libnvddk_2d.so libnvrm*.so libnvos.so libnvwsi.so libnvcwm.so
  libnvdispatch_helper.so libnvddk_2d_v2.so libnvcapture.so libsocket.so.3
  libm.so.2 libecpp-ne.so.4 libc.so.3` (`readelf -d`).
- [V] It is the OpenKODE GUI manager. Symbol names in its string table:
  `kdCreateGuiManagerNV`, `kdManageWindowsNV`, `kdManageStreamsNV`,
  `kdAcceptClientWindowNV`, `kdAcceptClientStreamNV`,
  `kdGetRequestedClientWindowPropertycvNV`, `kdSetClientWindowPropertyivNV`,
  `kdUnlockClientWindowBufferNV`, `kdUnlockClientStreamBufferNV`,
  `kdSetDesktopLayerPropertyivNV`, `kdSetDisplayModeNV`, plus
  `eglCreateImageKHR`, `glEGLImageTargetTexture2DOES`, `glDrawArrays`.
  (`readelf --dyn-syms` fails on this IFS-extracted ELF: "no .dynamic section
  in the dynamic segment"; names were taken with `strings`.)
- [I] Composition model: every other process is a KD client. Its window
  buffers reach the manager as EGL images, which the manager draws as GL
  textures into its own full-screen window with per-displayable opacity;
  video "streams" go to a hardware layer instead. Reasoning: the imports
  above, diagnostics for failure to put a window on layer 1, failure to set
  blending on layer 0, the number of hardware layers, contexts with video,
  rejection of more than one VC layer in a context, and digital TV without
  a hardware layer. The shaders use uniforms `opacity[0..2]`.
- [V] In `EFS-SYS:boot/startup.sh`, `start_early_framework` starts
  `/eso/bin/apps/displaymanager` in the background at priority 15 with
  `MOSTTV_ARG`. The rendering options select `/eso/libMIB_High.so` with
  `-rw`, set `-rwCSAA` to 1, and set `-rwMaxWidth` and `-rwMaxHeight` to
  1600 and 960. The rear camera source rectangle is (6, 0, 708, 480), and
  the target rectangle is (0, 0, 800, 480). Splash is enabled with
  `-splashShow` set to 1 and uses `/var/splash.canim`. The `-2nd` library
  is `libdmfw.so`, `-dbg` is 0, `-dbgcl` is 1, and `-t` is present.
  It signals
  readiness by creating `/tmp/dm_ready`. `/eso/libMIB_High.so` is not in
  the extracted images and no `-rw*` option string is in the binary.
- [V] servicemgr never restarts it: `EFS-SYS:eso/production/
  servicemgr_restart.json` disables restarts for `displaymanagementProc`.
  The comment says to request a system reset if the process stops.
- [V] The HMI is a Java process:   `/ifs/jre/bin/j9` runs at priority 12 and loads `/ifs/lsd.jxe`
  with `-jxe`. `LD_PRELOAD` loads `/lib/libecpp-ne.so.4` and
  `/mnt/app/root/lib-target/libcgdrv.so`. The launcher also passes
  `-Dde.vw.mib.graphics.jsr231.gles20subset`
  (`mmx1-app/eso/hmi/lsd/lsd.sh`). It is one KD client among others; its
  native GL glue `mmx1-app/eso/lib/libjogl.so` and `libhybrid.so` contain
  `display_create_window` (grep).

Panel:

- [I] 800x480. Reasoning: RVC target rectangle `-rvcTargetW 800 -rvcTargetH
  480` in the displaymanager start line, splash asset names
  `static_black_800_480.*` (`mmx1-app/eso/hmi/splashscreen/`). The mode
  table itself is binary data in `libnvodm_disp.so` and was not decoded.
- [V] No `display.conf` exists. The count of hardware layers is not in any
  config file; the manager queries it at run time and logs "available
  hardware layers: " (string). Not determined from the firmware.

Displayables and contexts (the mechanism by which a second process gets
screen area):

- [V] A "displayable" is a numbered client surface; a "context" is a set of
  displayables that is shown together. The manager's DSI service is
  `dsi.displaymanagement.DSIDisplayManagement` with methods
  `declareContexts`, `switchContext`, `setOpacity`, `setPosition`,
  `getExtents`, `lockDisplay`/`unlockDisplay`, `takeScreenshot`,
  `switchDisplayPower` (`mmx1-mifs-stage2/eso/lib/libdmfw.so` strings;
  `fadeToOpacity` is reported as unimplemented). Proxy lib:
  `mmx1-mifs-stage2/eso/lib/factories/libdsidisplaymanagementproxy.so`.
- [V] A client names its displayable through the KD window caption.
  `mmx1-app/eso/lib/libdisplayinit.so` (6260 bytes) exports `display_init`,
  `display_create_window`, `display_destroy_window`,
  `display_treat_window_events`, `display_swap_buffers`, `display_deinit`
  (`readelf --dyn-syms`) and imports `kdInitializeNV`, `kdCreateWindow`,
  `sprintf`, `kdSetWindowPropertycv`, `kdSetWindowPropertyiv`,
  `kdRealizeWindow`, `kdWaitEvent`, `kdDefaultEvent`, `eglSwapBuffers`,
  `kdTerminateNV`. Its strings use decimal format `%d` near the caption
  property and the window size failure diagnostic. The manager reports the
  window ID and rejects invalid captions, including those that resolve to 0.
- [I] So the caption is the decimal displayable id, and the window size is
  set with `KD_WINDOWPROPERTY_SIZE` (string in
  `mmx1-app/eso/bin/apps/loadandshowimage`). The exact argument list of
  `display_create_window` was not recovered (needs a short disassembly of a
  288-byte function).
- [V] Users of `display_create_window` (grep): `eso/bin/apps/browser`,
  `media`, `coverflow`, `showimage`, `dmminimal`, `eso/lib/libjogl.so`,
  `libhybrid.so`, `gemib.factory/gemib`, `streetview.factory/streetview`,
  `navigation/libRenderSystem.so`. coverflow reads its id from config key
  `process.displaylayer`; `EFS-SYS:eso/production/pictureviewer.json` sets
  `"displaylayer": 38`.
- [V] `mmx1-app/eso/bin/apps/dmminimal` is a shipped test client: its two arguments are a displayable ID and a sleep time in seconds.
  It calls `display_init`,
  `display_create_window`, EGL/GLES2 and `eglSwapBuffers`.
- [V] `mmx1-app/eso/bin/apps/DMRCClient` is a shipped command-line remote
  control for the manager (interface `displaymanager/guimanager/
  remotecontrol`, proxy `libDMRCproxy.so`). Usage text: `-gcs` list
  contexts, `-gc <contextID>` list a context's displayables, `-gd` list all
  displayables known, `-mv [ids]` multiview, `-dm <true/false>` debug mode,
  `-cl <true/false>` contextless rendering, `-dc <contextID> <ids...>`
  declare a context, `-sc <contextID>` switch context, `-ts <filename>`
  screenshot. `eso/bin/apps/showscreen.sh` shows it in use:
  `LD_LIBRARY_PATH=/eso/lib:/armle/lib:/root/lib-target
  IPL_CONFIG_DIR=/etc/eso/production /eso/bin/apps/DMRCClient -mv 99`
  after `loadandshowimage`.
- [V] The HMI jxe carries the displayable name constants (grep -a on
  `mmx1-mifs-stage2/ifs/lsd.jxe`): `DISPLAYABLE_HMI`, `DISPLAYABLE_HMI2`,
  `DISPLAYABLE_MAPVIEWER`, `DISPLAYABLE_BROWSER`, `DISPLAYABLE_COVERFLOW`,
  `DISPLAYABLE_FILE_VIDEO`, `DISPLAYABLE_DVD_VIDEO`,
  `DISPLAYABLE_DIGITAL_VIDEOPLAYER_1/2`, `DISPLAYABLE_REAR_VIEW_CAM`,
  `DISPLAYABLE_TV_TUNER`, `DISPLAYABLE_GOOGLE_EARTH`,
  `DISPLAYABLE_STREETVIEW`, `DISPLAYABLE_REMOTE_HMI`,
  `DISPLAYABLE_MIRRORLINK`, `DISPLAYABLE_AMI`, `DISPLAYABLE_KANBAN` and
  others. Their numeric values were not recovered (only 38 = coverflow and
  99 = loadandshowimage are visible in text).
- [I] The HMI declares the contexts and switches them; a displayable that is
  in no declared context is not drawn unless contextless rendering is on.
  The manager reports missing displayable settings, can draw all windows
  if no displayable matches, and logs `EnableContextlessRendering` requests.
  Not verified on a unit.

Existing "video on its own layer" mechanisms:

- [V] Rear-view camera / analog video: inside displaymanager itself through
  `libnvcapture.so` (`NvVideoCaptureOpen/Configure/Start`), device
  `/dev/nvcapture` served by `/root/bin-target/devg-nvcapture` (started
  after `/tmp/dm_ready`), ADV7180 decoder on `/dev/i2c0`, reset GPIO
  `/dev/nvgpio/cvbs_reset`, optional `/etc/eso/rvc.cfg`.
  `devg-nvcapture` itself imports `kdCreateStreamNV` and needs `libvmr.so`
  + `libnvdispmgr_d.so`.
- [V] File/DVD video: `io-media-nvidia` (NEEDED `libmmedia.so.1 libaoi.so.1
  libnvomx.so libnvwinsys.so libEGL.so libKD.so libvmr.so libasound.so.2
  libnvaudio.so ...`; nmsdk is linked in statically, and
  `io-media-nvidia-dynamic` needs `libnmsdk.so`). nmsdk imports
  `kdCreateStreamNV`, `kdSetStreamBuffersNV`, `kdSetStreamSizeNV`,
  `kdSwapStreamBuffersNV`, `kdSetStreamPropertyivNV` and the `TVMR*` mixer
  and flip-queue calls from `libvmr.so`. Env knobs `NV_NMSDK_KD_WIDTH`,
  `NV_NMSDK_KD_HEIGHT` (strings).
- [V] Digital TV over MOST: framework proc `videoovermost`
  (`/eso/bin/apps/videoovermost`, env `DEVICE_NAME=isoRX1`) and ASI
  `asi.videoovermost.Video` with `startVideo(display_id, displayable, width,
  height)` (libdmfw strings). The `videoovermost` binary is not in this EU
  image (file index).
- [V] KD "stream" client API present in `mmx1-mifs-stage2/lib/libKD.so`:
  `kdCreateStreamNV`, `kdDestroyStreamNV`, `kdSetStreamBuffersNV`,
  `kdSetStreamSizeNV`, `kdSwapStreamBuffersNV`,
  `kdSet/GetStreamProperty{iv,bv,fv,cv}NV`.
- Not determined: how the manager binds an incoming stream to a displayable
  id. The manager reports failures to resolve stream settings and reports
  frame rate by stream ID. The property that carries the ID is unknown.

## 3. Hardware H.264 decode

- [V] `mmx1-app/root/lib-target/libnvomx.so`: NEEDED `libnvos.so libnvrm.so
  libnvrm_impl.so libnvrm_graphics.so libnvrm_graphics_impl.so libnvmm.so
  libnvmm_utils.so libnvddk_2d_v2.so libnvodm_query.so libnvdispmgr_d.so
  libvmr.so libm.so.2 libc.so.3`. It does not need libKD or libEGL.
- [V] Exported OMX core entry points (`readelf --dyn-syms`): `OMX_Init`,
  `OMX_Deinit`, `OMX_GetHandle`, `OMX_FreeHandle`, `OMX_SetupTunnel`,
  `OMX_ComponentNameEnum`, `OMX_GetComponentsOfRole`,
  `OMX_GetRolesOfComponent`, and `NVOMX_RegisterComponent`,
  `NVOMX_DeRegisterComponent`, `NVOMX_CreateComponent`,
  `NVOMX_FindComponentName`, `NVOMX_InitPort`, `NVOMX_AddRole`,
  `NVOMX_AddExtensionIndex`, `NVOMX_CopyBufferMetadata`,
  `NVOMX_DeliverFullBuffer`, `NVOMX_ReleaseEmptyBuffer`,
  `NVOMX_SendClockUpdate`. 22 global functions in total.
- [V] Component names in libnvomx strings. Video decode:
  `OMX.Nvidia.h264.decode`, `OMX.Nvidia.h264ext.decode`,
  `OMX.Nvidia.mp4.decode`, `OMX.Nvidia.mp4ext.decode`,
  `OMX.Nvidia.mpeg2v.decode`, `OMX.Nvidia.vc1.decode`,
  `OMX.Nvidia.h263.decode`, `OMX.Nvidia.vp6.decode`,
  `OMX.Nvidia.sorenson.decode`, `OMX.Nvidia.mjpeg.decoder`,
  `OMX.Nvidia.theora.decoder`, `OMX.Nvidia.jpeg.decoder`. Renderers:
  `OMX.Nvidia.std.iv_renderer.overlay.yuv420`,
  `OMX.Nvidia.std.iv_renderer.overlay.rgb565`,
  `OMX.Nvidia.std.iv_renderer.hdmi.yuv420`,
  `OMX.Nvidia.render.lvds.overlay.yuv420`,
  `OMX.Nvidia.render.crt.overlay.yuv420`,
  `OMX.Nvidia.render.tvout.overlay.yuv420`,
  `OMX.Nvidia.render.secondary.overlay.yuv420`,
  `OMX.Nvidia.render.overlay.argb8888`, `OMX.Nvidia.video.render`,
  `OMX.Nvidia.video.render.argb8888`. Others:
  `OMX.Nvidia.video.scheduler`, `OMX.Nvidia.video.colorconverter`,
  `OMX.Nvidia.clock.component`, `OMX.Nvidia.format.bytestream`, audio
  decoders (aac, adts, mp3, mp2, wma, wmapro, wmalossless, vorbis, ac3,
  dts, eaacp, bsac, amr, amrwb, wav) and encoders. Whether a listed
  component actually loads depends on the AVP firmware present
  (`mmx1-app/avp/`: h264, mpeg4, vc1, jpeg, aac, adts, mp2, mp3, wma only).
- [V] The OMX renderers draw through the display manager library directly:
  libnvomx imports `NvDispMgrOverlayCreate`, `NvDispMgrOverlaySetAttributes`,
  `NvDispMgrOverlaySetAttributesSurface`, `NvDdk2dBlit` and no `kd*` or
  `egl*` symbol.
- [I] An OMX overlay renderer would therefore put pixels on a hardware
  overlay without the eso displaymanager knowing about it (no displayable,
  no context). Reasoning: the import list above; whether NvDispMgr grants a
  second client an overlay while the KD GUI manager holds the display was
  not determined.
- [V] The shipped player does NOT use an OMX renderer for the picture.
  nmsdk (`mmx1-app/armle/usr/lib/libnmsdk.so`, same code static in
  `io-media-nvidia`) has class/trace names `MediaVideoOmx`,
  `CreateComponents`, `SetupInputPort`, `SetupOutputPort`,
  `OnOmxDecFillBufferDone`, extension string
  `OMX.Nvidia.index.config.usenvbuffer`, then `VideoRenderer` with steps
  `VideoMixerRender`, `FlipQueue`, `KdSwap`, `ProcessKdEvents`; it imports
  `OMX_GetHandle`, `TVMRVideoMixerRender`, `TVMRFlipQueueDisplayYUV` and the
  `kd*StreamNV` calls. Its component-name table also lists
  `OMX.Nvidia.std.iv_renderer.overlay.yuv420`,
  `OMX.Nvidia.render.hdmi.overlay.yuv420` and `OMX.Nvidia.audio.render`.
- [I] Shipped render path: `OMX.Nvidia.h264.decode` with NvMM buffers out
  (usenvbuffer) -> TVMR video mixer (`libvmr.so`) -> TVMR flip queue -> KD
  stream (`kdSetStreamBuffersNV` / `kdSwapStreamBuffersNV`) -> displaymanager
  accepts the stream and places it on the video hardware layer. Reasoning:
  names and imports above; the order of the steps is taken from the trace
  name order, not from disassembly.
- [V] A second, smaller decode-and-render library exists with no user in
  this image: `mmx1-app/root/lib-target/libnvvideodecoder.so` (54796 bytes,
  NEEDED `libvmr.so libKD.so libm.so.2 libc.so.3`). Exports include
  `NvVideoDecoderOpen`, `NvVideoDecoderFeedData`,
  `NvVideoDecoderFeedDataH264`, `NvVideoDecoderFeedDataTsDemux`,
  `NvVideoDecoderReset`, `NvVideoDecoderUpdateAttribs`,
  `NvVideoDecoderClose`, `NvVideoRenderOpen/Configure/Display/Close`,
  `NvVideoRenderUpdateRects`, `NvVideoRenderSetBlackScreen`,
  `NvH264ParserOpen/ParseNalu/Close`, `NvTsParser*`. Imports:
  `NvMMOpenBlock`, `NvMMCloseBlock`, `NvMMQueue*`, `NvRmMem*`,
  `TVMRDeviceCreate`, `TVMRVideoMixerCreate/Render`,
  `TVMRFlipQueueCreate/DisplayYUV`, `kdCreateStreamNV`,
  `kdSetStreamBuffersNV`, `kdSetStreamSizeNV`, `kdSwapStreamBuffersNV`.
  Strings refer to `/dev/nvavp` and report a missing `devm_nvavp` driver,
  unsupported streams and invalid display dimensions. Environment names:
  `NV_VIDEO_DEC_THREAD_PRIO`, `NV_VIDEO_REN_THREAD_PRIO`,
  `NV_VIDEO_DEC_DEBUG_*`. No other file in the four MMX1 trees contains
  `NvVideoDecoderOpen` or the library name (grep), so its argument structs
  are undocumented here.
- [I] It is the decoder of the absent `videoovermost` app (MPEG-TS over
  MOST). Reasoning: TS demux entry points plus the H.264 feed entry and the
  missing binary; not verified.
- [V] All decode paths need the AVP resource manager: `devm-nvavp -p 16`
  with `NV_ENV_AVP_FILEPATH=/var/avp` registers `/dev/nvavp`
  (`EFS-SYS:eso/production/medialauncher.json`); `/var/avp ->
  /mnt/app/avp` (`mmx1-mifs-stage2/var/avp`). It is started by
  medialauncher, so it exists only once the media stack is up.
- [V] ABI: `readelf -A` on `libnvomx.so` shows `Tag_CPU_arch: v7`,
  `Tag_FP_arch: VFPv3` and no `Tag_ABI_VFP_args`, i.e. the soft-float
  calling convention, which matches the `armv7-unknown-nto-qnx650` target.

## 4. Audio out

- [V] io-audio exists and its driver is `deva-ctrl-tegra2-mmx.so`
  (`mmx1-mifs-stage2/lib/dll/`), a standard QNX ado driver: strings
  `ado_pcm_create`, `ado_mixer_create`, `ado_mixer_element_pcm1`,
  `ado_mixer_element_volume1`, `tegra2_mixer`, "Tegra2 PCM 0",
  "PCM Out", "Capture", "%C - Audio Driver for NVIDIA Tegra2",
  NEEDED `libnvddk_tdm.so`, `/dev/i2c0`, codec option
  `i2s_src=J1DDR # for A-Sample (AD1937)`.
- [V] BUT the entertainment audio path does NOT use io-audio. `iom.cfg`
  (`EFS-SYS:iom.cfg`) says: "io-audio not used for output since mixer used
  instead, needed for metadata parsing only". The media players write
  through nvaudio: `media.json` and `startup.sh` set
  `SSP_AUDIO_OUT_BACKEND=nvaudio`, `SSP_AUDIO_IN_BACKEND=nvaudio`.
- [V] nvaudio = `mmx1-app/root/lib-target/libnvaudio.so`, NEEDED only
  `libm.so.2 libc.so.3` (self-contained). Exports: `nvaudio_pcm_open`,
  `nvaudio_pcm_close`, `nvaudio_pcm_read`, `nvaudio_pcm_write`,
  `nvaudio_pcm_info`, `nvaudio_create_metadata`, plus a `queue_*` set
  (`readelf --dyn-syms`). It talks to the driver through `/dev/nvaudio-tdm`
  and shared memory `/dev/shmem/NVshm-tdm-%d` (strings), not `/dev/snd`.
- [V] The named audio endpoints (device names passed to `nvaudio_pcm_open`,
  from libnvaudio strings): `MPL1`, `ANN1`, `ANN2`, `ENT1ENT2`, `MIC`,
  `SSE_REC`, `MPL2`. `nvaudio_play -d <name> -f <file.wav>` and
  `nvaudio_rec -d ent1ent2|mic|sse_rec` are shipped test tools
  (`mmx1-app/armle/sbin/nvaudio_play`, `nvaudio_rec`; NEEDED
  `libnvaudio.so libc.so.3`). The platform reports no support for TDM2.
- [V] (disassembly of `libnvaudio.so`) Playback channels are `MPL1`
  (media, stereo or mono chosen per fragment by its metadata) and `ANN1`,
  `ANN2` (announcements, mono). `ENT1ENT2`, `MIC` and `SSE_REC` are CAPTURE
  channels (`ENT1ENT2` is 4 channels of 32 bits); `MPL2` is refused by the
  library. Every channel runs at 48000 Hz in fragments of 512 frames, the
  library does not resample, and a channel has one owner at a time.
- [V] The TDM driver `deva-nvaudio` (`mmx1-app/root/bin-target/deva-nvaudio
  -p 21 -i 26`, started by `start_drivers` in startup.sh; NEEDED
  `libnvrm* libnvos.so libnvodm_query.so libc.so.3`) drives Tegra I2S/TDM
  (strings `NvAudioThreadTdm1Tx/Rx`, `NvDdkTdmStartTransfer`, I2S register
  dump) and applies DTCP (content protection) from
  `NV_ENV_AUDIO_DTCP_CONFIG_FILE=/etc/emi.cfg` (`-ca_method CSS AACS NONE`,
  `-destination_sample_width -min 16`). It can dump raw PCM to files via
  SIGUSR1/2.
- [V] Users of nvaudio (grep `nvaudio_pcm_open`): `io-media-nvidia`,
  `libnmsdk.so`, `armle/usr/sbin/production`, `speech/libSSPSOCore.so`,
  `speech/libSSPSRCore.so`, the two test tools. So the receiver would be a
  new client of the same `/dev/nvaudio-tdm` that io-media-nvidia uses.
- [V] Routing a source to the speakers is an eso/RCC transaction, not
  something nvaudio does. The HMI holds an "entertainment manager" and
  requests an audio connection: jxe method names `requestAudioConnection`,
  `releaseAudioConnection`, `requestConnection`, `releaseConnection`,
  `setSource`, `setConnectionType`, `setConnectionState`,
  `ENTERTAINMENT_MANAGER_ACTIVATE`, source constants
  `ENTERTAINMENT_SOURCE_*`, `AUDIOCONNECTION_ENT`. The DSI interfaces are
  `audio/DSIAudioManagement` and `audio/DSISound` (jxe) which resolve to
  RCC: RCC EFS strings show `DSIAudioManagementSA`, and RCC
  `srv-starter.cfg` starts `/bin/AudioProcess` (line 568) and the DSP stack
  (`dev-dspipc`, `dsploader`, `AUDI_MIB_DSP.bin`). The extracted images have no
  `*dsiaudio*` library. The request/response
  sequence of `DSIAudioManagement` is in `MHIG-COMM-PROTOCOL.md` section 5.3.
- [I] So to be heard, a source must (a) write PCM to its nvaudio
  entertainment channel AND (b) have the entertainment/audio manager grant
  it the source and the DSP route it to the speakers. The vendor AA would
  appear as an `ENTERTAINMENT_SOURCE_*`. Reasoning: the manager/connection
  method names and the RCC audio service; the exact DSI call sequence was
  not traced.
- [V] No plain `/dev/snd/pcm*` playback node is created by any startup
  script. `/dev/snd/pcm*` strings appear only commented out in an SQL
  template (`EFS-SYS:` lines 14734+) and in the iPod driver's `audiourl`.
  The live path is `/dev/nvaudio-tdm`.

## 5. Touch and keys

- [V] There is no `devi-*`, `devh-*` or touch driver binary in the MMX1
  images, and no `/dev/touch*` node in any startup script (file index;
  grep for touchscreen-related names across all binaries returns only
  `libKD.so`, `media`, and unrelated libraries). The touch stream enters
  through the OpenKODE input layer.
- Touch is not a KD input event.
  [V] (disassembly) `mmx1-mifs-stage2/lib/libKD.so` exports the NVIDIA multitouch names
  (`kdSetEventInputMultitouchActiveNV`, `kdGetEventInputMultitouchDataNV`,
  `kdEnableEventInputMultitouchMergeNV`, `kdSetEventInputAccelActiveNV`,
  `kdPostFocusEventNV`), but in this build they are stubs: the "set active"
  functions return 0, the merge function is a bare return, libKD opens no
  input device, the display manager imports no `kdPost*` function, and no
  client (HMI glue `libjogl.so`/`libhybrid.so`, `media`, `browser`,
  `coverflow`) imports a KD event or multitouch function. A KD window gives a
  process pixels only, no input and no focus.
- [I] Touch reaches the HMI over DSI from the key-panel service
  (`DSIKeyPanel` reply `updateGesture`, handled in the HMI's
  `AslTargetSystemKeyPanelHandling`: press, release, drag, flick, zoom on
  `KBD_TOUCHSCREEN_FRONT`), and the HMI forwards touches to other
  applications over DSI. The wire ids, parameters and gesture codes are in
  `MHIG-COMM-PROTOCOL.md` section 5.1 (read from the decompiled proxy and
  reply classes). Not recovered: the coordinate range, and whether a second
  listener beside the HMI receives the notifications (expected from the
  code, not proven). The touch controller's own driver was not
  found as a separate binary in the MMX1 images.
- [V] The HMI handles touch internally: jxe names `touchScreenPressed`,
  `touchScreenReleased`, `touchScreenMoved`, `touchScreenLongPressed`,
  `touchPadMovement`, `handleGesture`, `requestSendTouchEvents`,
  `shallForwardTouchEvent`, `touchEventPool`, `setLogTouchEventsEnabled`,
  `TouchEvent`, `ListTouchEvent`, plus proximity (`updateProximity`,
  `handleProximityStateChanged`). There is no DSI "touch" service; touch
  is internal to the HMI window.
- [V] Hard keys and the rotary knob come over DSI, from the RCC: interface
  `keypanel/DSIKeyPanel` (jxe) and `dsi.keypanel.DSIKeyPanel`
  (`EFS-SYS:eso/production/dsiadapter.json` registers it with
  `"instance":0`). fwservices.json reserves a fixed DSI thread "one fixed
  for DSIKeyPanel". jxe has `keyPressed`, `keyReleased`, `keyLongPressed`,
  `KeyEvent`, `hardkeyEventDecoded`, `scrollTypeRotaryChanged`,
  `set_scrollTypeRotary`, `requiredKeypanelList`, `KEYBOARDID_KBD_KEYPANEL`.
- [V] The key panel provider is on the RCC. RCC
  `rcc-ifs-root/usr/lib/factories/symlink.config` maps
  `libdsikeypanelproxy.so` to two UUIDs; RCC EFS strings
  `imp_mib_keypanel_devctrl_CMibSerialWorker_execute`,
  `imp_mib_vehicle_keypanel`, and the comment "Vehicle Domains (Car,
  Kombi, Keypanel)". The physical path is a serial worker: RCC has
  `/dev/serkeypanel` (`rcc-ifs-root/dev/serkeypanel`, a symlink that in
  this image points to `/dev/null`), and RCC runs several
  `devc-seromap` UART instances (`srv-starter.cfg`: /dev/ser2 at 9600,
  /dev/ser3, ser4, ser5). The MMX app-side proxy is
  `mmx1-app/eso/lib/factories/` (no dedicated keypanel proxy name there;
  the HMI talks to the RCC instance over comm/qnet).
- Not determined: exactly which RCC UART carries the keypanel, and the
  key-code encoding. The `/dev/serkeypanel -> /dev/null` link suggests the
  reference image wires it elsewhere at runtime.

## 6. USB

- [V] Two io-usb instances on MMX1, both EHCI, started by `start_drivers`
  in `EFS-SYS:boot/startup.sh` (and identically in
  `mmx1-app/root/bin-target/nvinit.sh`):
  `io-usb -c -d ehci-arc ioport=0xc5000100,irq=52` (default stack,
  `/dev/io-usb/io-usb`) and
  `io-usb -n /dev/io-usb/io-usb1 -d ehci-arc ioport=0xc5008100,irq=129`
  (`/dev/io-usb/io-usb1`). Port power is gated by GPIO
  `/dev/nvgpio/usb_pwr_0` and `usb_pwr_1` (set to 1 before the stacks
  start). The driver DLL is `devu-ehci-arc.so`.
- [V] The phone's USB-serial modems live on `io-usb1`: enum rules
  (`EFS-SYS:` char file) bind Telit/Cinterion to
  `devc-serusb -d path=/dev/io-usb/io-usb1`. Mass storage, iPod and MTP
  are on the default stack `io-usb`.
- [V] enum-devices runs the USB enumerator twice
  (`EFS-SYS:` common file: `enumerator(usb check_MS_desc)` and
  `enumerator(usb usbmgr_path=/dev/io-usb/io-usb1)`) and matches rules in
  `/etc/system/enum/devices/usb/*`. What claims a device:
  - mass storage (`.class=08`): `devb-umass` (`EFS-SYS:` mass file).
  - iPod (Apple HID / audio, `usr_spec_id=AppleIpod`, enum-usb.conf matches
    `vid=05AC,did=12*`): `drvrlimit ... io-fs-media -dipod` and
    `io-audio -dipod` (`EFS-SYS:` ipod file).
  - MTP (`mscomp=MTP`): `drvrlimit ... io-fs-media -dpfs`.
  - A no-match device only logs the unmatched USB vendor
    and nothing claims it (`EFS-SYS:` default file).
- [V] There is NO existing Android Auto / AOAP / accessory-mode client in
  the firmware. Grep across all six images for `18d1`, `0x18D1`, `AOAP`,
  `android accessory`, `android auto`, `CarPlay`, `iAP2` found nothing real:
  the single `18d1` hit is inside a DSI UUID in `lsd.jxe`
  (`...ae918d16a08a`), not a USB VID; the `AOAP` hits are substrings in
  unrelated binary data (io-blk.so, a font, a cert bundle). So a new
  libusbdi client that puts the phone into accessory mode (VID 18d1) would
  face no competing AA claimer. It would, however, compete with
  `devb-umass`/`io-fs-media`/`io-audio` for the phone BEFORE accessory mode:
  while the phone is in its normal mode it enumerates as MTP or mass
  storage and the enum rules above will bind it. A new client must grab the
  device (or send the AOAP control request) before, or instead of, those.
- [V] MirrorLink: the DSI interface `mirrorlink/DSIMirrorLink` and the
  `mirrorlink` domain with `always_ack` enabled exist in the HMI jxe and
  servicemgrmibhigh, but dsistartup.json binds no launcher app to the
  mirrorlink or exboxm domains, and there is no MirrorLink/RTP/UPnP-AV
  terminal-mode binary in the images. It is a declared-but-unpopulated
  domain in this build.
- [V] libusbdi is present for a new client: `mmx1-eifs/lib/libusbdi.so.2`,
  `mmx1-mifs-stage2/lib/libusbdi.so.2`,
  `mmx1-app/root/lib-target/libusbdi.so.2` (exports `usbd_connect`,
  `usbd_attach`, `usbd_device_descriptor`, ...). This is the same API the
  bench `devu-vaa` work targets.

## 7. Debug access on a production unit

- [V] The system EFS is a production image: `EFS-SYS:passwd` has
  records UID and GID 0 for root, with home `/root/` and shell `/bin/sh`,
  and UID 100 for `user`. `EFS-SYS:shadow` contains a DES crypt root
  password hash. The `nopasswd` file provides a passwordless root entry
  with UID and GID 0, selected by the mechanism below.
- [V] telnet and ftp daemons are built in and inetd starts them.
  `EFS-SYS:inetd.conf` configures telnet as a TCP stream service with
  `nowait`, running `/usr/sbin/telnetd` as root with argument `in.telnetd`. `start_network` runs `inetd` and `start_system_tools`
  runs it too; `ftpd` is present (`mmx1-eifs/usr/sbin/ftpd`,
  `mmx1-mifs-stage2/usr/sbin/ftpd`). `telnetd`, `ftpd`, `qconn` (the QNX
  remote debug agent, port 8000), `rshd` are all in the images.
- [V] A serial console runs on the main UART: `mmx1-eifs/etc/config/ttys`
  enables `/bin/login` on `ser1` with terminal type `vt100`; the emergency IFS boot script starts
  `devc-ser8250-tegra2 ... /dev/ser1` then login. The application boot
  keeps `/dev/ser1` at 115200 (startup scripts). So there is a login getty
  on the head unit's serial port.
- [V] qconn: `mmx1-eifs/usr/sbin/qconn` and
  `mmx1-app/armle/usr/sbin/qconn`; `start_system_tools`-era scripts and the
  emergency `nvinit.sh` run `qconn &`. The `/etc/services` entries include
  the pidin ports (557-561). pdebug is present
  (`mmx1-eifs/usr/bin/pdebug`).
- [V] Network reach to those daemons is gated by pf. `EFS-SYS:pf.conf`
  allows inbound TCP SYN packets on the debug interface `en0` and
  keeps connection state. The D-Link USB Ethernet adapter has vendor 2001
  and device 3c05 or 1a02. It uses 172.16.250.248 unless `/var/dhcp` is set. The WLAN interface `uap0` is firewalled to DHCP/DNS/
  UPnP only. So the documented debug entry is the USB ethernet dongle plus
  telnet/qconn, not WLAN.
- [V] SD/USB autorun hook: `mcd` watches removable media
  (`EFS-SYS:mcd.conf`) and runs a chain on insert:
  `[AUTORUN]` matches a file named `/autorun`, else `[SW_UPDATE]` matches
  `/metainfo2.txt`, else `[CHALLENGE]` matches
  `/mib_mmx_ultimate_challenge.txt`. The `autorunner` binary
  (`mmx1-mifs-stage2/sbin/autorunner`) spawns `/autorun` as a script via
  `/bin/sh` only after verifying `/autorun.sig` against a public key.
  The binary reports a missing or invalid signature. It refers to
  `/eso/bin/apps/showimage` and `/etc/autorunner/{fail,success}.png`.
  The autorun path requires a vendor signature.
- [V] The "challenge" unlock: `mmx1-mifs-stage2/sbin/challenge` (started by
  `start_system_tools` as `challenge -p 22111 -f`) runs a socket server on
  port 22111 and a file challenge off `/dev/mcd/CHALLENGE`
  (file `mib_mmx_ultimate_challenge.txt` on an SD card). It uses
  libtomcrypt/libtommath, reads `/dev/random`, and on success symlinks
  `/etc/nopasswd` over `/etc/passwd`. It reports when access is granted
  or when creation of the symlink fails. Public key `/ifs/challenge.pub`
  (`mmx1-mifs-stage2/ifs/challenge.pub`, 43 bytes). This is a
  vendor-key-gated root unlock, not an open shell.
- [V] An engineering/"green" menu runs arbitrary shell scripts without a
  signature once you are in the HMI: the `.esd` screens under
  `mmx1-app/eso/hmi/engdefs/` reference `/scripts/*.sh`
  (symlink `/scripts -> /mnt/app/eso/hmi/engdefs/scripts`), including
  `setMcdRw.sh`, `setSDWritable.sh`, `enableRemoteHMI.sh`,
  `activateDHCP.sh`, `activateDevelMode.sh`, `EBDevelMode.sh`. These run
  through the FIFO `/var/script.fifo`. Reaching this menu is a HMI
  interaction, not covered here.
- [V] The RCC is reachable from MMX over the internal link and its pf
  redirects debug ports from `en0` to the RCC (10.0.0.16): telnet
  (port 123 -> rcc:23), SMB (445), etc. (`EFS-SYS:pf.conf` rdr rules). RCC
  inetd.conf and telnetd are present.
- No undocumented backdoor was looked for or found; the above is what the
  shipped configuration offers.

## Design consequences (for a new native receiver process)

Display:
- [I] Feasible path: be a KD GUI client exactly like the eso apps. Link
  the vendor `mmx1-app/eso/lib/libdisplayinit.so` (6 small exports:
  `display_init`, `display_create_window`, `display_swap_buffers`,
  `display_treat_window_events`, `display_destroy_window`, `display_deinit`)
  or call libKD/libEGL directly, create a window whose caption is a
  displayable id, draw the decoded frame as a GL texture, swap. Then the
  running HMI must `declareContexts`/`switchContext` (via
  `DSIDisplayManagement`) to include that displayable, or a developer uses
  `DMRCClient -dc`/`-sc`/`-mv` to force it on screen. Confidence: the KD
  client mechanism is verified (loadandshowimage, dmminimal, coverflow all
  do it); that a NEW id the HMI does not know will ever be shown is the
  unknown.
- [I] Alternative, probably better for video: feed the H.264 to an OMX
  overlay renderer (`OMX.Nvidia.std.iv_renderer.overlay.yuv420`) or the
  TVMR flip-queue + KD stream path, so the picture lands on the hardware
  video layer the way io-media-nvidia's player does, instead of a GL
  texture. This avoids per-frame GL upload. Unknown whether the eso
  displaymanager must still assign the stream a displayable or layer.
  It reports failures to resolve stream settings.
- Single on-unit observation that settles it: run the shipped
  `dmminimal <displayableid> <sec>` (and `DMRCClient -gd`) on the unit and
  see which displayable id draws on screen without the HMI declaring it,
  and whether a second client can take a video layer while the HMI runs.

Decode:
- [V]/[I] Feasible: link `libnvomx.so`, `OMX_Init` + `OMX_GetHandle
  ("OMX.Nvidia.h264.decode")`, standard OMX IL. All entry points are
  exported, the AVP H.264 firmware is present, the ABI is soft-float v7
  (matches our target). Requires `/dev/nvavp` to exist, which means
  `devm-nvavp` must be running (it is, once the media stack is up). The
  render component choices are listed in section 3.
- Unknown: the exact NvMM/OMX buffer handshake to get decoded frames either
  to a displayable or to our own GL texture (the `usenvbuffer` extension).
  Single observation: trace `io-media-nvidia` playing a file on the unit
  with the OMX component names and buffer calls, or build a minimal
  `OMX_GetHandle("OMX.Nvidia.h264.decode")` probe and read its port
  definition.

Audio:
- [I] Feasible: open
  `libnvaudio.so` (needs only libc/libm), `nvaudio_pcm_open("MPL1")` for
  media and `"ANN1"` or `"ANN2"` for guidance, write 512-frame fragments of
  16-bit PCM at 48000 Hz. The shipped `nvaudio_play` is the template. Then
  request an audio connection from the audio manager so the RCC DSP routes
  it to the speakers (`MHIG-COMM-PROTOCOL.md` section 5.3).
- On a unit, `MPL1` refused the receiver, because the channel has an owner.
  The receiver now sends media to the stock mixer
  (`crates/aa-audio-mhig/STOCK-MEDIA-INTERNALS.md`).
- Unknowns: (1) whether the speech processes hold `ANN1`/`ANN2`/`MIC` while
  idle; (2) whether a write is audible without a granted audio connection.

Input:
- [I] A KD window gives no touch (section 5). Touch, keys and the knob come
  from the RCC `DSIKeyPanel` service over comm, or from the extension in the
  HMI.
- Unknowns: the key-code map, the coordinate range and which RCC endpoint
  serves the key panel. Observation: the DSIKeyPanel messages during a touch
  and a key press.

USB attach:
- [V]/[I] Feasible with libusbdi directly (same API as the bench
  `devu-vaa`). No existing AA claimer competes. The real contention is the
  phone's pre-accessory enumeration: `devb-umass` / `io-fs-media` (MTP) /
  `io-audio` (iPod) will bind a normal-mode phone through enum-devices. The
  new client must claim the device or issue the AOAP switch before those
  rules fire, e.g. by an enum-devices rule of its own, or by taking the
  device on the second stack. Unknown: whether enum-devices can be given a
  rule that routes a plugged phone to our process instead of devb-umass
  without editing the read-only `/mnt/system`. Single observation: plug the
  phone on the unit and read `enum-devices` output / `usb` tool listing to
  see what binds it and on which io-usb stack.

Boot/launch and storage:
- [V] The process and its libraries must live on a writable, persistent
  qnx6 partition (`/mnt/ota`, `/mnt/ols`, or an SD card), since `/mnt/app`
  and `/mnt/system` are read-only. Launch is either a line appended to
  `/mnt/system/etc/boot/startup.sh` (needs a writable remount of NOR, which
  the script itself does with `mount -ur`/`-uw`) or a `framework.json` proc
  entry with a servicemgr block. Both edit the read-only NOR system
  partition. Unknown: free space and the accepted way to persist an edit to
  `/mnt/system` across a firmware the user can reflash. Single observation:
  on the unit, `df` every mount and check whether `/mnt/system` can be
  remounted read-write and survives reboot.

Cross-cutting unknown: every "feasible" above assumes the new process runs
alongside the live eso stack. If instead the receiver is meant to replace
the HMI's screen/audio/input ownership while active, the clean seam is the
eso display manager (declare a context holding only our displayable) and the
entertainment manager (own the ENT source); both are DSI services we would
drive, not replace. Whether we may drive them as an unregistered client was
not determined from the firmware.
