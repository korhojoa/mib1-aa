# MHIG HMI: what the Java HMI does around MirrorLink

Scope: MIB1 High (MHIG, Harman, Tegra 2, QNX 6.5.0), firmware
`MHIG_EU_VW_K1550_MU0407`, HMI image `mmx1-mifs-stage2/ifs/lsd.jxe`
(sha256 `7bba586c097f7183cef277603e88b2a689df9b764dfad140588b5d3054a713b0`,
44563154 bytes, 16347 ROM classes, HMI build string H15.17.1519).
Purpose: this document records how the MirrorLink menu entry, screen and
service contract of the HMI operate. The Android Auto entry uses these facts
(section 12).

Tags: [V] read directly from decompiled code or a config, class.method or
file cited. [I] inference, reasoning given. Decompiled paths are relative to
the extracted Java packages. `EFS-SYS:` denotes strings from
`MHIG_EU_VW_K1550_MU0407/MMX1/efs-sys/40/default/efs-system.img`. The cited
line numbers refer to the strings output.

## 0. Decompile: how it was made

The full image converted and decompiled.

Tooling: luka-dev/jxe2jar `3bae6e82` with local patches, and Vineflower
1.12.0. The converter used the `mmx1-mifs-stage2` and `mmx1-app` trees from
MHIG_EU_VW_K1550_MU0407.

Each conversion step ran with a timeout. The pipeline converted `lsd.jxe`,
verified with `-Xverify:all`, extracted the JCL, combined the classes with
the HMI libraries from `eso/hmi/lsd/{jars,hmi}`, un-inlined constants,
decompiled with Vineflower, and indexed constants and references. It also
ran `javap` on the base JAR. A separate run used jxe-to-jar 0.0.7 with
a 6 GiB Java heap and ran `javap` on its output to cross-check constants.

Results:

- The base JAR has 16347 classes. `-Xverify:all`: 1 VerifyError,
  17 NoClassDefFoundError; none of them is a class cited here
  (checked by name in section 11).
- The decompile has 15280 `.java` files (Vineflower; 1 stub fixed
  by the CFR fallback, 0 unresolved). 74 files have
  `mirrorlink` in their path.
- The bytecode listing has one `javap -c -p -s -constants` text per class.

Two more derived data sets:

- State machines. `mmx1-app/eso/hmi/lsd/res/statemachines.res` has the
  33-entry layout of `de.vw.mib.sm.internal.statemachine.
  StatemachinesResDataAccess` (triggers are HMI event ids, no slot table). The
  layout is different from the MIB2 layout. A reader for this layout, which is
  not in this repository, listed sub-statemachine 0 (activity 0 =
  `MainActivity`). The relative IT/TT/UT number is the `case` label in the
  generated `*Activity` class.
- View handlers. Each view's handler is its own one-class jxe in
  `mmx1-app/eso/hmi/lsd/Resources/skin<n>/viewhandler.zip` (766 entries:
  765 views + `CommonClasses.jxe`). Converted and decompiled so far:
  `Mdf10B5D` (main menu) for skin1, skin2, skin3, `Thd18482` (test mode HMI
  debug) and `CommonClasses` for skin1. The converter extracted each JXE
  from the skin's `viewhandler.zip`, used `jxe2jar.py` to create a JAR, and
  ran Vineflower 1.12.0 with the base JAR as an external class path.

Constant reliability: javap and Vineflower both read the same `base.jar`, so
they are not independent of the converter. The independent check is the second
reader (therubiksman/jxe_tools 0.0.7) and the raw image bytes
(`grep -a` for strings). Section 9 lists what was cross-checked.

## 1. The DSI MirrorLink contract

### 1.1 Identity

- [V] Java interface `org.dsi.ifc.mirrorlink.DSIMirrorLink`
  (`org/dsi/ifc/mirrorlink/DSIMirrorLink.java`), `VERSION = "2.4.2"`. Listener
  interface `org.dsi.ifc.mirrorlink.DSIMirrorLinkListener`.
- [V] comm-level identity, `de/esolutions/fw/comm/dsi/mirrorlink/DSIMirrorLink.java`
  and `impl/DSIMirrorLinkProxy.<init>`:
  - service (request direction) `IPL_COMM_UUID = "6f2df135-4f61-5352-b484-f4a042e8fd7c"`,
    `IPL_COMM_INTERFACE_KEY = "18f4d0a3-942f-55cf-8e29-b0f12bacae09"`,
    interface and module version `"2.4.2"`, interface name string
    `"dsi.mirrorlink.DSIMirrorLink"`.
  - reply (indication direction), `DSIMirrorLinkReply.java`:
    `IPL_COMM_UUID = "6fc7566e-a8c2-57e2-8cf0-22c0e333afe3"`,
    `IPL_COMM_INTERFACE_KEY = "e2b3d232-2727-5a7d-bba2-cb65c9f65240"`,
    version `"2.4.2"`; the HMI registers its reply service with a per-process
    counter as handle (`DSIMirrorLinkReplyService.nextDynamicHandle`, starts
    at 1).
  - The proxy is `new ServiceInstanceID(UUID, instance, INTERFACE_KEY,
    "dsi.mirrorlink.DSIMirrorLink")`; `instance` is the constructor argument
    of `DSIMirrorLinkProvider` (section 2).
- [V] No native stub or proxy library for these UUIDs ships: none of the 366
  `lib_<uuid>.so` files under the image trees carries one of the four UUIDs
  in its name, and the only file containing the service UUID is `lsd.jxe`
  (`find`, `grep -rla`).

### 1.2 Requests (HMI -> service)

Method id = the `short` passed to `Proxy.remoteCallMethod` in
`DSIMirrorLinkProxy`. Wire types are the serializer calls, in order.
`RT_` = the request-type constant of the Java interface (used in
`asyncException`).

| id | method | payload, in order | RT_ |
|---:|---|---|---:|
| 10 | requestClientCapabilities | optional ClientCapabilities | 1000 |
| 4 | requestAccessMode | int32 accessMode | 1001 |
| 13 | requestDayNightMode | int32 dayNightMode | 1002 |
| 24 | requestUsableViewport | int32 x, int32 y, int32 width, int32 height | 1003 |
| 11 | requestConnectDevice | int32 deviceID | 1004 |
| 14 | requestDisconnectDevice | int32 deviceID | 1005 |
| 17 | requestRotateScreen | int32 rotateDirection | 1006 |
| 8 | requestChangeOrientation | int32 orientation | 1007 |
| 20 | requestSoftKeyEvent | int32 softKey, int32 softKeyEvent | 1008 |
| 15 | requestLaunchApp | int32 appID | 1009 |
| 23 | requestTerminateApp | int32 appID | 1010 |
| 63 | requestStartSpeller | optional string | 1011 |
| 5 | requestAddSpellerChars | optional string | 1012 |
| 16 | requestRemoveSpellerChar | (none) | 1013 |
| 9 | requestClearSpeller | (none) | 1014 |
| 18 | requestSendString | optional string | 1016 |
| 7 | requestAudioOption | int32 audioOption | 1017 |
| 6 | requestAudioConnectionAudible | int32 audioConnection, bool audible | 1018 |
| 19 | requestSendTouchEvents | optional Event[] | 1019 |
| 12 | requestContextVisible | bool visible | 1020 |
| 61 | requestKeyboardMode | int32 keyboardMode | 1021 |
| 57 | requestAvailableApplicationsWindow | int32 startIndex, int32 count | 1022 |
| 59 | requestDisplayKeyboard | (none) | 1023 |
| 58 | requestDismissHMIKeyboard | (none) | 1024 |
| 60 | requestFactorySettings | (none) | 1025 |
| 62 | requestPhoneView | (none) | 1026 |
| 43 | setNotification(int[]) | optional int32 array of attribute ids | |
| 44 | setNotification(int) | int32 attribute id | |
| 42 | setNotification() | (none) | |
| 2 | clearNotification(int[]) | optional int32 array | |
| 3 | clearNotification(int) | int32 | |
| 1 | clearNotification() | (none) | |
| 56 | yySet | optional string, optional string | |

