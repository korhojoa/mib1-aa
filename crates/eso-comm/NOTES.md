# eso-comm: notes on the specification, the vectors and the choices made

Specification: `docs/MHIG-COMM-PROTOCOL.md`. Vectors:
`tests/data/` (see the README there). Rule used: where the specification
and a vendor-PRODUCED vector differ, the vector wins. Section numbers below
are the specification's.

Nothing in this crate was run against a unit.

## 1. Specification against vectors

No vendor-produced vector contradicts the specification's layouts. All 84
`.hex` vectors and both transcripts are reproduced byte for byte from the
layouts of sections 2, 3 and 4 and the tables of section 5, with no
correction.

Points where a vector and the text do not line up, none of them a layout
difference:

- `call-displaymanagement-setopacity` carries opacity 255. Section 5.2.5
  says the HMI sends a percentage, 0 to 100. The vector shows the encoding
  of an int32 argument, not a value the HMI sends; the client passes the
  caller's number through.
- `msg-create-rrstub-keypanel` names proxy id 1 with reply stub id 0, and
  the `call-*` and `note-*` vectors use stub ids 9, 3, 6, 4, 2 and 0, 1, 2.
  These are values the harness set by hand. In a real
  run the ids come from the lowest-free pools (3.3): in the end-to-end test
  the same attach, made after the broker link, uses proxy 1 and reply stub 1
  (stub 0 is the stub the broker created for the Agent instance).
- `MANIFEST.tsv` has no line for `transcript-two-agents.txt` (it lists the
  broker transcript only). `tests/data/README.md` describes the file.
- In `transcript-two-agents.txt` the `replyProxyID` of `RRSTUB_CREATED` is 0
  and so is the proxy id, so the run cannot show that the Java service
  repeats the proxy id there (3.3 has it from the code; `msg-rrstub-created`
  has 1 and 1). The client stores the value for diagnosis and uses it for
  nothing.
- `transcript-broker-link.txt`: the order of the frames after the handshake
  is the harness's (taken from 3.2), not a running broker's. Two of the
  client's frames there have no fixed order in the protocol: the
  `STUB_CREATED` answer to the broker's `CREATE_STUB` (sent by the reader
  thread) and the first `lookupService` (sent by the caller). The replay
  test sends the lookup after the answer is on the wire, to get the recorded
  order.

## 2. Where the specification is silent or inferred, and what the crate does

Each of these is a parameter or a documented choice in the code.

