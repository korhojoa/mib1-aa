# MU0407 stock media playback

## MPL1 ownership

MU0407 starts `io-media-nvidia -c /etc/iom.cfg -G mixer,verbose=0`.
The original efs-system image identifies that process as vital and gives
`/dev/io-media` as its registered path. The process contains the mixer
`CNvAudioTDM::Init` at 0x18cb0c and opens MPL1 at 0x18cb50. The mixer
retains its native channel handles until it shuts them down.

The receiver log from a unit shows
`deva-nvaudio: Failure @ line 394` followed by
`nvaudio_pcm_open(MPL1) failed`. In `deva-nvaudio`, the allocation
handler at 0x103f50 tests the channel index and owner. MPL1 is index 0,
so this failure shows an existing owner. The firmware names
`io-media-nvidia` as that stock owner. The driver log gives the refusal
and does not print the owner PID.

## Stock path and receiver graph

The stock `eso/bin/apps/media` imports the MME playback calls from
`libmme.so.1`. The shipped `mme_data.sql` in the efs-system image
configures zone 1 with audio output `mixer:MIX_MP1_O` and renderer
`/dev/io-media`. The `mme-generic` client contains the QNX io-media
graph functions. Its input, output and graph creation code lies at
0x1af780, 0x1afac4 and 0x1b0024. Those calls reach the existing
`io-media-nvidia` process. The stock trackplayer there contains a WAV
demuxer and a 16-bit PCM decoder.

The receiver creates its own named trackplayer graph and attaches
`mixer:MIX_MP1_O` for audio. It supplies the phone's 48 kHz stereo
samples in WAV blocks of up to 200 ms in RAM. If the route is active
when PCM input pauses, the writer submits any short block. On input EOF,
the reader has copied
the block into its buffers. The writer detaches that file, removes it
and attaches the next. The existing DSI audio service controls the
route. On focus loss or receiver exit, the writer stops and closes
its graph and removes its file. The graph is marked for removal when
its handle closes. Guidance and microphone use their existing paths.

The graph calls use the QNX 6.5 `iomedia` header types and the MU0407
client ABI. The graph event buffer has an eight-byte header and
eight-byte record alignment. The renderer reports input EOF and
playback completion separately. Each report carries its track ID.
The host checks use a modeled graph and inspect the supplied PCM
bytes and the track transitions.

## Physical MHIG check

Use one normal MHIG projection session with the existing audio mode
`AA_AUDIO=mhig` and its DSI routing enabled. Retain the unit's slog
before opening the projection. Record the stock media process
identity and its current playback state.

Start ordinary phone media and verify the DSI route becomes ready,
the receiver attaches `mixer:MIX_MP1_O`, and the renderer first reads
a track. Listen through multiple block transitions. Record any gap,
initial delay or queued audio after focus loss. Pause and resume the
phone, then return to the stock media page and verify its audio.
The receiver's private graph and its RAM files must be gone after
exit. Keep the existing stock process and its graph in service.

Native graph creation, audibility, the transition between WAV blocks
and cleanup on MU0407 require this run.

## Failure and teardown checks

The receiver attaches audio separately from picture output. A failed audio
device open or DSI route setup leaves the picture sink active. A busy graph
ends that playback attempt in the audio worker. The recorded 40-picture
stream produces the same frames before and after the busy response as it
does with audio off.

Stream stop clears pending PCM and drops the private graph and its input
file. Normal exit joins the worker. SIGTERM and SIGINT request normal USB
shutdown. A hard kill skips userspace cleanup and can leave the current WAV
until the unit restarts. The graph requests automatic destruction when its descriptor
closes. The native graph and file lifecycle still need a unit run.