[V] all rows: `DSIMirrorLinkProxy.java`. Parameter NAMES in the table are
mine where the decompile has only `i, j`; types and order are [V]. [I] the
names for `requestAvailableApplicationsWindow` (start, count) come from its
use in `AppList`/`MirrorlinkAppListFetcher` (section 3).

### 1.3 Responses and attribute updates (service -> HMI)

Method id = the `case` in `DSIMirrorLinkReplyService.handleCallMethod`.
The last int32 of every `update*` is the attribute validity flag: the target
only acts when it is 1 (the `MirrorLinkTarget.dsiMirrorLinkUpdate*` handlers require the value 1).
The last int32 of every `response*` is a result code: 0 = OK
(`Constants.RESULTTYPE_OK`), all controller handlers test `== 0`.

| id | method | payload, in order | attr id |
|---:|---|---|---:|
| 0 | asyncException | int32 errorCode, optional string errorMsg, int32 requestType | |
| 28 | responseClientCapabilities | int32 result | |
| 25 | responseAccessMode | int32 accessMode, int32 result | |
| 31 | responseDayNightMode | int32 mode, int32 result | |
| 41 | responseUsableViewPort | int32 x, int32 y, int32 w, int32 h, int32 result | |
| 30 | responseContextVisible | bool visible, int32 result | |
| 29 | responseConnectDevice | int32 deviceID, int32 result | |
| 32 | responseDisconnectDevice | int32 deviceID, int32 result | |
| 34 | responseRotateScreen | int32 rotateDirection, int32 result | |
| 37 | responseSoftKeyEvent | int32 softKey, int32 event, int32 result | |
| 33 | responseLaunchApp | int32 appID, int32 result | |
| 40 | responseTerminateApp | int32 appID, int32 result | |
| 70 | responseSpellerResult | optional string, optional string, bool, int32 result | |
| 35 | responseSendString | int32 result | |
| 27 | responseAudioOption | int32 audioOption, int32 result | |
| 26 | responseAudioConnectionAudible | int32 audioConnection, bool audible, int32 result | |
| 36 | responseSendTouchEvents | int32 result | |
| 68 | responseKeyboardMode | int32 keyboardMode, int32 result | |
| 64 | responseAvailableApplicationsWindow | int32 startIndex, optional Application[], int32 result | |
| 66 | responseDisplayKeyboard | int32, int32 result | |
| 65 | responseDismissHMIKeyboard | int32 result | |
| 67 | responseFactorySettings | int32 result | |
| 69 | responsePhoneView | int32 result | |
| 72 | updateDiscoveredDevices | optional Device[], int32 valid | 1 |
| 48 | updateDeviceConnectionStatus | int32 deviceID, int32 connectionStatus, int32 valid | 3 |
| 49 | updateDeviceSoftKeys | optional int32 array, int32 valid | 4 |
| 45 | updateApplicationStatus | int32 appID, int32 runStatus, int32 appStatus, int32 valid | 5 |
| 51 | updateScreenOrientation | int32 orientation, int32 valid | 6 |
| 54 | updateShowKeyboard | int32 keyboardType, optional string text, int32 valid | 7 |
| 52 | updateScreenOrientationAvailable | bool, int32 valid | 8 |
| 53 | updateScreenRotationAvailable | bool, int32 valid | 9 |
| 46 | updateAudioConnectionRequested | int32 audioConnection, bool requested, int32 valid | 10 |
| 71 | updateAvailableApplicationsList | int32 listSize, int32 valid | 11 |
| 74 | updateSingleApplicationMode | bool, int32 valid | 12 |
| 73 | updatePhoneViewAvailable | bool, int32 valid | 13 |
| 75 | updateUncertifiedContent | bool, int32 valid | 14 |
| 55 | yyIndication | optional string, optional string | |

[V] ids and payloads: `DSIMirrorLinkReplyService.handleCallMethod`. [V]
attribute ids: `org/dsi/ifc/mirrorlink/DSIMirrorLink.java` `ATTR_*` and the
`getNotificationListenerIterator(n)` argument in each
`DSIMirrorLinkDispatcher.update*`. There is no attribute 2.
Every other method id on the reply side throws
a `MethodException` containing the invalid method ID.

### 1.4 Structures (wire order)

Every structure and every array is "optional": first a bool that is TRUE when
the value is NULL, then the fields. Arrays: bool isNull, int32 length, then the
elements, each again with its own isNull bool. [V] `impl/*Serializer.java`.

- `Event` (`EventSerializer`): int32 xPosition, int32 yPosition, int32 eventID,
  int32 pressureValue.
- `Device` (`DeviceSerializer`): int32 deviceID, optional string deviceName,
  int32 connectionMedium, optional string deviceAddress.
- `Application` (`ApplicationSerializer`): int32 appID, optional string
  appName, int32 appCategory, optional `ResourceLocator` appIcon
  (`de/esolutions/fw/comm/dsi/global/impl/ResourceLocatorSerializer`), int32
  certType, int32 notLaunchableReason.
- `ClientCapabilities` (`ClientCapabilitiesSerializer`): optional
  DisplayCapabilities, optional IconCapabilities, int32
  numberOfSimultaneousEvents.
- `DisplayCapabilities`: int32 screenWidthInPx, screenHeightInPx,
  screenWidthInMm, screenHeightInMm, screenPositionX, screenPositionY,
  displayDistanceToUser.
- `IconCapabilities`: int32 mimeType, iconWidth, iconHeight, colourDepth.

### 1.5 Constants (`org/dsi/ifc/mirrorlink/Constants.java`) [V]

- ACCESSMODE: NORMAL 0, RESTRICTED 1. DAYNIGHTMODE: DAY 0, NIGHT 1.
- AUDIOCONNECTION: ENT 0, PHONE 1, NAV 2, ANN 3, VOICE 4.
- AUDIOOPTION: AUTO 0, RTP 1, BT 2.
- RESULTTYPE: OK 0, BAD_APPID 1, UNAUTH_APP 2, LAUNCH_FAILED 3,
  RESOURCE_BUSY 4, DEVICE_LOCKED 5, INV_PROFILEID 6, UNKNOWN_STATUS 7,
  OP_FAILED 8, INV_ARG 9, ALREADY_CONNECTED 10, SESSION_TIMEOUT 11,
  DAP_REJECTED 12.
- DEVICESTATUS: OK 0, RESOURCE_BUSY 1, DEVICE_LOCKED 2, SCREEN_SAVER 3,
  NOT_SUPPORTED_MODE 4, DEVICE_ERROR 5, AUDIO_ERROR 6, VIDEO_ERROR 7,
  CONTENT_ATTEST_VIOLATION 8, UNKNOWN 9.
- APPRUNSTATUS: NOT_RUNNING 0, FOREGROUND 1, BACKGROUND 2,
  INVISIBLE_NOT_CERTIFIED 3.