| Topic | Specification | Choice |
|-------|---------------|--------|
| Bytes after the last field of a message of types 0 to 13 | not stated | `Message::decode` reports an error. After the handshake the link skips such a message with a trace line (the frame boundary is intact); in the handshake it is an error. |
| Bytes after the last argument of a reply | not stated (the harness only says the vendor decoder left none over) | The typed decoders refuse the call (`DeliveryError::Malformed`); the link drops it with a trace line. A longer reply would mean another method table than the one of this unit. |
| A message that is too short | not stated | As above: skipped with a trace line after the handshake. |
| Serializer byte other than 1 in `ANNOUNCE_FEATURE` | the vendor connector echoes it without comparing (2.3) | `LinkOptions::require_big_endian_peer`, default true: the handshake fails before `SET_FEATURE`. With false the byte is echoed as the vendor does; arguments are still big-endian. |
| `PROXY_ALIVE` toward a native service | Java always sends it; native default "disabled"; effect unknown (3.3, 8 item 5) | `LinkOptions::send_proxy_alive`, default true (copy the HMI). |
| `replyProxyID` of `RRSTUB_CREATED` | unknown for a native service | Stored, exposed as `Attachment::reply_proxy_id`, never used. |
| Reply handle | counter per process and interface, first value 1; the HMI's proxies are expected to use 2 (3.1) | One counter per reply interface in `LocalAgent`, first value 1; `LocalAgent::set_next_reply_counter` sets another start. |
| Maximum frame length | the vendor rejects only bit 31 (2.1) | `LinkOptions::max_frame_len`, default 1 MiB, so that a corrupted length cannot make the reader allocate 2 GiB. |
| Wait for the answer to a stub creation | no limit in the protocol | `LinkOptions::attach_timeout`, default 5 s. After a timeout the ids stay reserved until the late answer or the end of the link; a late `STUB_CREATED` / `RRSTUB_CREATED` is answered with `DESTROY_STUB`. |
| `CREATE_STUB` / `CREATE_RRSTUB` from the peer for an instance this side does not host | the Java agent answers `STUB_FAILED` code 8 (2.2) | Same: code 8. This side never hosts an instance with a reply interface. |
| `DESTROY_STUB` from the peer for one of this side's reply stubs | not stated | Ignored with a trace line; only stubs the peer created are released by it. |
| `DROP` and the master rule (1.4) | only matters when two connections exist between a pair | This client never accepts connections. `DROP` in the handshake is `HandshakeError::Dropped`; after the handshake it is ignored with a trace line. |
| `agentUpdate` with a higher epoch than the one of an open link | the vendor agent shuts that connection down (1.4) | Not acted on. `BrokerEvent::Agent` carries it; the caller compares with `Link::peer().agent_epoch` and decides. |
| Lookup answered "not registered" | the vendor agent repeats it up to 10 times on its 5 s timer (3.2) | `BrokerClient::locate` returns `LookupError::NotRegistered` at once; the caller decides whether to ask again. |
| Reconnection | done above the connection layer in the vendor agent (1.4) | Not done. `LinkReader::run` returns why the link ended; the caller opens a new link. |
| `registerService` for the Agent instance and for reply instances | the Java agent sends them after `announce` (3.2 step 5); nothing read needs them | NOT sent by `BrokerClient::start`. `BrokerClient::register_service` sends one on request; the probe has `--register`. Whether a native broker or service needs them is not known. |
| Instance id with an absent interface key | only the complete 49-byte form is given (3.2) | Reader accepts a null key blob and a null byte array inside the blob (struct rules of 4.5); writer sends a null key blob. No vector. |
| UTF-16 and UTF-32 strings | reader rule inferred (4.3); never sent by the vendor | Decoded with "byte-order mark decides, else big-endian". Ill-formed input of any encoding becomes U+FFFD instead of an error; that the vendor reader does the same is an inference from the Java `String` constructor it calls. Strings are always written as UTF-8. |
| Order of events of different attachments on one link | the vendor guarantees order per service instance only (3.6) | Stronger: all sinks of a link run on its one reader thread in arrival order. |
| TCP socket options | Java: `SO_KEEPALIVE`, read timeout 2000 ms that is ignored (1.2) | No keep-alive (not reachable from `std` without `unsafe` or a dependency), no read timeout, `TCP_NODELAY` set. None changes the byte stream. |
| Open flags of `/dev/eso/<peer>` | Java opens with create; the specification advises against it (1.2) | Read and write, no create. |
| A 0-byte read on `/dev/eso/<peer>` | unknown (8 item 2) | `ZeroRead` parameter: end of stream (default, the Java reading) or retry after a pause. |

## 3. Not verifiable without a unit

From section 8 and 5.1.6, 5.2.7, 5.3.9; listed here because each one decides
whether a part of this crate works as written.

1. Which agent hosts `DSIKeyPanel` and `DSIAudioManagement`, and at which
   endpoint (`config::MIB_ROOT_*` is an inference). The broker's answer to
   `lookup` states it.
2. Behaviour of the `/dev/eso/<peer>` descriptor: blocking read or 0, and
   whether one `write()` must hold a whole frame.
3. Whether the native broker and services accept an agent with a spare
   identity (503, 506, 507), what epoch the broker assigns, and whether a
   service answers `CREATE_RRSTUB` from an agent that did not announce.
4. Whether a native service needs `PROXY_ALIVE`, and what it puts in
   `replyProxyID`.
5. What the native broker sends after `announce` (updates for looked-up
   instances only, or for all; when it sends `agentUpdate`).
6. Whether a native peer sends strings in an encoding other than UTF-8, and
   whether it sends `EXIT` before closing.
7. Whether each service keeps subscriptions per client and serves an agent
   that is not in `dsiagentmapping.json` (200, 500).
8. Key panel: the first update after `setNotification`, the coordinate range
   and origin, the keyboard and key ids of the face plate, the gesture
   sequence of one touch.
9. Display management: whether `declareContexts` replaces or adds, whether
   `activeContext` reaches every client, whether the session id is echoed,
   whether displayable 56 is known to the manager.
10. Audio management: whether connection 240 is routed, whether replies such
    as `startConnection` reach every client, whether a time limit runs
    between grant and fade.

`eso-comm-probe lookup`, `keypanel` and `contexts` with `--trace` are meant
to answer 1 to 8 on the first run.
