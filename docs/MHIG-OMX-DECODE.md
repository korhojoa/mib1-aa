# MHIG hardware H.264 decode through OpenMAX IL (libnvomx.so)

Source: static analysis of firmware MHIG_EU_VW_K1550_MU0407.
The client from this analysis is `crates/aa-video-omx`. It ran on the unit
with a phone. It decoded 298 pictures from 300 units with zero errors and a
mean decode and output time of 6889 microseconds.

Tags: [V] read from the cited disassembly or data dump. [I] inference, with
the reasoning given. Addresses are link-time virtual addresses of
`mmx1-app/root/lib-target/libnvomx.so`.

Read `MHIG-SINK-PATHS.md` section 3 first (exports, component names, the
`/dev/nvavp` precondition, the shipped player's use of the decoder).

## 0. Tools

The firmware library is the input. These commands make the listings:

    LIB=mmx1-app/root/lib-target/libnvomx.so
    arm-none-eabi-objdump -d "$LIB"
    readelf --dyn-syms -W "$LIB"
    strings -t x "$LIB"
    objdump -s -j .data "$LIB"

The GOT base is 0x2a1c8. PC-relative literals refer to it.

## 1. IL version

- [V] The library keeps one version word in `.data` at 0x2a490: bytes
  `01 01 00 00`, that is nVersionMajor 1, nVersionMinor 1, nRevision 0,
  nStep 0 (IL 1.1.0.0). Its port setup routines load it through GOT slot
  0x2a3fc and store it as the nVersion of the structures they fill
  (0xb5c4..0xb5e0, 0xb6e8..0xb708).
- [I] The client uses the same word in every structure it passes. Whether
  the component rejects another version was not traced.

## 2. Structure layout

- [V] OMX_PARAM_PORTDEFINITIONTYPE is 96 bytes (the store at 0xb5bc..0xb5c0 writes 96 to nSize): the IL 1.1 layout with the video format at
  offset 40 and eColorFormat at offset 80 (0xb62c and 0x18294 store into the
  field at that offset of a port record whose nSize is at +4).
- [V] OMX_BUFFERHEADERTYPE has the 64-bit nTimeStamp at offset 56 (nine
  `ldrd`/`strd` at #56, none at #52, e.g. 0x8e60, 0xd908, 0x11ea4) and nFlags
  at offset 64 (the end-of-stream test at 0x103f4 reads offset 64 and tests bit 0). That is the standard layout with the timestamp aligned to 8:
  nSize 0, nVersion 4, pBuffer 8, nAllocLen 12, nFilledLen 16, nOffset 20,
  pAppPrivate 24, pPlatformPrivate 28, pInputPortPrivate 32,
  pOutputPortPrivate 36, hMarkTargetComponent 40, pMarkData 44, nTickCount
  48, (pad) 52, nTimeStamp 56, nFlags 64, nOutputPortIndex 68,
  nInputPortIndex 72; 80 bytes.
- [V] ABI: soft-float calling convention (`MHIG-SINK-PATHS.md` section 3).

## 3. The H.264 decoder component

- [V] `OMX.Nvidia.h264.decode` is created by the routine at 0x18830 (the one
  at 0x18730 is `OMX.Nvidia.h264ext.decode`, same body). It calls the shared
  video decoder setup at 0x18090 with the block name `BlockH264Dec`, then
  sets up port 0 through 0xb54c with coding type 7 (OMX_VIDEO_CodingAVC),
  10 buffers, and 0x8b38 with 307200 bytes per buffer (0x188d0..0x188e4),
  and the role `video_decoder.avc`.
- [V] Port 1 (the port record at +432 of the component's port array) is set
  up in 0x18090: 0xb54c with 4 buffers, then eColorFormat = 19
  (OMX_COLOR_FormatYUV420Planar) at 0x1828c..0x18294, then 0x8b38 with
  0x70800 = 460800 bytes per buffer (640 x 480 x 1.5).
- [I] The output buffers are plain planar YUV 4:2:0 in memory the client can
  read, as long as the client does not set `OMX.Nvidia.index.config.
  usenvbuffer` (0x2776c), which the shipped player sets to get NvMM
  surfaces for its own renderer. Reasoning: the default colour format is a
  standard planar one and the buffer size is that of a planar frame; the
  nvbuffer path is an opt-in extension. In the unit run,
  the client read the buffers as planar pixels and reported no errors.
- [I] The default output size is 640x480; an 800x480 stream needs a larger
  buffer, so a port-settings-changed event on port 1 is expected before the
  first picture unless the client sets the size first. The client sets
  800x480 on both ports before it leaves the Loaded state and still handles
  the event.
- [I] Input framing: Annex B with start codes, one access unit per buffer
  with OMX_BUFFERFLAG_ENDOFFRAME, the codec configuration in a buffer of its
  own with OMX_BUFFERFLAG_CODECCONFIG. Reasoning: the decoder declares the
  MIME type `video/H264` (string at 0x27c7c) and the IL convention; the
  framing check inside the decoder block was not traced.

## 4. Open points

- The receiver writes `[video] omx:` lines for OMX_GetHandle, the port
  definitions and each state change. Read these lines when the decoder fails.
- If the picture is incorrect while the receiver counts pictures, use the
  software decoder (`AA_VIDEO_DECODE=software`) and report the firmware
  version.
- It is not known if the stock media player prevents a second decoder. In
  that condition, OMX_GetHandle or the change to Idle fails with a code in
  the log.