- APPSTATUS: OK 0, RESOURCE_BUSY 1, NO_APP_RESPONSE 2, UNKNOWN 3,
  CONTENT_ATTEST_VIOLATION 4, TRUST_LEVEL_VIOLATION 5, ERROR 6.
- CONNECTIONMEDIUM: OTHER 0, USB 1, WLAN 2.
- CONNECTIONSTATUS: DISCONNECTED 0, CONNECTED 1.
- ROTATEDIRECTION: CCW 0, CW 1. SCREENORIENTATION: LANDSCAPE 0, PORTRAIT 1.
- EVENTPRESSURELEVEL: RELEASE 0, MAX 255.
- SOFTKEY (HMI keys): HOME 0, BACK 1, CONTEXT_SETUP 2. SOFTKEYEVENT: PRESS 0,
  RELEASE 1.
- SOFTKEY_DEVICE (phone keys, 0x30000200 + n): PHONE_CALL 0x30000200,
  PHONE_END 0x30000201, SOFT_LEFT 0x30000202, SOFT_MIDDLE 0x30000203,
  SOFT_RIGHT 0x30000204, APPLICATION 0x30000205, OK 0x30000206, DELETE
  0x30000207, ZOOM_IN 0x30000208, ZOOM_OUT 0x30000209, CLEAR 0x3000020A,
  FORWARD 0x3000020B, BACKWARD 0x3000020C, HOME 0x3000020D, SEARCH
  0x3000020E, MENU 0x3000020F.
- KEYBOARDTYPE: NONE 0, QWERTY_FREETEXT 1, QWERTY_MATCH 2, ITU_FREETEXT 3,
  ITU_MATCH 4. KEYBOARDMODE: HMI 0, NATIVE 1.
- CERTTYPE: NONE -1, BASIC 0, DRIVING 1.
- NOTLAUNCHABLEREASON: LAUNCHABLE 0, REGION 1, MISSING_DATA_SERVICE 2,
  DISPLAY_CLASS 4, CONTROL_ELEMENTS 8, BLACKLISTED 16, UNKNOWN 0x80000000.
- APPCATEGORY_*: the MirrorLink application categories (0x00010000 UI
  framework ... 0xFFFF0000 system); not used by the control flow below.

## Headline result (read this before sections 2 to 8)

In THIS firmware the HMI carries the complete MirrorLink ASL logic and DSI
client, but the product variant "HIGH_EU" leaves it switched off in four
independent places, each read directly from the code:

1. [V] The main-menu MirrorLink item is only in the list when the model
   datapool value `TESTMODE_MIRRORLINK` (24261) is true; the feature flag
   input is compiled to `false` (section 2.3).
2. [V] Releasing that item fires HMI event 3437, whose only consumer is an
   internal transition with an EMPTY action (section 3.1). There is no
   MirrorLink screen: of 765 views only two popups carry MirrorLink
   (section 3.2).
3. [V] The startup chain of variant HIGH_EU has no MirrorLink work unit, so
   the `MirrorLinkTarget` object is created but never activated and the DSI
   provider for `DSIMirrorLink` is never started (section 2.2).
4. [V] On a High unit the display context `{HMI 16, MIRRORLINK 56}` (context
   id 17) is not declared to the display manager (section 3.3).

So a native service that only implements the DSI contract of section 1 is
never looked up, never called and never shown by this HMI. Sections 3 to 7
describe what the ASL code does once it is active (that code is present and
complete), section 9 says what follows for the design.

## 2. Service lookup, absence, and the main-menu entry

### 2.1 How the HMI would find the service

- [V] ASL side: `MirrorLinkTarget.initializeDSI` calls
  `ServiceManager.dsiServiceLocator.getService(this, DSIMirrorLink.class)`.
  `DSIServiceLocator.getService(Target, Class)` uses instance 0
  (`this.getService(target, i, 0)`). The class name constant is
  `Classnames.DSI_MIRRORLINK = "org.dsi.ifc.mirrorlink.DSIMirrorLink"`; its
  type index is `RuntimeGeneratedConstants.MIRROR_LINK_S_IDX = 10` and
  `INST_NMBS[10] = 1` (one instance).
- [V] The target registers a response listener
  (`addResponseListener(..., DSIMirrorLinkListener.class, adapter)`), calls
  `setNotification(new int[]{1,3,4,5,6,7,8,9,10,11,12,13,14}, listener)`,
  adds itself as `DSIServiceStateListener` for the service, and subscribes to
  `DSIStartup` attribute 26 (`ATTR_DOMAINSTATUSMIRRORLINK`).
- [V] DSI adapter side: `de.esolutions.fw.dsi.admin.DSIAdmin.startService(
  String name, int instance)` builds the class names
  `de.esolutions.fw.dsi.mirrorlink.DSIMirrorLinkProvider` and
  `...DSIMirrorLinkDispatcher` from the interface name
  (`getGeneratedClassName`) and creates them by reflection. The provider
  creates `new DSIMirrorLinkProxy(instance, dispatcher)` = comm proxy to
  `ServiceInstanceID(6f2df135-..., instance, 18f4d0a3-...,
  "dsi.mirrorlink.DSIMirrorLink")`. The provider then waits for the comm
  connection and logs the wait.
- [V] `startService` for MirrorLink is only reachable through the startup
  work unit (`ContextInformationWorkUnit` state 3 ->
  `AslTargetStartup.startDSIs({10})` -> `ContextInfo.startDSIByIds` ->
  `ContextInfo.startDSI` -> `serviceadmin.startService(name, instance)`; the
  name is `RuntimeGeneratedConstants.SERVICE_TS_NS[id & 0xFF]`, and entry 10
  is `Classnames.DSI_MIRRORLINK`). `EFS-SYS:`
  `dsiadapter.json` (line 10935) lists exactly one early service,
  `org.dsi.ifc.keypanel.DSIKeyPanel` instance 0; MirrorLink is not in it.
- [V] When the service registers, `MirrorLinkTarget.registered(name, inst)`
  sets `_dsiMirrorLinkAvailable = true`, observes the language-change event
  and calls `MirrorLinkController.registered()`, which only publishes
  `MIRRORLINK_ACTIVE` (3548) from persistence. `unregistered()` clears the
  flag; `MirrorLinkController.unregistered()` is empty.
- [V] The first request is NOT sent on registration. `requestClientCapabilities`
  is sent by `MirrorLinkController.initializeDSI`, called from
  `handleAslApiSetIconCapability` (ASL event 1073744477), which the HMI state
  machine sends once at entry of top state S43 with width 32, height 32
  (`MainActivity.performStateEntryAction` case 43). Payload: display 800 x 480
  px, 172 x 103 mm, position 0,0, distance 300; icon mimeType 0, 32 x 32,
  colourDepth 8; numberOfSimultaneousEvents 10 (`MirrorLinkController.<init>`,
  `handleAslApiSetIconCapability`).
- Not determined: what the ASL DSI proxy (`DSIProxyInvocationHandler`) does
  with a request issued while the provider is not connected (queued, dropped
  or logged). Not read.

### 2.2 The startup variant: why none of 2.1 runs on this unit

- [V] `config/target/system.properties` (mmx1-app/eso/hmi/lsd): 
  `asltarget.excludemask = 14384` (= 8192 + 4096 + 2048 + 32 + 16).
  `ConfigurationManagerImplGenerated.getExcludedAslTargets` reads that key.
