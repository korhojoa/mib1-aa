# Reference byte sequences for the eso-comm tests

The harness ran the vendor's Java comm classes from the MHIG HMI image.
These output files let the crate tests run without the harness.
See section 7 of `docs/MHIG-COMM-PROTOCOL.md` for the method.

No file here was observed on a unit, and no native component ran.

## Format

`<case>.hex`: lines that start with `#` are comments (case, origin, what it
is, what the vendor decoder made of it, byte count). Every other line holds
up to 16 bytes as two-digit hex. `MANIFEST.tsv` lists every `.hex` case with
its byte count and origin (and the broker transcript; it has no line for
`transcript-two-agents.txt`).

## Gold status per file

"Vendor-produced" means vendor classes wrote the bytes from typed arguments:
the layout owes nothing to the specification. "Vendor-accepted" means the
method id and the argument list were chosen by hand from the specification
(the HMI image has no sender for the reply direction), the bytes were then
written by the vendor serializer and message classes, and the vendor's
generated reply service decoded them to the listed values with no byte left
over: gold for the layout, not for the values a unit's service sends.

| Files | Count | Status | Checked in |
|-------|------:|--------|------------|
| `ser-*.hex` | 30 | vendor-produced, round trip through the vendor deserializer | `tests/wire_vectors.rs` |
| `msg-*.hex` | 13 | vendor-produced (`MessageSender`, protocol 5), decoded again by the vendor receiver | `tests/message_vectors.rs`, `tests/link_handshake.rs` |
| `call-broker-*.hex`, `call-agent-*.hex` | 7 | vendor-produced through `BrokerProxy` / `AgentProxy`, decoded by the vendor service classes | `tests/call_vectors.rs`, `tests/end_to_end.rs` |
| `call-keypanel-*.hex`, `call-displaymanagement-*.hex`, `call-audiomanagement-*.hex` | 19 | vendor-produced through the generated DSI proxy classes | `tests/call_vectors.rs`, `tests/end_to_end.rs` |
| `note-*.hex` | 15 | vendor-framed and vendor-accepted (see above) | `tests/call_vectors.rs` |
| `transcript-two-agents.txt` | 1 | vendor-produced on both sides: two complete vendor agents over TCP loopback; the values inside the seven updates are stand-in values | `tests/transcript_replay.rs` |
| `transcript-broker-link.txt` | 1 | first four frames (handshake with `BROKER_ACK`) exchanged by vendor code against vendor code; the later frames are vendor-encoded but sent in an order taken from the specification, by a stand-in broker, not by the unit's native broker | `tests/transcript_replay.rs` |
| `MANIFEST.tsv` | 1 | the harness's own list | `tests/vector_inventory.rs` |

The stub ids inside the `call-*` frames (4, 2, 9, 3, 6) and the reply stub
ids inside the `note-*` frames (0, 1, 2) are values the harness set.

## Coverage

Every one of the 84 `.hex` files and both transcripts is used by a test
(`tests/vector_inventory.rs` fails when a file is here that the tests do not
name). Nothing was left out.

The test data omits the generator's console logs.

## What the vectors do not cover

Tested without a vendor vector, against the text of the specification only
(each such test says so): uint64, fixed arrays, bit flags, UTF-16 and UTF-32
strings, an instance id without interface key, every request and reply of
the three interfaces that the harness did not call (for example
`setGenericSetting`, `fadeToOpacity`, `pauseConnection`), and the UUIDs of
the display and audio interfaces (no frame carries them; only the key-panel
and broker UUIDs appear in vectors).