- The activator that this unit runs is NOT the one in the next item and in
  the `ASLBasicActivator` item below. [V]
  `mmx1-app/eso/hmi/lsd/config/target/bundles.properties` line 182:
  `Bundle.Activator.21 = de.vw.mib.asl.framework.internal.startupv7r.
  activators.ASLNonPreloadActivator`, bundle 21 in
  `Bundle.Startup.Managed.TARGET` (line 84). `ASLNonPreloadActivator.start` sets
  `nonPreloadActivatorWasStarted = true` and `highActivatorStarted = true`,
  then runs `new ASLPreloadActivator().start(context)` -> `preload` ->
  `preloadASLTargetsOnHighEso()`, where `MirrorLinkTarget` (8001) is created
  by `startTargetByNameOnHigh` when `(exludedAslTargets & 256) == 0`;
  `ASLHighEsolutionsActivator` and `ASLBasicActivator` are not named in
  bundles.properties. The conclusions of this section do not change.
- [V] `ASLHighEsolutionsActivator.start` sets
  `nonPreloadActivatorWasStarted = true`, `highActivatorStarted = true`.
  `StartupVariantDecisionMachine.start` then takes
  `isExcluded(2048) && isExcluded(4096) && isIncluded(2)` -> "VARIANT HIGH_EU
  loading..." -> `StartupVariantDefinition.buildHighFullEu_ESO_AndReturnInitialElement`.
- [V] That chain is: STARTUP_DSI, ROOT, READ_PERSISTENCE, EARLY_APPS, CODING,
  EARLY_CAR, DISPLAY, LSC, GET_LUM, AUDIO, TUNER_AMFM, TUNER_DAB, MEDIA_PLAYER,
  MEDIA_BROWSER, MEDIA_RECORDER, ADRESSBOOK, PHONE, MESSAGING, BAP, CAR,
  CAR_BATTERYMANAGER, MOBILITY_HORIZON, TESTMODE, SPEECH/TTS, NAV, SPEECH_ALL,
  FILEBROWSER, INFO, INFOTAINMENTREC, ONLINESERVICES, GOOGLE_EARTH(+STREETVIEW),
  SWDL, POST. No MirrorLink unit. `WORKUNIT_MIRRORLINK__HIGH_ESO` exists in
  `StartupWorkUnitPool` but no variant references it (grep over the whole
  decompile); only the `Std*_TS` and `Std*_DELPHI` builders chain
  `WORKUNIT_MIRRORLINK__STD_SOP2`.
- [V] What that unit would do (`StartupWorkUnitPool.WORKUNIT_MIRRORLINK__HIGH_ESO`
  = `ContextInformationWorkUnit({10}, {8001}, 27, 8, -1, name,
  {PersistenceNamespace.MIRRORLINK}, WORKUNIT_PHONE__HIGH_ESO, 0, 0)`): load
  the persistence namespace, `DSIStartup.startDomain(27, 8)` (domain
  MIRRORLINK to FULLY_OPERABLE), start DSI type 10 (`DSIMirrorLink`), then send
  event 106 to ASL target 8001.
- [V] `ASLBasicActivator` does instantiate
  `de.vw.mib.asl.internal.mirrorlink.target.MirrorLinkTarget`
  (`IdTarget.ASL_MIRROR_LINK_TARGET = 8001`) whenever bit 256 of the exclude
  mask is clear (it is). But an `AbstractASLHsmTarget` stays in
  `ASLHsmBaseStateInactive` until it receives event 106
  (`ASLHsmBaseStateInactive.handle`), and only then enters `StateIdle`, whose
  HSM_START (event 3) runs `MirrorLinkTarget.startup()`. Event 106 is sent by
  `AslTargetStartup.startASLTargetsAfterPersistenceWasChecked` for the target
  ids of a work unit only.
- [I] Therefore on this unit `MirrorLinkTarget.startup()` never runs: no DSI
  lookup, no notification registration, no reaction to the ASL MirrorLink
  events. Reasoning: the three [V] items above; no other sender of event 106
  to target 8001 was found (`grep 8001` over the framework: only the work
  units, the activator tables and the display external target). Not observed
  on a unit.
- [V] `EFS-SYS:dsistartup.json` (line 2995) enables `always_ack` for `mirrorlink` without a launcher, so a `startDomain(27, ..)` would be acknowledged by
  servicemgr without starting a process; `servicemgrmibhigh` has the strings
  `mirrorlink` and `listener_updateDomainStatusMirrorLink`.

### 2.3 The main-menu entry: exact condition

- [V] The main menu is view `MENU_DESKTOP_FLOWLIST_ID = 146`, view handler
  class `generated.de.vw.mib.view.internal.Mdf10B5D` in
  `Resources/skin<n>/viewhandler.zip!Mdf10B5D.jxe` (decompiled to
  the decompiled `Mdf10B5D` handlers for skins 1, 2 and 3). It has 16 list items;
  the MirrorLink one is clone master 15, list item target id 68605, button
  "ButtonMirrorlink".
- [V] Its `enabled` property is set by
  `Mdf10B5D.executeScript_TransformContainerFlowListEnabledScript`:
  `set_enabled(CommonScript.getBooleanToOut(6))` after
  `CommonScript.runScriptMenuDesktopFlowlistFeatFlags...(getBoolean(9056), true,
  true, getBoolean(7368), getBoolean(14445), false, false, false, false, false,
  getBoolean(24261))`. In `CommonScript` (lsd.jxe) output 6 is
  `arg10 || arg11`. arg10 is the literal `false`; arg11 is model datapool
  24261 = `ModelDataPoolIds.TESTMODE_MIRRORLINK`. Identical in skin1
  (Skin_ARAB), skin2 (Skin_SPORT) and skin3 (Skin_A).
- [V] `TESTMODE_MIRRORLINK` is toggled by HMI event 3346
  (`EID_LST_TESTMODE_HMI_DEBUG_MIRRORLINK_BUTTON_RELEASED`): sub-statemachine
  0, state S1432, internal transition 1903,
  `MainActivity.performInternalTransitionAction` case 1903:
  `setBoolean(TESTMODE_MIRRORLINK, !getBoolean(TESTMODE_MIRRORLINK))`. The
  button is in view `TESTMODE_HMI_DEBUG_ID = 703` (list entry "MIRRORLINK"
  with a checkbox, `Thd18482Id`).
- [V] A flow list lays out only enabled items:
  `FlowList.updateEnabledItemMapping` gives a layout slot only to items with
  `is_enabled()`. [I] So with the value false the entry is absent, not greyed.
  Reasoning: the mapping code, and the Video item is driven by the constant
  `false` (output 2) in the same script.
- [V] No coding or adaptation bit and no "device connected" attribute enters
  this condition. The feature flag `isMirrorLink`
  (`ConfigurationManagerGenerated.FEAT_IS_MIRROR_LINK = 34`) is `0` in
  `system.properties` `featureflags=` (character 34), and no code in lsd.jxe
  reads flag 34 (`grep FEAT_IS_MIRROR_LINK`: definition only). [I] The literal
  `false` at arg10 is that flag, resolved when the skin was generated.
- [V] Coding that the ASL controller does read (only once the target is
  active): `Coding.getUsbConfiguration()` bit 2 -> `_codingUSBModuleActive`,
  `Coding.isWlanModuleActive()`; their AND is published as
  `CONNECTIONTYPE_CODING_ACTIVE` (3550). They gate nothing else
  (`MirrorLinkController.handleServiceCodingValues`).

### 2.4 More facts about the main-menu entry

These facts are from the decompiled classes.

- A second main-menu view exists: 147 `MENU_DESKTOP_FLOWLIST_SKODA_ID`,
  handler `Mdfs10C0E`, decompiled for the three skins under
  the decompiled `Mdfs10C0E` handler for the selected skin. It passes `getBoolean(24261)`
  to a script that does not use that argument, and it fires 3437 from its
  MirrorLink item. Which of 146 and 147 a unit shows was not traced.
- Byte search of all 765 view handler jxe files of each skin for
  `sipush 24261`: `Mdf10B5D`, `Mdfs10C0E`, `Thd18482`, the same three in
  every skin. For `sipush 3437`: `Mdf10B5D`, `Mdfs10C0E` (and `CsssF505`,
  where it is an array index, not an event).
- The model datapool is one `ModelDataPoolImpl` per HMI start, its values
  loaded from `modeldatapool.res` in the constructor only; it is the service
  `de.vw.mib.datapool.ModelDatapool`. So the test-mode toggle is not kept
  over a restart (answers unknown 10.2 in part; not observed on a unit).
  `Mdf10B5D` observes 24261 and reruns the item script when it changes.
- [I] No ASL property id maps to model id 24261 (`asldatapool.res` holds
  four checked ASL-mapped model ids and not 24261). [I] The stock default of
  24261 is false; its value in `modeldatapool.res` was not decoded.
- The released item's event is a `ListItemEventImpl` created by
  `DefaultListItemController.fire_buttonReleased`; `Mdf10B5D.outEventFired`
  sets its id to 3437 and submits it with `ViewEventDispatcherImpl.
  submitEvent`. Every dequeued event is reported to the service registered
  as `de.vw.mib.event.internal.diag.EventTracer` (`AbstractDispatcher.
  dispatchEvent` -> `traceEvent(1)`); the stock registrant is the debug
  probe `EVENTDISPATCHER`. The Android Auto entry does not use this service.
- View handler classes are loaded parent-first (`JxeSkinClassLoader` ->
  `XIPClassLoader.loadClass` calls `super.loadClass` first). [I] So a
  prepended class of the same name would replace a view handler in all
  skins (the boot lookup itself is native and was not read).

## 3. The press, the screen, the display context

### 3.1 The press

- [V] Button release -> HMI event
  `EID_MENU_DESKTOP_FLOWLIST_LIST_ITEM_MIRROR_LINK_BUTTON_RELEASED = 3437`.
- [V] `statemachines.res`: the only transition triggered by 3437 is
  sub-statemachine 0 (activity 0 = `MainActivity`), state S328 (the main-menu
  state, which holds the 16 item events 3432..3447), internal transition 949.
- [V] `MainActivity.evalInternalTransitionGuard(949)`: default branch.
  `MainActivity.performInternalTransitionAction0900` case 949: bytecode target
  2498 is `goto_w 44935` (method end). The action is empty. Checked in the
  javap text because Vineflower prints the case inside a fall-through group.
  For comparison, case 944 (address book) is `createAndSubmitHMIEvent(2761)`.
- [V] So nothing is requested from any service on the press.

### 3.2 Screens that exist

- [V] View ids with MirrorLink: `PO_INFO_MIRRORLINK_CONNECTION_FOUND_ID = 481`
  (handler `Pimcf16954`) and `PO_ALERT_MIRRORLINK_CONNECTION_LOST_ID = 336`
  (handler `Pamcl1601A`), plus the menu item and the test-mode entry. 765
  view-id classes were listed; no device list, app list, app view or settings
  view for MirrorLink exists (the ASL lists for them do:
  `ASLMirrorlinkDeviceImpl`, `AppList`, `OpenAppList`, `SoftKeyList`).
- [V] Popups: top statemachine 253 (`PopupPoMirrorlinkConnectionFoundDynState`)
  opens when HMI event 512 (`EID_MIRRORLINK_CONNECTION_FOUND`) arrives AND
  `ASL_MIRRORLINK_IS_STARTUP_FINISHED` AND `SYSTEM_CURRENT_CONTEXT != 20`
  (`DynamicStatemachineTriggerImpl` case 253). Top statemachine 66 opens on
  event 513 (`EID_MIRRORLINK_CONNECTION_LOST`). The controller submits 512 /
  513 from `handleDsiApiUpdateDeviceConnectionStatus`.
- [V] Of the 33 MirrorLink ASL service events
  (`ASLMirrorlinkServiceConstants`) only `SET_ICON_CAPABILITY`
  (1073744477) is sent by any state machine activity in lsd.jxe (searched in
  decimal and hex). `ENTER_APP_MODE_VIEW`, `ENTER_MIRRORLINK_CONTEXT`,
  `SELECT_DEVICE`, `SELECT_APP_LIST`, `TOUCH_EVENT_GESTURE`,
  `SELECT_SOFT_BUTTON`, `CLOSE_MIRRORLINK` have a receiver (`StateIdle.handle`,
  registered in `ASLPhoneAPIImpl`) and no sender.

### 3.3 Displayable and context

- [V] `DISPLAYABLE_MIRRORLINK = 56` (`org.dsi.ifc.displaymanagement.Constants`,
  `CanvasModel`, `DisplayManager.DISPLAYBALE_MIRRORLINK`), `DISPLAYABLE_HMI =
  16`. Full list of displayable ids 15..57: `Constants.java`.
- [V] Contexts are declared by the HMI at power-on:
  `ASLDisplayManagementTarget.processPowerOn` ->
  `declareDisplayContexts()` -> `dsiDisplayManagement.declareContexts(
  DisplayContext[])`, each `new DisplayContext(id, int[] displayables)`.
  On a High unit (`ServiceManager.highActivatorStarted`), not Japan, the 15
  contexts are: 0 {16}, 1 {16,19}, 2 {16,27}, 3 {16,17}, 4 {16,52,19},
  5 {16,50,19}, 6 {16,22,19}, 7 {16,23,19}, 8 {16,43}, 9 {16,18}, 18 {16,51},
  19 {16,39}, 20 {16,50,39}, 21 {16,22,39}, 22 {16,23,39}.
- [V] Context 17 `{16, 56}` (`DC_HMI_MIRRORLINK_STD2`) is declared only in the
  branch `supplier == 2 || supplier == 3` (Technisat, Delphi), which is the
  `else` of the High branch.
- [V] How a context is chosen: views enable displayables
  (`enableDisplayable(id, 0)` between `beginDisplayContextSwitch` /
  `endDisplayContextSwitch`); `getDisplayContext(sorted ids)` returns the
  context whose list equals the enabled set, else warns "no display Context
  found" and falls back to 3 (if 17 is in the set), 1 (if 19), else 0. Then
  `dsiDisplayManagement.switchContext(id, 0, 0)`. With `{16, 56}` on this unit
  the result is context 0 (HMI only).
- [V] For displayable 56 the external display target forwards the widget's
  geometry to ASL target 8001: `setPosition` -> event 100005, `setDimension`
  -> 100009, `setScaleMode` -> 100010
  (`ASLDisplayManagementExternalTarget`). The controller collects position and
  dimension in `MirrorlinkViewPort` and, when both are present, sends
  `requestUsableViewport(x, y, width, height)` (`handleAslSetPosition`,
  `handleAslSetDimension`); scale mode is only traced.
- [V] What the ASL code expects before the content is visible: nothing is
  awaited. `ENTER_APP_MODE_VIEW` (1073744482) sends
  `requestContextVisible(true)`; `responseContextVisible` is only checked for
  result != 0 (warning). `LEAVE_APP_MODE_VIEW` sends
  `requestContextVisible(false)`. The display switch itself is the generic
  displayable mechanism above, not tied to any MirrorLink response.

### 3.4 Order of requests once the target is active (from the code)

1. [V] `startup()`: observers, coding request, persistence, `initializeDSI`
   (lookup + `setNotification`), ping to the system target (enables event 484).
2. [V] `SET_ICON_CAPABILITY` -> `requestClientCapabilities`.
3. [V] `responseClientCapabilities(0)` -> `requestChangeOrientation`,
   optionally `requestRotateScreen(1)`, `requestAudioOption`, connection type
   handling, `requestKeyboardMode`.
4. [V] `updateDiscoveredDevices(Device[], 1)`: device list model; if
   MirrorLink is active and the persisted last device is in the list ->
   `requestConnectDevice(deviceID)`. First call also ends "startup"
   (`STARTUP_FINISHED` 3854 = the popup precondition).
5. [V] `updateDeviceConnectionStatus(deviceID, 1, 1)` -> HMI event 512,
   device persisted; status 0 -> event 513.
6. [V] `updateAvailableApplicationsList(size, 1)` -> list size; the list
   fetcher calls `requestAvailableApplicationsWindow(start, count)`;
   `responseAvailableApplicationsWindow(start, Application[], 0)` fills it.
7. [V] `SELECT_APP_LIST(index)` -> `requestLaunchApp(appID)`;
   `responseLaunchApp(appID, 0)` adds it to the open-app list.

## 4. Touch

- [V] Touch is forwarded over DSI; the displayable's own window is not the
  input path in this design. `MirrorLinkController.handleAslApiTouchEventGesture(
  posX, posY, deltaX, deltaY, fingerDistance, fingerDistanceChange,
  gestureType)` (ASL event `TOUCH_EVENT_GESTURE` 1073744572, parameters P0..P6
  in that order) builds ONE `Event` and calls `requestSendTouchEvents(Event[1])`.
- [V] Gesture type constants (`ASLMirrorlinkSetter`,
  `AslConstInterface.MIRRORLINK_TOUCHEVENTGESTURE_PARAM_GESTURETYPE_CONST_*`):
  PRESSED 0, RELEASED 1, CLICKED 2, DRAGGED 3, ZOOMED 4.
- [V] Mapping in the controller:
  - PRESSED: `eventID = 1, x, y, pressureValue = 1`.
  - RELEASED: `eventID = 1, x, y, pressureValue = 0`.
  - CLICKED: `eventID = 1, x, y, pressureValue = 0` (a release only).
  - DRAGGED, ZOOMED: nothing is sent.
  - deltaX, deltaY, fingerDistance, fingerDistanceChange are not used.
- [V] Wire form of an event: int32 x, int32 y, int32 eventID, int32
  pressureValue (section 1.4). No pointer id beyond the constant `eventID = 1`,
  no timestamp, no action field: press/release is the pressure value
  (`EVENTPRESSURELEVEL_RELEASE = 0`, `_MAX = 255`; the HMI sends 1, not 255).
- [V] A second ASL event `TOUCH_EVENT` (1073744544: P0 x, P1 y, P2 gesture
  PRESSED 0 / RELEASED 1) is defined and pre-registered but `StateIdle.handle`
  has no case for it.
- [V] `responseSendTouchEvents(result)`: only a warning when result != 0.
- [V] In this firmware no view or state machine sends 1073744572
  (section 3.2). [I] In the variants that have the MirrorLink view, a touch
  area widget over the displayable raises it; coordinates would be in HMI
  screen pixels of that widget. Not verifiable here: that view is not in this
  image.

## 5. Keys

- [V] No hard key and no rotary event is forwarded to MirrorLink by the ASL
  MirrorLink code: `StateIdle.handle` has no key or rotary case and
  `MirrorLinkTarget.OBSERVED_EVENTS` is {41408, 40498, 40443, 40465, 4000015}.
- [V] The only key path is soft buttons drawn by the HMI:
  `SELECT_SOFT_BUTTON` (1073744566; P0 type, P1 gesture PRESSED 0 /
  RELEASED 1) -> `SoftKeyList.getDSITypeFromHMIType(type)` ->
  `requestSoftKeyEvent(dsiKey, gesture == 0 ? 0 : 1)` (0 = PRESS, 1 = RELEASE),
  sent only when the mapped key is > 0.
- [V] HMI soft button type -> DSI key (`SoftKeyList.getDSITypeFromHMIType`):
  1 DELETE 0x30000207, 2 HOME 0x3000020D, 3 MENU 0x3000020F, 4 APPLICATION
  0x30000205, 5 CLEAR 0x3000020A, 6 BACKWARD 0x3000020C, 7 OK 0x30000206,
  8 SEARCH 0x3000020E, 9 PHONE_CALL 0x30000200, 10 PHONE_END 0x30000201,
  11 SOFT_LEFT 0x30000202, 12 SOFT_MIDDLE 0x30000203, 13 SOFT_RIGHT
  0x30000204, 14 FORWARD 0x3000020B, 15 ZOOM_IN 0x30000208, 16 ZOOM_OUT
  0x30000209. Any other type: warning about an unknown soft key type, result 0,
  nothing sent.
- [V] Which soft buttons the HMI shows comes from the service:
  `updateDeviceSoftKeys(int[] keys, 1)` -> `SoftKeyList`.
- [V] `Constants.SOFTKEY_HOME 0 / SOFTKEY_BACK 1 / SOFTKEY_CONTEXT_SETUP 2`
  and the ASL events `PHONE_HOME_BUTTON_SELECTED` (1073744217),
  `PHONE_BACK_BUTTON_SELECTED` (1073744218) exist as constants only; no handler.
- [V] Text entry uses the HMI speller instead of key codes:
  `updateShowKeyboard(type, text, 1)` opens it, `requestStartSpeller`,
  `requestAddSpellerChars`, `requestRemoveSpellerChar`, `requestSendString`,
  `requestDismissHMIKeyboard`, `requestKeyboardMode(0 HMI / 1 NATIVE)`.

## 6. Audio

- [V] The service asks, the HMI grants. `updateAudioConnectionRequested(
  audioConnection, requested, 1)`: requested true ->
  `MirrorLinkController.requestAudioConnection(c)`, false ->
  `releaseAudioConnection(c)`.
- [V] MirrorLink audio connection -> audio manager connection label
  (`getAudioCLFromMirrorLinkAudioConnection`; names from
  `org.dsi.ifc.audio.Constants`): ENT 0 -> 240 `CL_ENT_AMP_MIRRORLINK`,
  PHONE 1 -> 241 `CL_ANN_AMP_MIRRORLINK_PHONE`, NAV 2 -> 242
  `CL_ANN_AMP_MIRRORLINK_NAV`, ANN 3 -> 244
  `CL_ANN_AMP_MIRRORLINK_ANNOUNCEMENT`, VOICE 4 -> 243
  `CL_ANN_AMP_MIRRORLINK_SDS`.
- [V] Request = ASL event `ASL_SOUND_SET_CONNECTION` (4000002) with int 0 =
  label, bool 1 = false, bool 2 = false, answer event 100003. Release =
  `ASL_SOUND_RELEASE_CONNECTION` (4000004), answer 100004; a release of label
  240 (ENT) is NOT sent (the `switch` skips 0 and 240).
- [V] Answer handling (`StateIdle` 100003 / 100004,
  `handleSoundSetAudioConnectionResponse`): on success ->
  `requestAudioConnectionAudible(mirrorLinkConnection, true)`; release success
  or `ASL_SOUND_AUDIO_CONNECTION_RELEASED` (4000015, the sound manager took
  the connection away) -> `requestAudioConnectionAudible(c, false)`.
  `responseAudioConnectionAudible` is only traced.
- [V] `ENTER_MIRRORLINK_CONTEXT` (1073744484) -> `requestAudioConnection(0)`
  (entertainment, label 240) without waiting for the service to ask.
  `LEAVE_MIRRORLINK_CONTEXT` (1073744485) only traces.
- [V] Audio option (a user setting, not routing):
  `SELECT_CURRENT_AUDIOSOURCE2` (1073744457) value BLUETOOTH 0 / MIRRORLINK 1
  / AUTO 2 (`MIRRORLINK_SELECTCURRENTAUDIOSOURCE_PARAM_SOURCE_CONST_*`) ->
  persisted -> `requestAudioOption`: 0 -> `AUDIOOPTION_BT 2`, 1 ->
  `AUDIOOPTION_RTP 1`, 2 -> `AUDIOOPTION_AUTO 0` (`setAudioOption`). Default 2.
- Not determined: whether the audio manager on the RCC of this unit knows
  labels 240..244 (the label constants are in the HMI; the RCC routing table
  was not read).

## 7. Leaving

- [V] Leaving the app view: `LEAVE_APP_MODE_VIEW` (1073744483) ->
  `PHONEVIEW_MODE_ACTIVE` false, `requestContextVisible(false)`. Nothing
  else; no disconnect, no audio release.
- [V] Explicit close: `CLOSE_MIRRORLINK` (1073744219) or switching MirrorLink
  off (`TOGGLE_MIRRORLINK_ACTIVATION` 1073744368 to false) ->
  `requestDisconnectDevice(connectedDeviceID)`.
  `CLOSE_ALL_OPEN_APPS` (1073744466) -> `requestTerminateApp(appID)` per open
  app; `SELECT_OPEN_APP_LIST(index)` -> `requestTerminateApp`.
- [V] Connection lost, reported by the service:
  `updateDeviceConnectionStatus(deviceID, 0, 1)` -> model update, HMI event
  513 (alert popup) unless a device switch is pending, persisted device
  cleared. A device that disappears from `updateDiscoveredDevices` while
  connected -> `requestDisconnectDevice`.
- [V] Home key: no MirrorLink-specific handling exists in the ASL code
  (section 5). [I] In a variant with the view, home leaves the view and the
  view's exit action would send `LEAVE_APP_MODE_VIEW`; not verifiable in this
  image.
- [V] Driving: system event 484 (video speed threshold, bool) ->
  `requestAccessMode(1 RESTRICTED / 0 NORMAL)`; day/night event 40465 ->
  `requestDayNightMode(0 DAY / 1 NIGHT)`.

## 8. efs-system.img: every MirrorLink mention

Search: `grep -n -i "mirrorlink\|terminalmode"` over the 16884-line strings
dump.

- [V] Exactly one hit, line 2995: `"mirrorlink":{"always_ack":true}` in
  `dsistartup.json`'s domain map (next to `"exboxm":{"always_ack":true}`,
  line 2992). No `"launcher"`.
- [V] No process entry: `framework.json` `"procs"` has no MirrorLink process
  (ids listed in MHIG-SINK-PATHS.md section 1).
- [V] No DSI registration: `dsiadapter.json` lists only
  `org.dsi.ifc.keypanel.DSIKeyPanel` instance 0. The trace-entity name table
  (lines 4961..4994) lists `dsi.exboxm.DSIExBoxM` and 30 other `dsi.*` names
  but no `dsi.mirrorlink.*`.
- [V] No port, UUID or instance number for MirrorLink anywhere in the image.
  `dsiagentmapping.json` (line 10934) is `"*" : [200, 500]`.
- Only the `/40/` image was read; `/60/` was not.

## 9. What a native service must do

Given sections 2 and 3, implementing the DSI service alone achieves nothing
on this firmware. Two separate pieces of work exist; the first is a
precondition for the second.

A. Make the HMI use MirrorLink at all (HMI-side change, Java). Each item is
   one of the four switches in the headline:
   1. Activate target 8001 and start DSI type 10: the HIGH_EU chain needs the
      `WORKUNIT_MIRRORLINK__HIGH_ESO` unit (it is already defined), i.e. a
      change in `StartupVariantDefinition.buildHighFullEu_ESO_...`.
   2. Declare a context containing 56 on High: a change in
      `ASLDisplayManagementTarget.declareDisplayContexts` (array size 15 -> 16
      plus `new DisplayContext(17, {16, 56})`), and `getLayerForContext(17)`
      already returns layer 0.
   3. Give the main-menu press an effect: internal transition 949 is empty;
      there is no MirrorLink view or state to go to in this image.
   4. Show the item: `TESTMODE_MIRRORLINK` true (test mode toggle) is enough.
   [V] `lsd.sh` starts the VM with `-Xbootclasspath/a:/ifs/lsd.jxe:...:
   <MIBTestDebug jar>:...:GEM.jar` and `-jxe /ifs/lsd.jxe`. [I] A jar appended
   there can add classes but cannot replace a class of lsd.jxe (append order);
   replacing needs a rebuilt lsd.jxe or a prepended class path. Not tested.

B. The service itself, once A exists:
   1. Register on the eso comm broker as service UUID
      `6f2df135-4f61-5352-b484-f4a042e8fd7c`, instance 0, interface key
      `18f4d0a3-942f-55cf-8e29-b0f12bacae09`, name
      `dsi.mirrorlink.DSIMirrorLink`, version 2.4.2; accept the HMI's reply
      interface `6fc7566e-a8c2-57e2-8cf0-22c0e333afe3`.
   2. Accept `setNotification(int[])` (method 43) for attributes
      1,3..14 and send the current value of each with validity 1.
   3. Answer `requestClientCapabilities` (10) with
      `responseClientCapabilities(0)` (28).
   4. Publish one device: `updateDiscoveredDevices([Device{id, name,
      medium 1 USB, address}], 1)` (72); on `requestConnectDevice(id)` (11)
      answer `responseConnectDevice(id, 0)` (29) and
      `updateDeviceConnectionStatus(id, 1, 1)` (48).
   5. `updateAvailableApplicationsList(n, 1)` (71) and answer
      `requestAvailableApplicationsWindow(start, count)` (57) with
      `responseAvailableApplicationsWindow(start, Application[], 0)` (64);
      `certType` must be 0 (BASIC) when parked and 1 (DRIVING) when driving
      for `CURRENT_SELECTED_APP` to become true
      (`handleDsiApiResponseLaunchApp`). Answer `requestLaunchApp(appID)` (15)
      with `responseLaunchApp(appID, 0)` (33).
   6. Honour `requestContextVisible(bool)` (12) as "draw / stop drawing
      displayable 56" and `requestUsableViewport(x, y, w, h)` (24) as the
      target rectangle; answer 30 and 41 with result 0.
   7. Take touch from `requestSendTouchEvents` (19): one event per call,
      pressure 1 = down, 0 = up, no move events; answer 36 with 0.
   8. Audio: send `updateAudioConnectionRequested(0, true, 1)` (46) to ask for
      the entertainment channel; start playing on
      `requestAudioConnectionAudible(0, true)` (6), stop on `(0, false)`;
      answer 26.
   9. Answer every other request with its response and result 0 so no
      warning path runs: 4->25, 13->31, 14->32 (+ status 0 update), 17->34,
      20->37, 23->40, 7->27, 61->68, 59->66, 58->65, 60->67, 62->69,
      18->35.

[I] Because A.3 has no existing screen to reuse, the cheaper designs keep the
HMI out of the loop: the receiver draws its own KD window (MHIG-SINK-PATHS.md
section 2) and is put on screen through the display manager directly, with
its own input. That statement is a design inference from the facts above, not
something read from code.

## 10. Unknowns and the on-unit observation that settles each

1. Is `MirrorLinkTarget` really inactive on the vehicle (2.2 is [I])?
   Observation: at boot the HMI trace identifies the `HIGH_EU` variant
   and lists the V7R work units (`ContextInformationWorkUnit`). Check for the
   absence of a `MirrorLinkTarget.startup` trace (trace level for classifier
   0x800000 / sub 1024 must be on).
2. Does the main-menu item appear after the test-mode toggle, and is the
   toggle kept over a restart? Observation: open test mode -> HMI debug ->
   "MIRRORLINK" checkbox, go to the main menu, then reboot and look again.
   (Whether model datapool 24261 is persisted was not read.)
3. Does the display manager draw displayable 56 when no declared context
   holds it? Observation: `DMRCClient -gcs`, then `DMRCClient -dc 17 16 56`
   and `-sc 17` with a KD client whose caption is 56 (`dmminimal 56 30`).
4. What the ASL DSI proxy does with requests while the provider is
   disconnected (2.1). Settle by reading `DSIProxyInvocationHandler` /
   `DSIProxyTarget`; no unit needed.
5. The eso comm wire protocol a non-eso process must speak to register a
   service with the broker (framework proc 100, TCP 21100). Not derived here.
   The Java side is `de.esolutions.fw.comm.core.*` / `comm.agent.*` in the
   decompile; the native side is `mmx1-mifs-stage2/eso/lib/libcomm.so`,
   `libdsicommon.so`, `libservmngt.so`. Observation that helps: a capture of
   the HMI <-> broker TCP stream on the unit while a known DSI service
   registers.
6. Whether the RCC audio manager routes labels 240..244 (section 6).
   Observation: with the target active, the answer event 100003 result for
   `ASL_SOUND_SET_CONNECTION(240)`; or read the RCC audio configuration.
7. `/60/` variant of efs-system.img (board revision >= 600): not read.

## 11. Cross-checks done on constants

- Second reader (therubiksman/jxe_tools 0.0.7) against the
  primary bytecode listing, `static final` lines: 0 differences in
  `org.dsi.ifc.mirrorlink.DSIMirrorLink` (62), `.Constants` (143), comm
  `DSIMirrorLink` and `DSIMirrorLinkReply` (UUID strings),
  `org.dsi.ifc.displaymanagement.Constants` (55), `org.dsi.ifc.audio.Constants`
  (196), `ASLMirrorlinkServiceConstants` (34), `IdTarget` (247),
  `org.dsi.ifc.startup.DSIStartup` (70), `EventMap` (4096), `ModelDataPoolIds`
  (2336).
- Pushed constants and switch keys in method bodies, same two readers: 0
  differences in `DSIMirrorLinkProxy` (method ids), `DSIMirrorLinkReplyService`,
  `MirrorLinkController`, `MirrorLinkTarget`, `StateIdle`,
  `ASLDisplayManagementExternalTarget`, `StartupWorkUnitPool`,
  `StartupVariantDecisionMachine`, `CommonScript`, `RuntimeGeneratedConstants`;
  `ASLDisplayManagementTarget.declareDisplayContexts` constant sequence has
  the same md5 in both.
- Raw image: the service UUID string occurs in `lsd.jxe` and in no other file
  of the image trees (`grep -rla`).
- Bytecode over decompiler: internal transition 949 (section 3.1).
- `-Xverify:all`: the one VerifyError is
  `de.vw.mib.view.internal.ViewCompositorImpl.printFrameSamples` (a float
  constant); the 17 NoClassDefFoundError are classes with supertypes outside
  the image (BCEL and similar). None is cited in this document.
- Not cross-checked against a second reader: the three skin view handlers
  (`Mdf10B5D`), read with the primary converter only; the three skins agree
  with each other.

## 12. The Android Auto entry

The entry shows the text **Android Auto** and a logo. It uses the MirrorLink
item of the main menu, which the unit does not show without the extension.

[V] In the skin 1 `Mdf10B5D.initTransformContainerFlowListListItemMirrorLinkCloneData`
method, `SettingName` is initialized using `getI18nString(789)` (line 6761).
The icon has a separate `StaticImage` named `Icon` (line 6698), used by
`ButtonMirrorlink` through the native button image configuration. Therefore
label and icon are separate inputs.

[V] Two apparent observation APIs cannot supply an additive event hook:

- `generated/de/vw/mib/sm/internal/StatemachineDiagnoseImpl.java:7` implements
  `addSMDiagnoseListener` as an empty method. Its state queries return zero,
  minus one or false. The matching listener implementation is also empty.
- `de/vw/mib/repaint/internal/RepaintManagerImpl.java:111` and
  `InvokerRepaintManagerImpl.java:47` assign a single repaint handler.
  Registering another handler would replace it. They are not listener lists.

[V] Native widgets do support additive listeners:
`WidgetController.addOutEventFiredListener` and its matching remove method,
and `View.addViewChangedListener` (line 369). `View.activate` calls
`fireViewEntered(null, this)` and `deActivate` calls
`fireViewLeft(this, null)` (lines 180 and 191). These callbacks do not identify
the next view. The menu makes clones of its items, so a listener on one
controller is not sufficient.

The extension adds its own release listener to the controller of the
MirrorLink item. It does not replace the controller, the view handler, the
event tracer or the repaint handler. When the receiver disconnects, the
extension puts back the caption and the image.

[V] The icon is `ButtonModel.imagesState` with its `imageStateRef`.
`AbstractButtonModel.imagesForeground` has no target in this view. The HMI
loads a PNG file through `img_codec_png.so`, which is in
`mmx1-app/armle/lib/dll`. Without that codec, the loader reports an
`IOException` that refers to memory. The logo file is a transparent canvas of
136 by 136 pixels, with the logo in an area of 64 by 64 at x=36, y=10. A
larger logo goes out of the bottom of the tile.

The receiver makes the entry with `AA_MENU_ENTRY=1`, `AA_UNIT=1`,
`AA_HMI_FEED=127.0.0.1:5310` and `AA_SCREEN=64`. The screen number is the
number of the receiver window. The receiver sends
`app register 1 android-auto 64 800 480` on a separate connection. When the
connection stops, the extension removes the entry. The extension also needs
`lsdextender.androidauto.entry.enabled=true` and
`lsdextender.androidauto.entry.icon` with the full path of the logo file.

The MHIG HMI ran on the Raspberry Pi bench with this extension. It showed the
caption and the logo, and a press on the entry got to the receiver. The entry
has not run on a unit. The bench does not have the display manager of the
unit, so the change to the receiver window and back is not tested.
