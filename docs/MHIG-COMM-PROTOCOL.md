# MHIG comm / DSI wire protocol (framework 5.7.4), from the HMI's Java stack

Purpose: a byte-exact description of the
e.solutions "comm" inter-process protocol and of the DSI layer on top of it,
as the first-generation MIB High unit (MHIG, `5.7.4 MIB1MAIN`) speaks it, so
that a Rust process can implement it without the vendor libraries. No unit was
available; nothing here was observed on a unit.

Source of every [V] statement: the decompiled MHIG HMI
(and the corresponding JAR of converted classes; see
`docs/MHIG-MIRRORLINK-HMI.md` section 0 for how it was made). The HMI contains
the vendor's complete pure-Java comm agent. Class names below are relative to
`de/esolutions/fw/` unless they start with `org/` or `de/vw/`.

Tags:

- **[V]** read from the decompiled code (Class.method cited).
- **[V-javap]** the constant was also read from the bytecode text under
  the primary `javap` listing.
- **[X]** confirmed by executing the vendor class files on a computer
  (section 7). An [X] does not depend on the decompiler.
- **[N]** read from a native MHIG binary under
  `MHIG_EU_VW_K1550_MU0407-ifs/` (strings, or the
  disassembly named in the line).
- **[I]** inference, reasoning given.
- Section 5 also uses **[V-ems]** (read from the unit's own method table in
  `mmx1-app/eso/ems_tables.zip`, decoded for comparison)
  and **[V-str]** (a string in a native binary; same kind of evidence as
  [N]). In section 5 "the transport section" and "the serializer section"
  mean sections 1 to 3 and section 4 of this document, and "the Java
  process `lsd`" is the HMI, agent `hmi` (200).

All multi-byte integers are big-endian. There is no alignment and no padding
anywhere in this protocol.

Contents: 1 transport, 2 framing and messages, 3 service model, 4
serialization, 5 the three interfaces, 6 provider side, 7 reference vectors,
8 unknowns that only a unit can settle.

## 1. Transport

### 1.1 Agents, nodes, names

- [V] An agent is a process named in `framework.json` (`procs[]`: `name`,
  `node`, `id`, `transport`). `util/config/fw/SystemConfig.parseConfig` builds
  name to id, id to name and name to node maps from it. The process learns its
  own name from the system property `ipl.config.myProcName` (default `java`)
  (`SystemConfig.getInstance`); `comm/agent/naming/ConfigNameService` maps
  ids and names through that table. A name that is not in `procs[]` makes the
  config invalid (the configuration rejects an unknown process name).
- [V] The agent id is a 16-bit value on the wire (`short` in every message).
- [V] `framework.json` is found through the system properties
  `ipl.config.file.framework`, `ipl.config.dir.framework`, `ipl.config.dir`,
  else `./config/framework.json` (`util/config/ConfigProvider`).
- [V] MHIG values (EFS system strings output lines 10283 to
  10932): nodes `mmx` (10.0.0.15), `rcc` (10.0.0.16), `pcsim`
  (172.16.250.1). Agents: broker 100, ooc 101, servicemgr 102,
  displaymanagementProc 103, persistence_mibhigh 104, hmi 200, MIBRoot 400
  (node `rcc`), remotehmi 500 (node `pcsim`), testclient 503, DMRCClient 504,
  smeng 505, vdetestservice 506, testservice 507 (all node `mmx`,
  `"exec":null`), testclientRCC 508, testclientRCC_2 509, MMX2RCCEarlyApp 510
  (node `rcc`).

### 1.2 How the endpoint of a peer is derived

[V] `util/transport/config/TransportConfig.getDictsForService("comm", peer)`
overlays four dictionaries, first hit wins per key
(`util/config/query/ConfigOverlayPathQuery.getValue`):

1. `procs[peer].transport.comm.<my node>`
2. `procs[peer].transport.comm."*"`
3. `nodes[<peer's node>].transport.comm.<my node>`
4. `nodes[<peer's node>].transport.comm."*"`

[V] `util/transport/factory/ConfigTransportFactoryProvider.
createSingleTransportFactory` then reads `mode`:

- `"resman"`: path = `resman.path`; when it does not start with `/` it is
  prefixed with `resman.root_path` and `/`
  (`util/transport/config/ResManTransportParam.create`). The connection is
  a `RandomAccessFile` opened for reads and writes. The transport reads
  into an 8192-byte buffer and writes from offset 0 for the supplied length (`util/transport/socket/FileByteTransport`).
- `"tcpip"`: `tcpip.address`, `tcpip.port`, optional `tcpip.timeout`
  (default 2000 ms) (`util/transport/config/TCPTransportParam`). The
  connection opens a socket to the address and port, sets its timeout
  with `setSoTimeout`, and enables `setKeepAlive` (`util/transport/socket/TcpByteTransport.open`).
- `"ts"`: a third mode, not configured on the MHIG.

Applied to the MHIG config, for a process on node `mmx`:

| Peer | Result | From |
|------|--------|------|
| a `mmx` agent with `"mmx":{"resman":{"path":P}}` | file `/dev/eso/P` | [V] mode and root_path from `nodes.mmx.transport.comm.mmx`, path from the proc |
| broker (100) | `/dev/eso/broker` | [V] |
| displaymanagementProc (103) | `/dev/eso/displaymanagement` | [V] |
| hmi (200) | `/dev/eso/hmi` | [V] config; see 1.3 for who serves it |
| MIBRoot (400, node `rcc`) | TCP 10.0.0.16:21400 | [V] `nodes.rcc.transport.comm."*"` + proc port |

For a process on another node every `mmx` agent is TCP 10.0.0.15:(21000+id)
([V] `nodes.mmx.transport.comm."*"` gives mode and address, the proc gives the
port; the port equals 21000 + id in every entry of the file).

- [I] Open flags of the resman file: `RandomAccessFile(..., "rw")` is
  `open(path, O_RDWR | O_CREAT, 0666)` in the class library. A native client
  should use `O_RDWR` without `O_CREAT`, so that a missing peer gives an
  error and not an empty regular file under `/dev/eso`.
- [N] The native side of the `resman` mode is a QNX resource manager per
  agent: `libutil.so` has `util::transport::QnxResourceManagerTransport::
  read(_resmgr_context*, io_read_t*)`, `close_ocb`, and `libosal.so` has
  `osal::qnxresourcemanager::{Engine, Mountpoint, Session}` (strings). So
  `/dev/eso/<path>` exists while the agent that owns it runs.
- [I] One `open()` of `/dev/eso/<peer>` is one connection (one OCB on the
  peer's side); the byte stream written and read on that descriptor carries
  the frames of section 2. Reasoning: the Java side does exactly that and
  nothing else, and it is how the HMI talks to every native `mmx` agent. What
  a `read()` returns when no data is pending (block, or return 0) is not
  visible from Java, where `read` blocks (see section 8).

### 1.3 Who listens

- [V] The Java agent creates listening endpoints in
  `comm/agent/client/SpawnList`: one per node name in `nodes`
  (`SystemConfig.getAllNodeNames`), through
  `ConfigTransportFactoryProvider.createSpawnTransportFactory("comm", node)`.
  That method supports only `tcpip` and `ts`; for `resman` it throws
  (it reports an invalid transport mode), `SpawnList.createFactoryForNode` returns null
  and no listener is made for that node.
- [V] For the HMI (hmi, node `mmx`) this gives: node `mmx` resolves to mode
  `resman`, so no listener; nodes `rcc` and `pcsim` both resolve to
  `ServerSocket(21200, backlog 10, 10.0.0.15)`, created once (same
  description, `SpawnList.isFactoryAvailable`). So the Java HMI accepts comm
  connections only on TCP 10.0.0.15:21200. It does not create
  `/dev/eso/hmi`.
- [I] Therefore, between the HMI and a native agent on node `mmx`, the
  connection is always opened by the HMI (it opens `/dev/eso/<peer>`), and
  both directions of traffic use that one connection. Reasoning: section
  1.2 and the previous point; a native `mmx` agent that wanted to open a
  connection to `hmi` would resolve it to `/dev/eso/hmi`, which no code in
  the HMI serves. Not checked: whether the JVM process carries a native
  component that serves that path.
- [V] With a broker (the MHIG default, `use_broker` true), the listeners are
  enabled only after the broker link is set up
  (`AgentWorker.doSetupBrokerLink` calls `spawnList.enableSpawning`);
  without a broker they are enabled at start (`AgentWorker.
  setupSpawnFactories`).
- [I] Native agents listen on both endpoints that the config gives them: the
  resman path for `mmx` peers and TCP 10.0.0.15:(21000+id) for the others.
  Reasoning: `MIBRoot` on the RCC reaches `mmx` agents only by TCP, and the
  config has both keys for every `mmx` agent. Whether a native `mmx` agent
  accepts a TCP connection that comes from the `mmx` node itself is unknown
  (section 8).

### 1.4 Connection lifecycle

- [V] One connection per peer agent, used for all proxies and stubs in both
  directions (`comm/agent/client/ClientPool.getClientHandler` keeps one
  `ConnectionClientHandler` per peer id; `ConnectionClientHandler.
  reportConnection`).
- [V] The side that opens the transport runs the active handshake, the
  other the passive one (`ConnectionHandler.doHandshake`; section 2.3).
- [V] Master role: the agent with the HIGHER id is master
  (`ProtocolHandler.determineMasterRole`: `mine > peer`). It only matters
  when two connections between the same pair exist at once: an outgoing
  connection opened by the non-master is "weak" and is replaced when the
  master's connection comes in; the master answers the redundant handshake
  with DROP (`ConnectionClientHandler.reportConnection`,
  `decideConnectionDrop`, `ProtocolHandler.connectActive/connectPassive`).
- [V] After the handshake one receive thread per connection reads messages
  in a loop (`ConnectionHandler.run`); sends go through a per-connection
  transmit queue (`AsyncTXTransport`). A TCP read timeout
  (`SocketTimeoutException`) is ignored and the loop continues.
- [V] End of a connection: an EXIT message, end of stream, or an I/O error
  ends the loop. All proxies that used the connection go dead and all stubs
  created for that peer are removed (`ConnectionClientHandler.
  cleanupUsers`: `dropStubsForClient`, `dropProxiesForBackend`).
- [V] There is no keep-alive message in this protocol version (the message
  set is section 2.2; there is no PING type). TCP `SO_KEEPALIVE` is set on
  outgoing sockets.
- [V] Reconnection is not done by the connection layer. It happens when a
  proxy is connected again: `ClientPool.requestConnection` opens a new
  connection when the handler for that peer has none. The DSI layer
  reconnects a failed or lost proxy at once up to `maxFastsReconnects`
  times, then on a timer that starts at `slowReconnectTimeoutStartVal`
  (default 1000 ms) and doubles up to `slowReconnectTimeoutEndVal` (default
  10000 ms) (`dsi/base/AbstractProvider.reconnectProxy`). It does not retry
  after proxy errors 2 (invalid instance id), 4 (interface key mismatch) and
  7 (no factory).
- [V] The broker link is retried from the agent timer (period
  `cmd_time_pulse`, 5000 ms) up to `broker_connect_retries` (10) times
  (`AgentWorker.doTimer`).
- [V] Agent epochs: every agent has a 16-bit epoch, 0 until the broker
  assigns one in BROKER_ACK. The broker reports epochs of other agents
  through `Agent.agentUpdate`; when a peer's reported epoch is higher than
  the epoch of the existing connection to it, that connection is shut down
  (`AgentWorker.doBrokerAgentUpdate`, `ClientPool.cleanUpOldConnection`).

## 2. Framing and messages

### 2.1 Frame

[V] `util/transport/packet/PacketTransport.send/recv`,
`util/transport/packet/PacketHeader`:

```
+0  uint32  N        length of the message that follows, big-endian;
                     the 4 header bytes are not counted
+4  N bytes message  first byte is the message type
```

- [V] A negative N (bit 31 set) is a transport error. N = 0 is read and
  skipped (`MessageReceiver.recvMessage` reports an empty input).
- [V] The same framing is used on the resman file, on TCP and in both
  directions. `PacketTransport.read` reassembles a frame from any number of
  partial reads; one read may also hold several frames.
- [V] Largest message the Java side sends in one frame: send buffer size
  minus 4 (`PacketTransport.maxMsgSize`); the file transport reports 8192 as
  buffer size (`FileByteTransport.BUFFER_SIZE`), but `send` grows its buffer
  for a larger message, so this is not enforced on send.
- [V] No aggregation and no other wrapper is active: `BaseTransportFactory.
  doAggregate` is false and nothing in `de/esolutions/fw` sets it.

### 2.2 Message types

[V] `comm/core/message/MessageType` (type byte, `AbstractMessage.serialize`
writes it first). [X] Every layout below was produced by the vendor classes
(section 7). Field types: i8, i16, i32 = signed big-endian integers; UUID =
16 raw bytes in the order of the hex digits of the text form
(`comm/core/ServiceUUID.serialize`, `org/apache/commons/id/uuid/UUID.
fromString`).

`IID` below is a service instance id without interface key (20 bytes):
`UUID uuid; i32 handle` (`InstanceIDTool.serializeUUID`).

| Type | Name | Body after the type byte | Sent by |
|-----:|------|--------------------------|---------|
| 0 | INIT | i8 protocolRevision; i16 agentID; i16 agentEpoch | active side, first message |
| 1 | ANNOUNCE_FEATURE | i16 agentID; i8 feature; i16 agentEpoch | passive side, answer to INIT |
| 2 | SET_FEATURE | i8 value | active side, answer to ANNOUNCE_FEATURE |
| 3 | CREATE_STUB | i16 agentID; i16 proxyID; IID instance | client, for a proxy without reply interface |
| 4 | STUB_CREATED | i16 proxyID; i16 stubID | service, answer to CREATE_STUB |
| 5 | DESTROY_STUB | i16 stubID | client, when it disconnects a proxy |
| 6 | CALL_METHOD | i16 stubID; i16 methodID; argument bytes to the end of the frame | either side |
| 7 | PROXY_ALIVE | i16 stubID | client, after its proxy went alive |
| 8 | EXIT | (empty) | either side, orderly end |
| 9 | BROKER_ACK | i16 brokerAgentID; UUID brokerUuid; i32 brokerHandle; UUID brokerInterfaceKey; i16 assignedAgentID; i16 assignedAgentEpoch | broker, last handshake message |
| 10 | DROP | (empty) | master, instead of a handshake answer |
| 11 | STUB_FAILED | i16 proxyID; i8 errorCode | service, negative answer to CREATE_STUB or CREATE_RRSTUB |
| 12 | CREATE_RRSTUB | i16 agentID; i16 proxyID; IID instance; IID replyInstance; i16 replyStubID | client, for a proxy with reply interface |
| 13 | RRSTUB_CREATED | i16 proxyID; i16 stubID; i16 replyProxyID | service, answer to CREATE_RRSTUB |

- [V] The layouts of INIT, ANNOUNCE_FEATURE and BROKER_ACK above are the
  protocol 4+ forms (`InitMessageV4`, `AnnounceFeatureMessageV4`,
  `BrokerAckMessageV4`); `MessageType.createMessage` and `MessageSender`
  select them for protocol version >= 4. The version in use is 5 (2.3).
- [V] CREATE_STUB and CREATE_RRSTUB carry NO interface key
  (`InstanceIDTool.serializeUUID`); only BROKER_ACK does.
- [V] A type byte outside 0 to 13 is parsed as a raw message, logged and
  ignored (`MessageType.createMessage` default, `ProtocolHandler.
  handleIncomingMessage` has no branch for it). The native library names
  message 9 `BROKER_IID` in its log texts [N].
- [V] `errorCode` values (`comm/core/Proxy` constants, same list as
  `comm/comm/broker/v4/ServiceReason`): 0 NORMAL_OPERATION, 1
  DUPLICATE_INSTANCEID, 2 INVALID_INSTANCEID, 3 CONNECTION_LOST, 4
  INTERFACE_KEY_MISMATCH, 5 OOM, 6 SERVICE_NOT_AVAILABLE, 7
  FACTORY_NOT_FOUND, 8 ID_POOL_EXHAUSTED, 9 OBJECT_IS_DEAD, 10
  PROXY_IS_INVALID, 11 INVALID_AGENT_ID, 12 AGENT_IN_SHUTDOWN, 13
  INTERNAL_ERROR. The Java service side sends 8 for every failure to create
  a stub, including cases where the service instance does not exist
  (`ConnectionClientHandler.handleCreateStub/handleCreateRRStub`).

### 2.3 Handshake

Protocol revision:

- [V-javap] The Java agent uses `protocol_version` = 5
  (`comm/agent/config/CommConfig`: field default `iconst_5`; overridable by
  `comm_settings.java.protocol_version`, which the MHIG `framework.json`
  does not set). `comm/agent/broker/AgentBrokerManager.setup` accepts only 5.
- [N] The native library uses 5 as well: both call sites of the protocol
  object's constructor in `mmx1-mifs-stage2/eso/lib/libcomm.so` (0x430f4 and
  0x431e8, constructor at 0x4fb68 stores its third argument as a byte at
  offset 16, which is the field that the INIT trace line prints as
  the protocol revision at 0x4de1c) pass 5 in r2
  (disassembled with `qnxdis.py`).

Sequence ([V] `comm/core/protocol/ProtocolHandler.connectActive` and
`connectPassive`); A = the side that opened the transport, P = the other:

```
A -> P  INIT              rev = 5, agentID = A's id, agentEpoch = A's epoch
P -> A  ANNOUNCE_FEATURE  agentID = P's id, feature = P's serializer id,
                          agentEpoch = P's epoch
A -> P  SET_FEATURE       value = the feature byte just received
P -> A  BROKER_ACK        only when P is the broker
```

- [V] Serializer id: 1 = big-endian, 0 = little-endian
  (`util/serializer/SerializerIds`, `BEDefaultSerializer` passes 1). Every
  transport of the MHIG config has `"serializer":"BE"`, so the byte is 1.
- [V] P checks `rev == its own protocol version`; on a mismatch it stops
  (state ERROR) without sending anything. A checks that the agentID in
  ANNOUNCE_FEATURE is the peer it meant to reach. P checks that SET_FEATURE
  returns its own serializer id. A does not compare the feature with its own
  serializer; it echoes it.
- [V] Either side may receive DROP in place of the expected message; the
  connection is then abandoned without error (state DROPPED).
- [V] Whether A waits for BROKER_ACK is decided by A alone: it waits when it
  opened the connection as the broker link (`ClientPool.requestConnection(
  id, true)` from `AgentBrokerManager.connect`, peer name `"broker"`).
- [V] BROKER_ACK gives the agent its id and epoch: `assignedAgentID` and
  `assignedAgentEpoch` replace the agent's own values when they differ
  (`ProtocolHandler.connectActive`, `AgentWorker.doSetupBrokerLink`). A
  passive Java side that had to send BROKER_ACK would return the peer's own
  INIT values (`connectPassive`); what the native broker assigns as epoch is
  not visible from Java.
- [V] After BROKER_ACK the agent checks that `brokerUuid` equals
  `8d4f7cec-be0c-49b7-b1b6-1e3e4c26b847`
  (`AgentBrokerManager.setup`).
- [V] After the handshake the connection is symmetric: either side may send
  CREATE_STUB, CREATE_RRSTUB, CALL_METHOD and the others.

### 2.4 Close and errors

- [V] EXIT: on receipt the receive loop ends and the connection is cleaned
  up (`ProtocolHandler.handleIncomingMessage` returns false). `ProtocolHandler.
  disconnect` sends it. [N] The native library logs "sending EXIT to peer %d,
  closing connection" and "received EXIT from broker, stopping transports".
- [V] The Java agent closes the transport without EXIT when it shuts a
  connection down itself (`ConnectionHandler.stop`).
- [V] DESTROY_STUB(stubID) releases one stub on the service side and the
  reply proxy tied to it (`ConnectionClientHandler.handleDestroyStub`).
- [V] There is no per-call acknowledgement and no error reply to a
  CALL_METHOD at this layer. A call to an unknown stub id is dropped
  silently (`ConnectionClientHandler.handleCallMethod`). An unknown method
  id raises `MethodException` inside the service worker and is dropped.

## 3. Service model

### 3.1 Identity of a service instance

- [V] `comm/core/ServiceInstanceID` = interface UUID, 32-bit `handle`
  (the instance number), interface key (a second UUID). Equality uses UUID
  and handle only (`ServiceInstanceID.equals`).
- [V] Every generated interface has two UUID pairs: one for the request
  direction (`<Name>.IPL_COMM_UUID`, `IPL_COMM_INTERFACE_KEY`) and one for
  the reply direction (`<Name>Reply.IPL_COMM_UUID`, ...). The request
  instance is `(UUID, instance number)`. The instance number of a DSI
  service is the constructor argument of its `...Provider` class (section 5
  gives the values).
- [V] The reply instance belongs to the client. Its handle is made in two
  steps: a per-class counter that starts at 1
  (`...ReplyService.nextDynamicHandle`), then
  `handle | 0x80000000 | (clientAgentID << 16)`
  (`comm/agent/AgentWorker.registerReplyService`, `REPLY_HANDLE_MASK`).
  [X] A client agent 503 whose proxy holds the first reply-service object
  of its class sends 0x81F70001 (`vectors/transcript-two-agents.txt`). In
  the HMI the DSI adapter creates two reply-service objects per interface
  (one for the dispatcher, one inside the generated proxy; 5.1.1), and the
  one named in CREATE_RRSTUB is the proxy's
  (`ConnectionClientHandler.connectProxyWithReply`:
  `proxy.getReplyService().getInstanceID()`); [I] with the counter at 2 for
  that object the HMI's handle is 0x80C80002. Where section 5 calls this
  point unsettled, this paragraph settles which object it is; the counter
  value on a running unit stays unobserved. Formula examples: agent 200,
  counter 1: 0x80C80001; agent 503:
  0x81F70001.
- [V] Interface keys are compared only when the directory holds more than
  one candidate or when `ignore_ik` is false; the MHIG sets
  `comm_settings.java.ignore_ik` true, and the native side has
  `interface_mismatch "allow"` (`AgentWorker.doConnectProxy`;
  `efs-system.strings.txt` lines 10887 and 10922). The key never appears in
  CREATE_STUB or CREATE_RRSTUB. It appears in the broker calls (3.2).

### 3.2 The broker

The broker (agent 100) is a name service: which agent hosts which service
instance. [V] Its two interfaces
(`comm/comm/broker/v4/{Broker, Agent}`):

| Interface | UUID | Interface key | Hosted by | handle |
|-----------|------|---------------|-----------|--------|
| `comm.broker.Broker` | 8d4f7cec-be0c-49b7-b1b6-1e3e4c26b847 | 8935d19b-313a-5d23-bf1f-64bc869ad5a7 | the broker | 0 |
| `comm.broker.Agent` | 78a07e56-255a-4309-8bde-b1e1c73bc71c | 299585a3-5e89-5854-a716-dafd54af2e50 | every agent | the agent's id |

Neither has a reply interface: both are reached with CREATE_STUB.

[V] Broker methods (client to broker, `impl/BrokerProxy`; method id,
arguments):

| Id | Method | Arguments |
|---:|--------|-----------|
| 0 | announce | InstanceID agent_interface_id |
| 1 | lookupService | InstanceID svc_id; u16 caller_id |
| 2 | registerService | InstanceID svc_id; u16 home_agent_id |
| 3 | unregisterService | InstanceID svc_id; u16 home_agent_id |

[V] Agent methods (broker to agent, `impl/AgentService.handleCallMethod`):

| Id | Method | Arguments |
|---:|--------|-----------|
| 0 | agentUpdate | AgentUpdateEvent[] events |
| 2 | serviceUpdate | UpdateEvent[] events |

Any other id is rejected by the Java agent (it reports an invalid method ID).

[V] Wire layout of the argument types (`impl/InstanceIDSerializer`,
`UUID844412BlobSerializer`, `UpdateEventSerializer`,
`AgentUpdateEventSerializer`); a "null flag" is one byte, 0x00 = value
follows, any other value (the sender writes 0xFF) = null:

```
InstanceID (49 bytes when complete):
  u8   null flag                     00
  u8   null flag of id blob          00
  u8   null flag of byte array       00
  u32  16
  16   interface UUID
  u32  handle
  u8   null flag of key blob         00
  u8   null flag of byte array       00
  u32  16
  16   interface key

UpdateEvent[]:
  u8   null flag of the array
  i32  count
  per element:
    u8   null flag
    i32  action   0 SERVICE_REGISTERED, 1 SERVICE_UNREGISTERED,
                  2 SERVICE_NOT_REGISTERED
    i32  reason   the error code list of 2.2
    InstanceID svc_id
    u16  home_agent_id

AgentUpdateEvent[]:
  u8   null flag of the array
  i32  count
  per element:
    u8   null flag
    u16  agent_id
    u16  agent_epoch
```

[V] What an agent does with the broker, in order
(`AgentWorker.run`, `doConnectBrokerLink`, `doSetupBrokerLink`,
`AgentBrokerManager.setup`, `proxyStateChanged`, `announce`,
`AgentWorker.readdBrokerCommands`):

1. Open the connection to the agent named `broker`; handshake with
   BROKER_ACK (2.3).
2. CREATE_STUB for `(Broker UUID, handle 0)`; wait for STUB_CREATED; send
   PROXY_ALIVE (3.3).
3. Register the own `comm.broker.Agent` service instance
   `(Agent UUID, handle = own agent id)` locally, so that the broker's
   CREATE_STUB for it can be answered.
4. CALL_METHOD `announce` with the InstanceID of that Agent instance
   (UUID, handle = own agent id, Agent interface key).
5. Only after `announce` was sent: the calls that were waiting for the
   broker, in particular `registerService` for every local service instance
   (the Java agent also sends it for its Agent instance and for every reply
   instance of its proxies) and `lookupService` for every instance a proxy
   waits for.
6. The broker reaches the agent's Agent instance over the same connection
   (CREATE_STUB from the broker, answered with STUB_CREATED) and sends
   `serviceUpdate` and `agentUpdate` calls.

[V] Lookup (`AgentWorker.processCommand`, `doBrokerServiceUpdate`,
`doConnectProxy`): connecting a proxy to an instance that the local
directory does not know sends `lookupService(instance, own agent id)` and
parks the connect. A `serviceUpdate` event with action 0 for that instance
enters `(instance, home_agent_id)` in the directory and resumes the connect:
the agent opens (or reuses) the connection to `home_agent_id` and creates
the stub there. Action 2 (not registered) makes the parked connect retry up
to `cmd_retry_count` (10) times, then fails the proxy with error 6. Action 1
removes the entry and kills the proxies to that instance. A parked command
older than `cmd_drop_timeout` (300000 ms) is dropped with error 6.

[I] A client that already knows which agent hosts an instance can skip the
lookup and send CREATE_RRSTUB to that agent directly: nothing in the
service-side Java code (`ConnectionClientHandler.handleCreateRRStub`)
consults the broker when a stub is requested. Whether the native service
side requires the client to be announced at the broker is unknown
(section 8). The Java agent itself always announces.

### 3.3 Attaching to a service: proxy and stub ids

Terms: a proxy is the client-side end of one attachment, a stub the
service-side end. Each agent numbers its own proxies and its own stubs.

- [V] Ids are 16-bit. The Java agent takes the lowest free index of a
  256-entry pool, starting at 0, separately for proxies and for stubs
  (`util/commons/pool/ShortPool.add`, `CommConfig.proxy_pool_size` and
  `stub_pool_size`). -1 (0xFFFF) means "none".
- [V] Ids are per agent, not per connection: the pools are shared by all
  connections of the agent (`ClientPool.proxyStubPools`).

Without reply interface (the broker interfaces):

```
C -> S  CREATE_STUB    agentID = C, proxyID = c_proxy, instance
S -> C  STUB_CREATED   proxyID = c_proxy, stubID = s_stub
C -> S  PROXY_ALIVE    stubID = s_stub
C -> S  CALL_METHOD    stubID = s_stub, methodID, arguments ...
C -> S  DESTROY_STUB   stubID = s_stub            (detach)
```

With reply interface (every DSI interface). C first creates a stub of its
own for the reply instance, id `c_rstub`
(`ConnectionClientHandler.connectProxyWithReply`):

```
C -> S  CREATE_RRSTUB   agentID = C, proxyID = c_proxy,
                        instance      = (request UUID, instance number),
                        replyInstance = (reply UUID, masked reply handle),
                        replyStubID   = c_rstub
S -> C  RRSTUB_CREATED  proxyID = c_proxy, stubID = s_stub,
                        replyProxyID = (see below)
C -> S  PROXY_ALIVE     stubID = s_stub
C -> S  CALL_METHOD     stubID = s_stub,  methodID = request method id
S -> C  CALL_METHOD     stubID = c_rstub, methodID = reply method id
C -> S  DESTROY_STUB    stubID = s_stub            (detach)
```

- [V] On CREATE_RRSTUB the service creates its request stub and a reply
  proxy bound to `replyStubID` on the same connection, and answers
  RRSTUB_CREATED; on failure it answers STUB_FAILED(proxyID, 8)
  (`ConnectionClientHandler.handleCreateRRStub`).
- [V] `replyProxyID`: the Java service side puts the request `proxyID` there
  again, not the id of its reply proxy (`handleCreateRRStub` calls
  `sendRRStubCreated(stub, proxyID)`, which sends
  `(stub.getRemoteProxyID(), stub.getStubID(), proxyID)`). The Java client
  side only stores the value (`handleRRStubCreated`:
  `stub.setRemoteProxyID`). [N] The native library logs it as "reply-proxy
  pid". A client must not depend on this field.
- [V] PROXY_ALIVE: the Java client sends it for every request proxy once the
  proxy is alive and its listeners were told (`AgentWorker.
  proxyStateChanged`, `ConnectionClientHandler.proxyAliveDone`); the config
  flag `use_proxy_alive` exists but nothing reads it. A Java service keeps
  incoming calls of a stub queued until PROXY_ALIVE for that stub arrives
  (`agent/service/Stub.handleCallMethod/goLive`,
  `ConnectionClientHandler.handleProxyAlive`). [N] The native side has the
  per-interface setting `comm_settings.cpp.proxy_alive` (default
  `"enabled":false`, four interfaces listed, none of them a DSI interface
  of section 5) and logs "no service instance registered to process
  PROXY_ALIVE for SID=%d". [I] A client that copies the HMI sends
  PROXY_ALIVE right after RRSTUB_CREATED and before its first call.
- [V] The client's reply stub starts to deliver calls when the client's
  request proxy went alive (`proxyAliveDone` calls `stub.goLive`); the
  service does not send PROXY_ALIVE for its reply proxy
  (`proxyAliveDone`: only when `!proxy.getReplyProxyFlag()`).
- [V] Detach: the client removes its reply stub, marks the proxy dead and
  sends DESTROY_STUB with the SERVICE's stub id
  (`ConnectionClientHandler.disconnectProxy`).

### 3.4 Method call

[V] `comm/core/message/CallMethodMessage.serializeElements`,
`comm/core/Proxy.remoteCallMethod`:

```
+0  u32  N
+4  u8   6                 CALL_METHOD
+5  i16  stubID            the RECEIVER's stub id for this attachment
+7  i16  methodID          index of the method in the interface
+9  ...  arguments         serialized in declaration order (section 4),
                           nothing after them; a method without arguments
                           has N = 5
```

- [V] Requests and replies of one DSI interface share one numbering
  (section 5): a request id is valid only toward the service's stub, a
  reply id only toward the client's reply stub.
- [V] Calls are one-way. A "response" is a separate CALL_METHOD in the
  other direction with its own method id; nothing ties it to the request at
  this layer.

### 3.5 Notifications (DSI attributes)

- [V] A DSI attribute update is an ordinary reply-direction CALL_METHOD
  (`update<Name>` method of the reply interface). Its last argument is the
  validity flag `validFlag` (i32) in every `update*` method of DSIKeyPanel
  and DSIAudioManagement (5.1, 5.3). DSIDisplayManagement has no attributes
  and no `update*` method (5.2.4).
- [V] A client subscribes with the request methods `setNotification()`
  (all attributes), `setNotification(int attribute)` and
  `setNotification(int[] attributes)`, and unsubscribes with the three
  `clearNotification` forms; the method ids differ per interface
  (section 5). Attribute ids are small integers defined per interface.
- [V] In the HMI the subscriptions are driven by listener registration.
  At the DSI adapter (`dsi/base/AbstractProviderBase`) each
  `setNotification(attribute(s), listener)` call records the listener as
  "unconfirmed" for each attribute and forwards the same form of
  `setNotification` to the service, one wire call per adapter call; the
  adapter itself does not de-duplicate. `clearNotification(attribute)` goes
  to the service only when the last listener of that attribute is removed.
  The ASL layer above the adapter merges requests before it calls the
  adapter (`DSIProxyTarget.prepareChangeNotification`, 5.1.3), so what
  reaches the wire is what section 5 lists per interface.
- [V] Confirmation bit: in every `update*` handler of the generated
  `...Dispatcher` classes the validity argument is tested with
  `(validFlag & 128) == 128`. With the bit set, the update is delivered only
  to the listeners that are still unconfirmed for that attribute, they
  become confirmed, and the bit is cleared before delivery; with the bit
  clear, it is delivered to the confirmed listeners only
  (`dsi/base/AbstractDispatcher.CONFIRMATION_FLAG`, for example
  `dsi/keypanel/DSIKeyPanelDispatcher.updateKey`). [I] So the service
  answers each `setNotification` with one update of the current value that
  has bit 7 (0x80) set in `validFlag`, sent to the subscribing client, and
  sends later changes with the bit clear. A client must mask 0x80 off
  before it reads the validity value, and must be prepared for a first
  update that only repeats the current state.
- [N] The native provider base class is built for per-client
  subscriptions: `dsi::ServiceProviderBase` (`libdsicommon.so`) has
  `addListener(comm::Proxy&)`, `addNotification(int, comm::Proxy&)`,
  `removeNotification(int, comm::Proxy&)`, `clearNotifications(
  comm::Proxy&)` and `isNotified(int, ipl::vector<comm::Proxy>&)`; the
  `comm::Proxy` there is the reply proxy of one attached client, and the
  last one returns the list of reply proxies subscribed to an attribute.
  The display manager's provider (`libdmfw.so`) imports these functions. The binaries of the keypanel and audio
  services are not in the extracted images, so for those two the use of
  this base class is not shown.
- [I] So a second client that attaches to the same instance with its own
  CREATE_RRSTUB and sends its own `setNotification` is expected to get its
  own copy of each update without changing the HMI's subscription.
  Reasoning: the per-proxy notification matrix above, and the protocol
  gives every attachment its own stub and reply stub. This is the design of
  the base class, not an observation of a service: section 5 treats
  per-client bookkeeping in each service as unproven (5.1.6, 5.3.9). Also
  not known: whether a native service refuses a second attachment or treats
  agents other than its "master" agents differently
  (`dsi::ServiceProviderBase::isMyMasterAgentID`, `dsiagentmapping.json`
  `"*" : [200, 500]`); section 8.
- [V] Replies that are not attributes (`...Result`, `response...`,
  `asyncException`, and in DSIAudioManagement `startConnection`,
  `fadedIn` and the like) reach the HMI without any subscription. [I] To
  which attached clients a service sends such a reply (the requester only,
  or all) is not visible from the HMI side; no message carries a client
  identity (5.2.7, 5.3.9).

### 3.6 Ordering and threading

- [V] Per connection, messages are handled strictly in arrival order by one
  thread. A CALL_METHOD is not executed on that thread: it is queued to the
  worker of the target service (`Stub.handleCallMethod`,
  `ServiceQueueWorker.enqueueCall`), one thread per worker, FIFO. So calls
  to one service instance run in arrival order; calls to different
  instances may interleave.
- [V] The HMI runs all DSI reply services on a thread pool with named
  dispatchers (`fwservices.json`: `dsi`, `dsi.KeyPanel`,
  `dsi.CarParkingSystem`); DSIKeyPanel has its own dispatcher.
- [V] Nothing in the protocol needs two threads: a single-threaded client
  can run the handshake synchronously (each step waits for exactly one
  message, or DROP) and then process frames in arrival order. It must be
  ready for frames it did not ask for at any time after the handshake:
  CREATE_STUB (the broker attaching to its Agent instance), CALL_METHOD to
  one of its stubs, EXIT.
- [V] The Java sender serializes whole frames under a lock
  (`ProtocolHandler.send*` are synchronized); frames are never interleaved.
- [V] Service-side call timeout: a Java service worker logs when one call
  runs longer than `svc_call_timeout` (30000 ms); it does not abort it.

## 4. Serialization

[V] `util/serializer/stream/DefaultSerializerBase` and
`DefaultDeserializerBase` (primitives), `util/serializer/adapter/
DefaultExtendedSerializer` and `DefaultExtendedDeserializer` (strings,
optionals, arrays, objects), `util/commons/miniser/BEMiniIntSerializer`
(byte order). [X] The vectors of section 7 were produced by these classes.

### 4.1 Primitives

| Type | Bytes | Encoding |
|------|------:|----------|
| bool | 1 | writer: 0xFF true, 0x00 false; reader: any non-zero byte is true |
| int8 / uint8 | 1 | |
| int16 / uint16 | 2 | big-endian |
| int32 / uint32 | 4 | big-endian |
| int64 / uint64 | 8 | big-endian |
| float | 4 | IEEE 754 bits (`Float.floatToIntBits`), big-endian |
| double | 8 | IEEE 754 bits, big-endian |
| enum | 4 | int32 (`putEnum`) |

### 4.2 Optional values

Two spellings exist in the code and give the same bytes:

- [V] `putOptionalFlag(present)` writes 0x00 when the value is present and
  0xFF when it is absent; `getOptionalFlag` treats 0x00 as present.
- [V] The generated struct serializers and the `putOptional...VarArray`
  methods write `putBool(value == null)`: 0x00 present, 0xFF null; the
  reader takes any non-zero byte as null.

So: one byte, 0x00 = the value follows, 0xFF = no value, nothing follows.

### 4.3 String

[V] `DefaultExtendedSerializer.putString`, `DefaultExtendedDeserializer.
getString`:

```
u8   encoding   0 UTF-8, 1 UTF-16, 2 UTF-32 (the reader rejects others)
u16  length     in code units: bytes / 1, / 2 or / 4
...  bytes
```

- [V] The writer always uses encoding 0 (`stringEncoding` field default 0;
  nothing in `de/esolutions/fw/comm` changes it). Length is the UTF-8 byte
  count, so at most 65535 bytes; there is no terminator.
- [V] Every string argument of a generated DSI proxy is written with
  `putOptionalString`: the flag byte of 4.2, then the string when present.
  A null and an empty string are different on the wire.
- [I] For encodings 1 and 2 the reader passes the Java charset names
  `UTF16` and `UTF32` to `new String(bytes, name)`; byte order then follows
  the Java charset rules (BOM, else big-endian). The Java side never sends
  them. Whether the native side sends UTF-8 only is not known from Java.

### 4.4 Arrays

| Writer method | Layout |
|---------------|--------|
| `put<T>VarArray` (bool, int8, uint8, int16, uint16, int32, uint32, int64, uint64, float, double) | u32 count; count elements |
| `putOptional<T>VarArray` | flag (4.2); when present: u32 count; elements |
| `putOptionalEnumVarArray` | as optional int32 array |
| `putOptionalStringVarArray` | flag; when present: i32 count; per element an optional string (flag, string) |
| `putOptionalObjectVarArray` and the generated `putOptional<Struct>VarArray` | flag; when present: i32 count; per element an optional struct (flag, fields) |
| fixed arrays `put<T>Array` | elements only, no count |

- [V] Generated DSI code uses the optional forms for every array argument.
- [V] `putStringArray` (u32 count, strings without flags) does not match
  `getStringVarArray` (count, then flag + string per element). Neither is
  used by the generated code for the interfaces of section 5.

### 4.5 Structs

- [V] A struct is its fields in declaration order, each with the encoding of
  its type, with no header and no length. As an argument or array element
  it is always optional: flag byte (4.2), then the fields. Nested structs,
  strings and arrays inside a struct are optional again in the same way.
  (Any generated `...Serializer` class, for example
  `comm/dsi/displaymanagement/impl/DisplayContextSerializer`; section 5.2
  has its layout.)

### 4.6 Bit flags

- [V] `putFlags(nbits, value)` writes ceil(nbits / 8) bytes, big-endian,
  after masking the value to nbits. Not used by the interfaces of section 5.

## 5. The three interfaces

### 5.1 DSIKeyPanel

Tags: [V] read from decompiled code or a unit file, Class.method or file
cited. [V-javap] the numeric constant was also read in the javap text of the
same class (the primary `javap` listing). [V-ems] read from the
unit's own method table (`mmx1-app/eso/ems_tables.zip`, member
`dsi.keypanel.ems_table.json`, decoded). [I] inference,
reasoning given. Decompiled paths are relative to
the decompiled MHIG Java packages. "HMI" is the Java process `lsd`.
All integers on the wire are big-endian; encodings are those of the
serializer section (int32 = 4 bytes, bool = 1 byte 0xFF/0x00, optional
string, optional int32 array).

#### 5.1.1 Identity

- [V-javap] Request interface (client -> service),
  `de.esolutions.fw.comm.dsi.keypanel.DSIKeyPanel`:
  `IPL_COMM_UUID = "beff9a63-a8c2-503f-8909-dd7157fda6dc"`,
  `IPL_COMM_INTERFACE_KEY = "8ca4ecc9-9cce-5625-9341-1d7fb0c51c2a"`,
  `IPL_COMM_INTERFACE_VERSION = "2.4.13"`, `IPL_COMM_MODULE_VERSION = "2.4.13"`.
- [V-javap] Reply interface (service -> client),
  `de.esolutions.fw.comm.dsi.keypanel.DSIKeyPanelReply`:
  `IPL_COMM_UUID = "5ff7918a-abb4-545e-9661-bdbeef142ed1"`,
  `IPL_COMM_INTERFACE_KEY = "91ce2fb6-c5e8-57e8-86d0-19732582d5b7"`,
  both version strings `"2.4.13"`.
- [V-javap] Public Java API `org.dsi.ifc.keypanel.DSIKeyPanel`:
  `VERSION = "2.4.13"`.
- [V] Request-side instance id, `impl.DSIKeyPanelProxy.<init>(int i,
  DSIKeyPanelReply)`: `new ServiceInstanceID(DSIKeyPanel.IPL_COMM_UUID, i,
  DSIKeyPanel.IPL_COMM_INTERFACE_KEY, "dsi.keypanel.DSIKeyPanel")`. `i` is
  the instance number (the "handle" field of the instance id).
- [V] The HMI uses instance 0. Four places agree:
  - `dsiadapter.json` in efs-system.img (strings dump lines 10935 to 10942):
    the only service entry is `org.dsi.ifc.keypanel.DSIKeyPanel`, instance 0,
    with `earlyStartup` and `earlyRegistration` both disabled.
  - `de.esolutions.fw.dsi.admin.DSIAdmin.startService` uses the name and
    instance to create the dispatcher, then creates the provider. The
    provider receives the instance, bundle context, agent and dispatcher.
    Its `DSIKeyPanelProxy` uses the same instance and the dispatcher as its
    `DSIKeyPanelReply`.
  - The HMI's own lookup `DSIServiceLocator.getService(Target, Class)`
    always passes instance 0 (the three-argument overload receives instance 0), and
    all five users of the interface call that form.
  - `RuntimeGeneratedConstants`: `KEY_PANEL_S_IDX = 91` and
    `INST_NMBS[91] = 1`, and `DSISkeletonTarget.serviceChanged` rejects a
    provider whose instance is `>= INST_NMBS[type]`. So the HMI accepts
    instance 0 only.
- [V] Reply-side instance id, `impl.DSIKeyPanelReplyService.<init>`:
  `new ServiceInstanceID(DSIKeyPanelReply.IPL_COMM_UUID, nextDynamicHandle(),
  DSIKeyPanelReply.IPL_COMM_INTERFACE_KEY, "dsi.keypanel.DSIKeyPanel")`.
  The name string is the same as on the request side.
- [V-javap] Handle rule: `dynamicHandle` is a private static integer initialized to 0.
  The static synchronized method `nextDynamicHandle()` increments it before returning it.
  The counter is per class (per interface), per process. First object gets
  handle 1.
- [V] The HMI creates TWO `DSIKeyPanelReplyService` objects per provider
  start, both delegating to the same `DSIKeyPanelDispatcher`:
  1. `DSIKeyPanelDispatcher` field initializer `service = new
     DSIKeyPanelReplyService(this)`. The dispatcher is created first
     (`DSIAdmin.startService`), so this one has handle 1. It is the object
     `AbstractProvider.registerDispatcher` gives to
     `agent.registerService(dispatcher.getService(), worker)`.
  2. `DSIKeyPanelProxy.<init>`: `new DSIKeyPanelReplyService(reply)`, handle
     2, given to `new Proxy(serviceInstanceID, replyService, context)`.
     `Proxy` hands it to `proxyConnector.registerReplyService(this.
     replyService, this.replyServiceWorker)` (`comm.core.Proxy`, line 103).
  [I] The handle that goes on the wire with the HMI's stub creation is the
  proxy's one (2 on the first start, +2 for each provider restart), because
  that is the object the `Proxy` owns. Which of the two the create-stub
  message names is a transport question (see the transport section).
  [V] The reply instance named in CREATE_RRSTUB is the one held by the Proxy object (`ConnectionClientHandler.connectProxyWithReply` takes `proxy.getReplyService().getInstanceID()`), after `AgentWorker.registerReplyService` has applied the mask of section 3.1.
- [I] For a second client the reply handle is its own choice. The rule to
  copy is: one counter per process and interface, first value 1.
- [V] Threading on the HMI side, for timing expectations only:
  `fwservices.json` (strings dump line 2447) has a dispatcher
  `"dsi.KeyPanel" : { "prio" : 6, "threadPolicy" : "always" }`, and the
  `DsiDefaultPool` comment says `10+1 (one fixed for DSIKeyPanel)`.

#### 5.1.2 Method tables

Requests and replies share one index space, 0 to 26 (27 entries) [V-ems].
Parameter names are from the unit's own table [V-ems]. Wire ids and types
are from `impl.DSIKeyPanelProxy` (the `short` given to
`Proxy.remoteCallMethod`) and `impl.DSIKeyPanelReplyService.handleCallMethod`
(the `tableswitch` keys), both [V-javap]. Arguments are serialized in the
listed order with no padding.

Requests (client -> service):

| id | name | arguments (wire type name) |
|---:|------|----------------------------|
| 1 | clearNotification | none (empty payload) |
| 2 | clearNotification | optInt32Array attributes |
| 3 | clearNotification | int32 attribute |
| 6 | requestGenericSetting | int32 keyboardID, int32 key |
| 7 | requestLastKey | int32 keyboardID |
| 8 | resetDevice | int32 keyboardID |
| 9 | setGenericSetting | int32 keyboardID, int32 key, int32 value |
| 10 | setIllumination | int32 keyboardID, int32 keyID, int32 illuminationMode |
| 11 | setNotification | none (empty payload) |
| 12 | setNotification | optInt32Array attributes |
| 13 | setNotification | int32 attribute |
| 14 | setRecognizerLanguage | int32 keyboardID, optString language |
| 15 | setRecognizerMode | int32 keyboardID, int32 recognizerMode |
| 16 | setTMDisplayState | bool displayState |
| 26 | yySet | optString key, optString value |

Replies and updates (service -> client):

| id | name | arguments (wire type name) | validity argument |
|---:|------|----------------------------|-------------------|
| 0 | asyncException | int32 errorCode, optString errorMsg, int32 requestType | none |
| 4 | genericSettingResponse | int32 keyboardID, int32 key, int32 value | none |
| 5 | lastKey | int32 keyboardID, int32 keyID, int32 keyState | none |
| 17 | updateCharacterEvent | int32 keyboardID, optString recognizedCharacters, int32 validFlag | 3rd |
| 18 | updateDisplayTurnMechStatus | int32 displayTurnMechStatus, int32 validFlag | 2nd |
| 19 | updateEncoder | int32 keyboardID, int32 keyID, int32 incrementCount, int32 validFlag | 4th |
| 20 | updateGesture | int32 keyboardID, int32 gestureId, int32 x, int32 y, int32 par1, int32 par2, int32 par3, int32 validFlag | 8th |
| 21 | updateKey | int32 keyboardID, int32 keyID, int32 keyState, int32 validFlag | 4th |
| 22 | updateProximity | int32 keyboardID, int32 distance, int32 validFlag | 3rd |
| 23 | updateRecognizerLanguage | int32 keyboardID, optString language, int32 validFlag | 3rd |
| 24 | updateRecognizerMode | int32 keyboardID, int32 recognizerMode, int32 validFlag | 3rd |
| 25 | yyIndication | optString key, optString value | none |

- [V] Payload sizes: updateGesture 32 bytes, updateKey 16, updateEncoder 16,
  updateProximity 12.
- [V] `handleCallMethod` throws a `MethodException` containing the invalid method ID for
  ids 1 to 3, 6 to 16 and anything above 25.
- [V-javap] In `handleCallMethod` case 20 the eight `getInt32()` results are
  stored to locals 4 to 11 and passed in the same order to
  `DSIKeyPanelReply.updateGesture(IIIIIIII)`: wire order = parameter order.
- [V] There is NO `updateGesture2`, `updateKey2`, `updateEncoder2`,
  `updateCharacterEvent2` or `updateKeyboardType` on the wire of this unit:
  the reply switch ends at 25, `DSIKeyPanelReply` and
  `org.dsi.ifc.keypanel.DSIKeyPanelListener` do not declare them, and the
  unit's table has 27 entries. The names occur in the image only as empty
  method bodies of `de.vw.mib.asl.internal.system.
  AslTargetSystemKeyPanelHandling` (`updateGesture2(IIIIZIIII)V`,
  `updateEncoder2(IIIII)V`, `updateCharacterEvent2`, `updateKeyboardType`,
  `updateRecognizerLanguage2`) and in its generated reflection accessor
  `de.vw.mib.reflection.mma.LR2a9f6f31d` (grep over the whole javap tree:
  these two files only). Nothing can call them through DSI.
- MIB2 comparison (from the MIB2 method table, 47 entries): entries 0 to 26 have
  the same names and parameters as the table above; MIB2 adds 27
  setActuator ... 31 updateGesture2 ... 38 updateKey2 and more. None of the
  ids above 26 exists here.

Validity argument values:

- [V-javap] `org.dsi.ifc.base.DSIListener`: `ATTRVALIDFLAG_UNKNOWN = 0`,
  `ATTRVALIDFLAG_VALID = 1`, `ATTRVALIDFLAG_INVALID = 2`.
- [V-javap] Bit 7 (0x80, `AbstractDispatcher.CONFIRMATION_FLAG = 128`) is a
  separate bit carried in the same int32. Every `update*` method of
  `de.esolutions.fw.dsi.keypanel.DSIKeyPanelDispatcher` does:
  With bit 7 set, the dispatcher clears the bit, sends the attribute to
  the unconfirmed listeners and moves them to the confirmed set. With bit 7
  clear, it sends the attribute to the confirmed listeners.
  A listener becomes "unconfirmed" when it calls `setNotification`
  (`AbstractProviderBase.setNotification` ->
  `dispatcher.addUnconfirmedNotificationListener`).
- [I] So the service answers a `setNotification` with one update per
  subscribed attribute that has bit 7 set (the current value, or a value
  flagged not valid), and later changes come without bit 7. Reasoning: with
  this dispatcher a listener never receives a plain update before one
  update with bit 7 has arrived for that attribute, and the HMI does receive
  keys. A client must therefore compute `valid = (validFlag & 0x7F) == 1`
  and must be ready for an update with bit 7 directly after subscribing.
- [V] All HMI handlers act only when the flag (after the XOR) equals 1:
  `AslTargetSystemKeyPanelHandling.updateKey / updateEncoder /
  updateGesture`, `AslTargetSystemProximity.dsiKeyPanelUpdateProximity /
  dsiKeyPanelUpdateGesture`, `AslTargetSystemCharacterRecognition.
  dsiKeyPanelUpdateCharacterEvent`, `AslTargetStartup.dsiKeyPanelUpdateKey`.

#### 5.1.3 Notification attributes

- [V-javap] `org.dsi.ifc.keypanel.DSIKeyPanel`: `ATTR_KEY = 1`,
  `ATTR_ENCODER = 2`, `ATTR_DISPLAYTURNMECHSTATUS = 7`,
  `ATTR_RECOGNIZERLANGUAGE = 8`, `ATTR_RECOGNIZERMODE = 9`,
  `ATTR_CHARACTEREVENT = 12`, `ATTR_GESTURE = 13`, `ATTR_PROXIMITY = 18`.
  The same eight values are `DSIKeyPanelProvider.attributeIDs`
  `{1, 2, 7, 8, 9, 12, 13, 18}` [V-javap].
- [V] Attribute id -> update method (the attribute number each
  `DSIKeyPanelDispatcher.update*` passes to its listener iterators):

| attribute | name | update method | reply id |
|---:|------|---------------|---:|
| 1 | ATTR_KEY | updateKey | 21 |
| 2 | ATTR_ENCODER | updateEncoder | 19 |
| 7 | ATTR_DISPLAYTURNMECHSTATUS | updateDisplayTurnMechStatus | 18 |
| 8 | ATTR_RECOGNIZERLANGUAGE | updateRecognizerLanguage | 23 |
| 9 | ATTR_RECOGNIZERMODE | updateRecognizerMode | 24 |
| 12 | ATTR_CHARACTEREVENT | updateCharacterEvent | 17 |
| 13 | ATTR_GESTURE | updateGesture | 20 |
| 18 | ATTR_PROXIMITY | updateProximity | 22 |

- [V] `genericSettingResponse`, `lastKey`, `asyncException` and
  `yyIndication` are not attributes: the dispatcher gives them to every
  response listener (`getResponseListenerIterator`).
- [V-javap] Request type constants (the `requestType` of `asyncException`):
  `RT_SETILLUMINATION 1000`, `RT_SETTMDISPLAYSTATE 1002`,
  `RT_SETRECOGNIZERLANGUAGE 1003`, `RT_SETRECOGNIZERMODE 1004`,
  `RT_SETGENERICSETTING 1005`, `RT_RESETDEVICE 1006`,
  `RT_REQUESTGENERICSETTING 1009`, `RT_REQUESTLASTKEY 1010`;
  `RP_GENERICSETTINGRESPONSE 2000`, `RP_LASTKEY 2001`.

How updateKey and updateGesture are distributed:

- [V] On the HMI side they are attribute-style. Every consumer subscribes
  first, and the adapter delivers an update only to listeners registered for
  that attribute (previous section).
- [I] The service keeps subscriptions per client and sends key, encoder and
  gesture updates only to clients that sent `setNotification` for attribute
  1, 2 or 13. Reasoning: the bit 7 mechanism needs the service to answer the
  subscribing client, and the HMI adapter sends `clearNotification(attr)`
  only when its last local listener of that attribute is gone
  (`AbstractProviderBase.clearNotification(int, DSIListener)`), which is
  pointless if the service broadcast everything. Not proven from Java; the
  service is native (section 5.1.6, point 1). A second client must send
  `setNotification` itself.

The `setNotification` calls the HMI makes:

- [V] Five HMI classes subscribe, all on instance 0:

| class, trigger | API call | attributes |
|----------------|----------|-----------|
| `asl.framework.internal.startupv7r.AslTargetStartup.registered("org.dsi.ifc.keypanel.DSIKeyPanel", inst)` (runs when the provider registers) | `setNotification(1, listener)` | 1 |
| `asl.internal.system.AslTargetSystemKeyPanelHandling.gotEvent` case 106 (power on) | `setNotification(new int[]{1, 2, 13}, this)` [V-javap] | 1, 2, 13 |
| `asl.internal.system.AslTargetSystemProximity.processPowerOnEvent` | `setNotification(new int[]{13, 18}, listener)` | 13, 18 |
| `asl.internal.system.AslTargetSystemCharacterRecognition.gotEvent` case 106 | `setNotification(new int[]{12, 8, 9}, listener)` | 12, 8, 9 |
| `asl.internal.phone.HsmPhonePhoneAvailability` (init) | `setNotification(1, listener)` | 1 |

- [V] These calls do not reach the wire one to one. They go through
  `asl.framework.internal.framework.dsi.proxy.DSIProxyTarget.
  prepareChangeNotification`, which keeps one mask per service instance and
  forwards only the attributes not yet subscribed, as ONE array call with
  the HMI's single skeleton listener (`mergeAttrs`, `mergeSetAttr`):
  - nothing new: no call is made (`handlerInvoke`: `flag = false` when the
    merged array is empty);
  - all eight attributes new in one call: the no-argument form (request 11);
  - else: `setNotification(int[], DSIListener)` -> `DSIKeyPanelProvider.
    setNotification(int[])` -> `DSIKeyPanelProxy.setNotification(int[])` =
    request 12. The single-attribute request 13 is never produced by this
    layer, also not for the `setNotification(1, listener)` calls.
  - Array element order is the iteration order of
    `de.vw.mib.collections.ints.IntOptHashSet` (default capacity 7, slot =
    value mod 7, iterated by rising slot), not the order in the source.
- [V] No HMI class subscribes attribute 7. The HMI's union is
  {1, 2, 8, 9, 12, 13, 18}.
- [V for each call, I for the order between calls] Resulting requests on a
  normal start, with payload bytes:
  1. request 12, attributes [1]: `00 00000001 00000001`
     (AslTargetStartup; first because `DSIProxyTarget.handlerInvoke` refuses
     every call until the provider is registered, and the registration
     event itself runs `registered()`).
  2. request 12, attributes [2, 13]: `00 00000002 00000002 0000000D`
     (KeyPanelHandling; {1, 2, 13} minus the already set 1).
  3. request 9 setGenericSetting(13, 109, mask):
     `0000000D 0000006D 000000FF`, then request 9 setGenericSetting(1, 109,
     mask): `00000001 0000006D 000000FF` (KeyPanelHandling, same handler,
     directly after its setNotification) [V-javap for 13, 109, 1].
     `mask = SystemKeyUtil.ABT_MASK_SETTING`: 69 in code, overridden to 255
     on this unit by `mmx1-app/eso/hmi/lsd/lsd.sh` line 301
     (`-Dde.vw.mib.asl.internal.util.SystemKeyUtil.abtMaskSetting=255`).
     The two further calls with key 108 are not made:
     `ABT_ZOOMSTEP_SETTING` stays -1 (no text file under `mmx1-app/eso` or
     `mmx1-mifs-stage2` sets the `abtZoomStepSetting` property).
  4. request 12, attributes [18]: `00 00000001 00000012` (Proximity;
     {13, 18} minus 13).
  5. request 12, attributes [8, 9, 12]:
     `00 00000003 00000008 00000009 0000000C` (CharacterRecognition).
  6. HsmPhonePhoneAvailability: nothing is sent (1 is already set).
  The order of 2 to 5 follows the order in which the ASL targets get event
  106; `ASLBasicActivator` lists KeyPanelHandling, Proximity,
  CharacterRecognition in that order. If a target ran before
  AslTargetStartup, the arrays would be [1, 2, 13] and [18, 13] (slot
  order) and AslTargetStartup would send nothing.
- [V] After the service deregisters, `DSIProxyTarget.
  serviceStateChangeHandler` clears all masks; only AslTargetStartup
  subscribes again on the next registration (the other targets subscribe on
  event 106 only).

#### 5.1.4 Parameter semantics

Constants are `org.dsi.ifc.keypanel.Constants` [V-javap for all KBD_, KST_,
GESTURE_, GCV_ values].

Keyboard (panel) ids, the first argument of every update except 18:

| id | name | id | name |
|---:|------|---:|------|
| 0 | KBD_INVALID | 8 | KBD_MFW_3GP |
| 1 | KBD_FCC | 9 | KBD_TOUCHPAD |
| 2 | KBD_FLC | 10 | KBD_REMOTE_FRONT |
| 3 | KBD_FRC | 11 | KBD_REMOTE_LEFT |
| 4 | KBD_MFW | 12 | KBD_REMOTE_RIGHT |
| 5 | KBD_JOY_STICK | 13 | KBD_TOUCHSCREEN_FRONT |
| 6 | KBD_JOY_STICK_LC | 14 | KBD_TOUCHSCREEN_REAR_LEFT |
| 7 | KBD_JOY_STICK_RC | 15 | KBD_TOUCHSCREEN_REAR_RIGHT |

- [V] Ids the HMI code refers to by value: 13 and 1 (`setGenericSetting`
  for both at start; `setRecognizerMode(13, ...)`), 1 together with key 3
  (`StatePhoneAvailabilityHandling.dsiKeyPanelUpdateKey`: `keyboardID == 1
  && keyID == 3 && keyState == 0`, traces the `HK_PHONE` press), 4 and 8
  (key and encoder events from these do not wake the display:
  `processKeyEvent`, `processEncoderEvent`: `if (i != 4 && i != 8)
  sendWakeupEvent()`).
- [I] So on this unit the face plate keys report as keyboard 1 (KBD_FCC),
  the steering wheel as 4 or 8, the touch screen as 13. The HMI does not
  filter gestures or keys by keyboard id anywhere else: `processTouchEvent`
  receives the id and never reads it.

updateGesture (reply 20). Handler: `AslTargetSystemKeyPanelHandling.
updateGesture` -> `processTouchEvent(keyboardID, gestureId, x, y, par1,
par2, par3)`; its trace line prints `Gesture: x: y: z:(par3) par1: par2:`.

| # | name | meaning |
|--:|------|---------|
| 1 | keyboardID | KBD_ id, expected 13 [I]; not evaluated by the HMI [V] |
| 2 | gestureId | GESTURE_ constant, table below |
| 3 | x | horizontal position, HMI screen pixels |
| 4 | y | vertical position, HMI screen pixels |
| 5 | par1 | per gesture, table below |
| 6 | par2 | per gesture, table below |
| 7 | par3 | per gesture ("z"), table below |
| 8 | validFlag | 1 = valid; bit 7 = confirmation (5.1.2) |

- [V] x and y are used unscaled as HMI pixel coordinates: the event is
  queued as `TouchEventImpl(type, x, y, zDelta, param1, param2)` and the
  widgets do `touchevent.getX() - viewmodel.get_x()`
  (`DefaultViewController.findAndSetTouchEventConsumingWidget`) and
  `Util.clamp(getX() - model.getAbsX(), 0, model.get_width())`
  (`DefaultTouchAreaController.consumeTouchEvent`).
- [V] The only range handling: `y` greater than
  `SCREEN_HEIGHT_TOUCH_BORDER_LIMIT` is replaced by that limit. The limit is
  `configManagerDiag.getDisplayDefault(0) - 10` [V-javap], property
  `displaydefault.resolutionheight`, which is 480 on this unit
  (`mmx1-app/eso/hmi/lsd/config/target/system.properties` lines 137 and 140:
  height 480, width 800). So y is capped at 470; x is not capped; there is
  no lower cap.
- [I] Range x 0 to 799, y 0 to 479, origin top left. Reasoning: the values
  are compared with widget rectangles of the 800 x 480 HMI without any
  transformation. The corner that is (0, 0) is not stated in code.
- [V] No pointer id and no finger count parameter exists. One finger and
  two finger input are different gesture ids (PRESS/DRAG/FLICK against
  PRESS2/DRAG2/FLICK2/ZOOM/ROTATE). No timestamp.

Gesture ids and what the HMI does with the parameters
(`processTouchEvent`, `lookupswitch` keys 0, 1, 3 to 12, 99 [V-javap];
`TouchEvent` type numbers from `de.vw.mib.event.TouchEvent`):

| id | name | HMI action | par1 | par2 | par3 |
|---:|------|------------|------|------|------|
| 0 | GESTURE_UNKNOWN | info log only | - | - | - |
| 1 | GESTURE_TAP | TouchEvent CLICK (2) at x, y; ends the touch | passed on as param1; widgets test `== 2` for a double click (`DefaultPictureViewerController`: `consumeClick2`) [I: tap count] | unused | unused |
| 2 | GESTURE_DOUBLETAP | no case: error log "Unknown Gesturecode" | - | - | - |
| 3 | GESTURE_RELEASE | TouchEvent RELEASE (0) at x, y; ends the touch | unused | unused | unused |
| 4 | GESTURE_PRESS | TouchEvent PRESS (1) at x, y; starts the touch | unused | unused | unused |
| 5 | GESTURE_DRAG | TouchEvent DRAG (3) at x, y | `(byte) par1` -> param1 | `(byte) par2` -> param2 | unused |
| 6 | GESTURE_FLICK | TouchEvent FLICK (4) at x, y | `(byte) par1` | `(byte) par2` | unused |
| 7 | GESTURE_ROTATE | `v = par1 \| (par2 << 8)`, sign-extended from 16 bits when `par2 & 0x80`; `steps = v / 90`; TouchEvent ROTATE (5) with param1 = steps when steps != 0; x, y not used | low byte of angle | high byte of angle | unused |
| 8 | GESTURE_PRESS2 | TouchEvent PRESS2 (6) at x, y, zDelta = par3 | unused | unused | zDelta |
| 9 | GESTURE_DRAG2 | TouchEvent DRAG2 (7) at x, y, zDelta = par3 | `(byte) par1` | `(byte) par2` | zDelta |
| 10 | GESTURE_FLICK2 | TouchEvent FLICK2 (8) at x, y, zDelta = par3 | `(byte) par1` | `(byte) par2` | zDelta |
| 11 | GESTURE_ZOOM | TouchEvent ZOOM (9) at x, y, zDelta = par3 | `(byte) par1` -> param1 | unused | zDelta |
| 12 | GESTURE_RIGHTCLICK | TouchEvent RIGHTCLICK (10) at x, y; counts as end of touch in `checkBordNetzSpannungsEinbruchAwarenessLevel` | unused | unused | unused |
| 99 | (no constant) | TouchEvent MOUSE_POSITION (99) at x, y | unused | unused | unused |

- [V] par1 and par2 of DRAG, FLICK, DRAG2, FLICK2 are cut to a signed byte
  before use. [I] They are the x and y movement since the previous event
  (range -128 to 127); the widgets feed them to "accumulators" next to the
  absolute position (`DefaultTouchAreaController`).
- [V] par3 of PRESS2 and ZOOM is multiplied by 4 by the consumers
  (`getZDelta() << 2` named `digitDistanceStartValue` in
  `DefaultPictureViewerController`, `getZDelta() * 4` in
  `DefaultTouchAreaController`). [I] It is the distance between the two
  fingers in units of 4 pixels.
- [V] `GCV_` bits, the value of generic setting 109
  (`GENERICSETTING_TOUCHSCREEN_FEATURES_ACTIVE`): `GCV_DRAG 1`,
  `GCV_FLICK 2`, `GCV_ROTATE 4`, `GCV_PRESS2 8`, `GCV_DRAG2 16`,
  `GCV_FLICK2 32`, `GCV_ZOOM 64`, `GCV_RIGHTCLICK 128`. The HMI sets 255
  (all) on this unit (5.1.3). [I] The mask selects which gesture ids the
  service generates; PRESS, RELEASE and TAP have no bit and are always sent.
- [V] Sequence the HMI logic assumes: PRESS (4) sets
  `touchscreenIsPressedCurrentlySoInhibitAnyHardkey`; TAP (1) and RELEASE
  (3) clear it and raise system event 387 (SYSTEM_USER_INTERACTION_STOPP).
  `lastReceivedGesture` not in {1, 3, 12} means "finger still down" (then
  the HMI synthesizes `processTouchEvent(13, 3, -1, -1, 0, 0, 0)` on a
  supply voltage drop). `AslTargetSystemProximity.processDsiUpdateGesture`:
  gesture 0 ignored, 1 and 3 = touch over, all others = touch in progress.
  [I] So a touch is PRESS, then any number of DRAG/FLICK/two finger
  gestures, then either RELEASE or TAP (TAP replaces RELEASE for a short
  touch). The MirrorLink path of this HMI is built the same way (CLICKED is
  sent as a release only, `MHIG-MIRRORLINK-HMI.md` section 4).
- [V] Touch is dropped by the HMI while the rotary push (key 16) is held
  ("DDS is pressed, dismissing TouchEvent") and while the display is in
  display-off mode.

updateKey (reply 21). Handler: `AslTargetSystemKeyPanelHandling.updateKey`
-> `processKeyEvent(keyboardID, keyID, keyState)`; log line
`HK Received: KBD[..] KEY[..] KST[..]`.

| # | name | meaning |
|--:|------|---------|
| 1 | keyboardID | KBD_ id |
| 2 | keyID | KEY_ constant, list below |
| 3 | keyState | KST_ constant |
| 4 | validFlag | 1 = valid; bit 7 = confirmation |

Key states:

| value | name | HMI handling (`processKeyEvent`) |
|---:|------|------|
| 0 | KST_RELEASED | stops the key's long-press timer; hard key event "released" (0), or "long released" (100) when a long press was seen for this key |
| 1 | KST_PRESSED | starts the key's long-press timer; hard key event "pressed" |
| 2 | KST_DOUBLEPRESSED | only key 50 (PTT): counted like a press for multi-press detection; other keys: no mapping, nothing happens |
| 3 | KST_LONGPRESSED | not forwarded; marks the key so that the next release becomes "long released" (keys other than 50) |
| 4 | KST_LONGPRESSED2 | as 3 |
| 5 | KST_LONGPRESSED3 | as 3 |
| 6 | KST_APPROACHED | no mapping, nothing happens |
| 7 | KST_ABANDONED | no mapping, nothing happens |
| 8 | KST_MOVED | no mapping, nothing happens |

- [V] There is no repeat state. Long press is produced inside the HMI: on
  KST_PRESSED it starts a timer (`SystemKeyUtil.LONGPRESS_TIMES`: 1900 ms
  for most keys, 500 ms for 10, 14, 36 to 39, 46 to 49, 800 ms for 42 and
  43, 1500 ms for 45, 2000 ms for 50); when it fires the HMI emits
  "long pressed" (3) and starts a second timer (`ULTRALONGPRESS_TIMES`:
  8000 ms, 1500 ms for the 500 ms group, 800 ms for 42 and 43) for
  "ultra long pressed" (4).
  HMI-internal states: `SystemKeyUtil.KST_LONGRELEASED = 100`,
  `KST_MULTIPRESSED = 101`. A client that wants long press must time it
  from PRESSED and RELEASED in the same way.
- [V] keyID 83 (KEY_TOUCHPANEL_GENERAL) is ignored completely.
- [V] Hard keys are dropped while a touch is in progress
  (`submitHardkeyFilteredWithTouchInteractionCheck`).
- [V] Arrays in the handler have 97 slots; keyID 97 and 98 would raise an
  index error that the dispatcher catches and logs.

Key ids (`org.dsi.ifc.keypanel.Constants`, value name):

    0 KEY_INVALID          1 KEY_MED              2 KEY_MAIL
    3 KEY_TEL              4 KEY_NAV              5 KEY_TRAFFIC
    6 KEY_CAR              7 KEY_SET              8 KEY_SK_NW
    9 KEY_SK_SW           10 KEY_PREV            11 KEY_SK_NE
   12 KEY_SK_SE           13 KEY_BACK            14 KEY_NEXT
   15 KEY_TUN             16 KEY_DDS             17 KEY_VOL
   23 KEY_JOYSTICK_M      24 KEY_JOYSTICK_N      25 KEY_JOYSTICK_NE
   26 KEY_JOYSTICK_E      27 KEY_JOYSTICK_SE     28 KEY_JOYSTICK_S
   29 KEY_JOYSTICK_SW     30 KEY_JOYSTICK_W      31 KEY_JOYSTICK_NW
   32 KEY_EJECT           33 KEY_DISPLAY_KEY     34 KEY_MFW_NO_KEY
   35 KEY_MFW_MENU        36 KEY_MFW_ARROW_RIGHT 37 KEY_MFW_ARROW_LEFT
   38 KEY_MFW_UP          39 KEY_MFW_DOWN        40 KEY_MFW_ROLLER_LEFT
   41 KEY_MFW_CANCEL      42 KEY_MFW_VOLUME_UP   43 KEY_MFW_VOLUME_DOWN
   44 KEY_MFW_ROLLER_RIGHT 45 KEY_MFW_AUDIOSOURCE 46 KEY_MFW_ARROW_A_UP
   47 KEY_MFW_ARROW_A_DOWN 48 KEY_MFW_ARROW_B_UP 49 KEY_MFW_ARROW_B_DOWN
   50 KEY_MFW_PTT_ON      51 KEY_MFW_PTT_CANCEL  52 KEY_MFW_INFO
   53 KEY_MFW_HOOK        54 KEY_MFW_HANGUP      55 KEY_MFW_OFFHOOK
   56 KEY_MFW_LIGHT       57 KEY_MFW_MUTE        58 KEY_MFW_JOKER1
   59 KEY_MFW_JOKER2      60 KEY_MFW_INIT        61 KEY_NUM_1
   62 KEY_NUM_2           63 KEY_NUM_3           64 KEY_NUM_4
   65 KEY_NUM_5           66 KEY_NUM_6           67 KEY_DISPLAY_2_KEY
   68 KEY_DRIVE_SELECT    69 KEY_EMERGENCY_CALL_1 70 KEY_EMERGENCY_CALL_2
   71 KEY_TP_ILLU_PRESET_KEYS          72 KEY_TP_ILLU_MAP_SCROLL_BUTTON
   73 KEY_TP_ILLU_MAP_RETURN_BUTTON    74 KEY_TP_ILLU_BORDERS
   75 KEY_TP_ILLU_HANDWRITING_SYMBOL   76 KEY_TP_ENCODER_X
   77 KEY_TP_ENCODER_Y    78 KEY_MENU            79 KEY_CLIMATE
   80 KEY_THREE_BA_1      81 KEY_THREE_BA_2      82 KEY_THREE_BA_3
   83 KEY_TOUCHPANEL_GENERAL 84 KEY_TIPDSIPLAYACTIVE 85 KEY_NAME
   86 KEY_TONE            87 KEY_TP              88 KEY_MUTE
   89 KEY_TPEG            90 KEY_SAT             91 KEY_TI
   92 KEY_SYSTEM          93 KEY_DMB             94 KEY_ROOF_1
   95 KEY_ROOF_2          96 KEY_ROOF_3          97 KEY_EAST
   98 KEY_WEST

(Values 18 to 22 are not defined. `KEY_TIPDSIPLAYACTIVE` is the spelling in
the image.)

Where keys become HMI events: `de.vw.mib.asl.internal.system.util.
SystemKeyUtil.createAndSubmitHardkeyEvent(keyID, state)` ->
`createAndSubmitHardkeyEventOld` on this unit (the `New` variant needs the
system property `de.vw.mib.asl.internal.util.SystemKeyUtil.
useKeyInhibitMode`; no text file under `mmx1-app/eso` or
`mmx1-mifs-stage2` and no string of efs-system.img sets it) ->
`ServiceManager.eventDispatcher.createAndSubmitHardkeyEvent(eventId)`. Event
names are from `generated.de.vw.mib.asl.internal.system.
ASLSystemHKEventConstants`. [V]

| keyID | released (0) | pressed (1) | long (3) | ultra long (4) | long released (100) | event family |
|---:|---:|---:|---:|---:|---:|------|
| 1 MED | 325 | 326 | 328 | 324 | 327 | HK_MEDIA_* |
| 3 TEL | 342 | 341 | 339 | 343 | 340 | HK_PHONE_* |
| 4 NAV | 360 | 361 | 307 | 359 | 362 | HK_NAV_* |
| 5 TRAFFIC | 264 | 263 | 261 | 265 | 262 | HK_TRAFFIC_* |
| 6 CAR | 304 | 303 | 299 | 305 | 302 | HK_CAR_* |
| 7 SET | 276 | 277 | 279 | 275 | 278 | HK_SETUP_* |
| 10 PREV, 47 MFW_ARROW_A_DOWN | 347 | 346 | 344 | 348 | 345 | HK_PREV_* |
| 14 NEXT, 46 MFW_ARROW_A_UP | 337 | 336 | 358 | 338 | 357 | HK_NEXT_* |
| 15 TUN | 281 | 282 | 355 | 280 | 356 | HK_RADIO_* |
| 16 DDS (rotary push) | 287 | 286 | 284 | 289 | 285 | DDS_EVENT_* |
| 17 VOL (volume knob push) | 295 | 294 | 292 | 298 | 293 | DDS_VOLUME_* |
| 32 EJECT | 335 | 266 | 268 | 334 | 267 | HK_EJECT_* |
| 44 MFW_ROLLER_RIGHT, 57 MFW_MUTE, 88 MUTE | 308 | 309 | - | - | - | HK_MUTE_* |
| 45 MFW_AUDIOSOURCE | HMI event 203 | - | HMI event 204 | - | - | (not a hard key event) |
| 50 MFW_PTT_ON | 353 | 352 | 349 | 354 | 350 | HK_PTT_* (101 multi press -> 351) |
| 78 MENU | 319 | 320 | 322 | 318 | 321 | HK_MENU_* |
| 79 CLIMATE | 269 | 306 | - | - | - | HK_CLIMATE_* |
| 86 TONE | 271 | 272 | 274 | 270 | 273 | HK_TONE_* |
| 87 TP | 260 | 259 | - | - | 260 | HK_TP_* |
| 89 TPEG | 475 | 474 | - | 476 | 473 | HK_TPEG_* |
| 93 DMB | 471 | 470 | - | 472 | 469 | HK_DMB_* |

- [V] Home, back, menu: the only one of the three with a mapping is
  KEY_MENU (78) -> HK_MENU_PRESSED 320 / HK_MENU_RELEASED 319. KEY_BACK (13)
  is in the group of case labels that falls to `default: break` (together
  with 2, 8, 9, 11, 12, 18 to 31, 33 to 43, 48, 49, 51 to 56, 58 to 77, 80
  to 85, 90 to 92): the HMI does nothing for it. No "home" key id exists in
  the constant list.
- [V] Keys 42 and 43 (steering wheel volume) are not sent as hard key
  events: on release, or every 200 ms while held past 800 ms, the HMI raises
  observer 480 (DDS_VOLUME_ROTATED) with +1 or -1 and system event 232.
- [V] Rotary push: keyID 16 (KEY_DDS). Press: DDS_EVENT_PRESSED 286, sets
  `ddsEventIsPressedCurrentlySoInhibitAnyTouchUpdates` (unless a touch is in
  progress) and raises system event 419 (SYSTEM_SCREEN_TOUCHED). Release:
  DDS_EVENT_RELEASED 287 (or 285 after a long press), system event 433
  (DDS_EVENT_WIDGET_TRIGGER_RELEASED), flag cleared.
- [V] Other direct users of updateKey: `AslTargetStartup.
  dsiKeyPanelUpdateKey` stores `keyID` of every valid KST_PRESSED in
  `StartupServiceManager.lastKeyPressed`; the phone states react to
  keyboard 1, key 3, state 0 (above).

updateEncoder (reply 19). Handler: `AslTargetSystemKeyPanelHandling.
updateEncoder` -> `processEncoderEvent(keyboardID, keyID, incrementCount)`;
trace line `ENCODER Keyboard: keyId: incrementCount:`.

| # | name | meaning |
|--:|------|---------|
| 1 | keyboardID | KBD_ id; 4 and 8 do not wake the display |
| 2 | keyID | which encoder: a KEY_ constant, 16, 17 or 44 |
| 3 | incrementCount | signed number of detents since the last update |
| 4 | validFlag | 1 = valid; bit 7 = confirmation |

- [V-javap] Encoder ids the HMI knows:
  - 16 (KEY_DDS), the menu rotary: `ticks = incrementCount` (multiplied by a
    view-set factor when `abs(ticks)` reaches a view-set threshold,
    `SystemKeyUtil.getDDSTicks(1, n)`; default off). `ticks > 0` ->
    rotation event DDS_EVENT_RIGHT (288) with `ticks`; otherwise
    DDS_EVENT_LEFT (283) with `-ticks`. Also observer 481
    (DDS_MENU_ROTATED), system events 386 and 419. Dropped while a touch is
    in progress.
  - 17 (KEY_VOL), the volume knob: `ticks > 0` -> DDS_VOLUME_RIGHT (296)
    with `ticks`, else DDS_VOLUME_LEFT (290) with `-ticks`; observer 480.
  - 44 (KEY_MFW_ROLLER_RIGHT): observer 480 and system event 232
    (VOLUME_CHANGE_THROUGH_MFL), no rotation event.
  - any other id: warning about an unexpected DDS encoder.
- [V] Sign: positive = "RIGHT". [I] Right = clockwise.
- [V] An update with incrementCount 0 takes the "LEFT" branch with 0 ticks.

Other updates, short:

- [V] updateProximity (22): `AslTargetSystemProximity.
  dsiKeyPanelUpdateProximity(keyboardID, distance, validFlag)`: only
  `distance > 0` (hand near) against `distance <= 0` is used.
- [V] updateCharacterEvent (17): the string is written to datapool 3631
  (`AslTargetSystemCharacterRecognition`). updateRecognizerLanguage (23) and
  updateRecognizerMode (24) are traced only.
- [V] updateDisplayTurnMechStatus (18): no subscriber, empty handler.
  `DISPLAYMECHSTATE_` values 0 closed, 1 open, 2 not in end position, 3
  closing, 4 opening, 5 service position.
- [V] Further constants: `ILLUMINATIONMODE_OFF 0, _ON 1, _SLOW_FLASHING 2,
  _NORMAL_FLASHING 3, _FAST_FLASHING 4`; `RECOGNIZERMODE_OFF 0,
  _MAP_PANNING 6, _RADIO 9, _RADIO_AND_MAP 10, _TEL 11, _FREETEXT 12,
  _NAV 13, _NAV_SPECIAL_CHARS 14, _TP_ENCODER_XY 16, _TP_ENCODER_DVD 17,
  _TP_ENCODER_FADER 18`; generic setting keys 101 to 109 for the touch
  screen: `CLICKTIME 101, DRAGSTEP 102, FLICKSTEP 103, MCLICKSTEP 104,
  MCLICKTIME 105, ROTATESTEP 106, RIGHTCLICKDURATION 107, ZOOMSTEP 108,
  FEATURES_ACTIVE 109` (the lower keys 1 to 66 concern the touch pad and
  are in `Constants.java`).

#### 5.1.5 Notes for a second client beside the HMI

- [V] The HMI sends no request in response to a key, encoder or gesture
  update. `AslTargetSystemKeyPanelHandling` calls the service only in its
  power-on handler (`setNotification`, `setGenericSetting`); no
  acknowledge or consume request exists in the interface. A listening
  client has nothing to answer.
- [I] Consequence: the service cannot know that a client "took" an event.
  Every subscribed client gets the same events; the HMI keeps acting on
  touches and keys while a second client reads them. Stopping the HMI from
  reacting is not a DSIKeyPanel matter.
- [V] Requests of the HMI that change state in the service:
  - `setGenericSetting(13, 109, 255)` and `setGenericSetting(1, 109, 255)`
    once at power on (gesture feature mask).
  - `setRecognizerMode(13, 12)` + `setRecognizerLanguage(13, <language>)`
    on ASL event 1073744430, `setRecognizerMode(13, 0)` on 1073744431,
    `setRecognizerMode(13, 0)` then `(13, 12)` on 1073744432
    (`AslTargetSystemCharacterRecognition`, handwriting input).
  - The HMI never calls `setIllumination`, `setTMDisplayState`,
    `resetDevice`, `requestLastKey`, `requestGenericSetting` or `yySet`
    (grep over all `de/vw`, `de/eso`, `generated` sources: the only callers
    are the generated reflection accessors).
- [I] These settings are per keyboard id, not per client (they carry a
  keyboardID and no client identity). A second client should send none of
  requests 8, 9, 10, 14, 15, 16: a different mask in setting 109 would
  remove gesture ids the HMI needs, recognizer mode 12 on keyboard 13
  would turn touches into character events, and `resetDevice` and
  `setTMDisplayState` have unknown effect on the panel.
- [I] Minimum for a listener: after the stub exists, send request 12 with
  attributes [1, 2, 13] (payload `00 00000003 00000001 00000002
  0000000D`), then read replies 21, 19, 20. Use the array form: it is the
  only form the HMI itself is known to send, so it is the one form the
  service is known to accept.
- [I] Do not send `clearNotification` in the no-argument form (request 1)
  unless per-client bookkeeping in the service is confirmed (5.1.6 point
  1). On shutdown, dropping the connection is enough for the HMI case: the
  HMI never clears its subscriptions either.
- [V] Ordering the HMI relies on: bit 7 update before plain updates of an
  attribute (5.1.2); PRESS before DRAG and before RELEASE or TAP; a key's
  RELEASED after its PRESSED (the long-press timer is stopped only by state
  0; without it the HMI reports long and ultra long presses).
- [V] The HMI handles each update on its own ASL thread after the adapter
  thread has queued it (`DSIProxyTarget.notifListenerInvHandler`); nothing
  flows back to the service, so a slow or absent second client cannot be
  seen by the HMI through this interface.

#### 5.1.6 Not settled by the code

1. Whether the native service keeps notification sets per client, and
   whether a second client's `setNotification` / `clearNotification`
   changes what the HMI receives. Observation: attach, send request 12
   [1, 2, 13], press a key and touch the screen; both the client log and
   the HMI must show the event. Then drop the client and check the HMI
   still gets keys.
2. What the service sends directly after `setNotification`: one update per
   attribute with bit 7 set is expected, but its validFlag low bits and its
   content (last key? zeros?) are unknown. Observation: log the first
   replies after request 12 as raw bytes.
3. The real coordinate range and origin of updateGesture on keyboard 13.
   Observation: touch the four corners, log x and y.
4. Which keyboardID and keyID the face plate keys, the rotary push and the
   two encoders really report on this unit (expected: keyboard 1; push 16,
   rotary encoder 16, volume encoder 17). Observation: press each key and
   turn each knob once in each direction, log replies 21 and 19. This also
   settles the sign of incrementCount for clockwise.
5. The gesture stream of one touch: whether a short touch is PRESS then
   TAP without RELEASE, how often DRAG arrives, the unit of par1/par2
   (assumed movement in pixels as a signed byte) and of par3 (assumed
   finger distance / 4), and what par1 of TAP holds. Observation: log one
   short tap, one long press, one drag, one two-finger pinch.
6. Whether the service ever sends KST 2 to 8 for the face plate keys.
   Observation: hold a key for several seconds and log reply 21.
7. Which of the HMI's two reply-service handles (1 or 2) appears in its
   stub creation for this interface. Observation: capture of the HMI's
   connection setup, or the transport section's reading of `Proxy` /
   `ProxyConnector`.
   [V] The reply instance named in CREATE_RRSTUB is the one held by the Proxy object (`ConnectionClientHandler.connectProxyWithReply` takes `proxy.getReplyService().getInstanceID()`), after `AgentWorker.registerReplyService` has applied the mask of section 3.1.
8. The order in which the ASL targets subscribe at start (5.1.3) is read
   from code paths, not from a run. It matters only to someone who
   emulates the service.

### 5.2 DSIDisplayManagement

Tags: [V] = read from the decompiled MHIG HMI (the decompiled MHIG Java packages),
cited as `Class.method`. [V-javap] = the constant was also read in the javap
text of the same class (`.../javap/`). [V-ems] = read from the unit's own
method table `mmx1-app/eso/ems_tables.zip`, member
`dsi.displaymanagement.ems_table.json` (decoded).
[V-str] = a string read with `strings` from the named native file.
[I] = inference, with the reasoning. "MIB2" marks a statement that is known
only for the later generation.

Direction: the HMI is the client. `DSIDisplayManagementProxy` sends requests,
`DSIDisplayManagementReplyService.handleCallMethod` receives replies. The
provider is the display manager process (`displaymanager -2nd libdmfw.so`).

#### 5.2.1 Identity

| item | value | source |
|---|---|---|
| request interface UUID | `0d85c3ca-aa14-5938-88df-8dcafa49fe81` | [V-javap] `comm.dsi.displaymanagement.DSIDisplayManagement.IPL_COMM_UUID` |
| request interface key | `7ac50fa4-e5a7-5fd6-bec7-11facc940593` | [V-javap] `...DSIDisplayManagement.IPL_COMM_INTERFACE_KEY` |
| reply interface UUID | `f20ac96e-5798-5645-b002-79c3f154460f` | [V-javap] `...DSIDisplayManagementReply.IPL_COMM_UUID` |
| reply interface key | `1a51aad5-8e25-5ca2-8ac7-8f4ab9e2c206` | [V-javap] `...DSIDisplayManagementReply.IPL_COMM_INTERFACE_KEY` |
| interface version, module version (both directions) | `"2.4.17"` | [V-javap] `IPL_COMM_INTERFACE_VERSION`, `IPL_COMM_MODULE_VERSION` in both classes; `org.dsi.ifc.displaymanagement.DSIDisplayManagement.VERSION` |
| interface name string (4th `ServiceInstanceID` argument, both directions) | `"dsi.displaymanagement.DSIDisplayManagement"` | [V] `DSIDisplayManagementProxy.<init>`, `DSIDisplayManagementReplyService.<init>` |
| call context names | `"PROXY.dsi.displaymanagement.DSIDisplayManagement"`, `"STUB.dsi.displaymanagement.DSIDisplayManagement"` | [V] same two classes (trace labels, not on the wire as far as these classes show) |

- [V] Request instance: `new ServiceInstanceID(IPL_COMM_UUID, i, IPL_COMM_INTERFACE_KEY,
  "dsi.displaymanagement.DSIDisplayManagement")`, where `i` is the first
  constructor argument of `DSIDisplayManagementProvider`
  (`DSIDisplayManagementProxy.<init>`, `DSIDisplayManagementProvider.<init>`).
- [V] The HMI uses instance number 0. Chain:
  `StartupWorkUnitPool.WORKUNIT_DISPLAY__GENERIC = new ContextInformationWorkUnit(
  new int[]{60}, new int[]{5134, 5135}, ...)`; `ContextInfo.startDSIByIds` ->
  `getServiceNameForId(60)` = `RuntimeGeneratedConstants.SERVICE_TS_NS[60]` =
  `Classnames.DSI_DISPLAYMANAGEMENT` (`DISPLAY_MANAGEMENT_S_IDX = 60`);
  `ContextInfo.getInstanceIdForDsi(60)` returns 0 because bit 31 of the id is
  clear; `DSIAdmin.startService(name, 0)` -> `createDispatcher(name, 0)` then
  `createProvider(name, ..., 0, dispatcher)` by reflection. On the ASL side
  `ASLDisplayManagementTarget.gotEvent` case 106 calls
  `DSIServiceLocator.getService(this, DSIDisplayManagement.class)`, which is
  `getService(target, typeIndex, 0)`. `RuntimeGeneratedConstants.INST_NMBS[60]`
  is 1 (one instance exists).
- [V] Reply-service handle rule: `DSIDisplayManagementReplyService.<init>`
  builds `new ServiceInstanceID(DSIDisplayManagementReply.IPL_COMM_UUID,
  nextDynamicHandle(), DSIDisplayManagementReply.IPL_COMM_INTERFACE_KEY,
  "dsi.displaymanagement.DSIDisplayManagement")`. `nextDynamicHandle()` is
  a pre-increment of the static counter `dynamicHandle`, which starts at 0, so the
  first object gets handle 1, the next 2, and so on; the handle is a
  per-process running number, not related to the request instance number.
- [V] Two reply-service objects are made per started provider:
  `DSIDisplayManagementDispatcher` holds one in its field `service`
  (registered with the agent in `AbstractProvider.registerDispatcher` through
  `agent.registerService(dispatcher.getService(), worker)`), and
  `DSIDisplayManagementProxy.<init>` makes a second one and hands it to
  `new Proxy(serviceinstanceid, replyService, context)`; `Proxy` registers that
  second one with its connector (`Proxy` line 102,
  `proxyConnector.registerReplyService(this.replyService, ...)`).
- [I] So in the HMI the reply service bound to the proxy has handle 2 and the
  dispatcher's own has handle 1, as long as the provider was started once.
  Reasoning: `DSIAdmin.startService` calls `createDispatcher` before
  `createProvider`, and `DSIAdmin.restartService` would consume two more
  handles. Which of the two instance ids travels in the stub-creation message
  is a transport question (section on CREATE_RRSTUB), not settled here.
  [V] The reply instance named in CREATE_RRSTUB is the one held by the Proxy object (`ConnectionClientHandler.connectProxyWithReply` takes `proxy.getReplyService().getInstanceID()`), after `AgentWorker.registerReplyService` has applied the mask of section 3.1.
- [I] A second client chooses its own reply handle; nothing in these classes
  ties the handle to a value the service checks. Not observed on a unit.
- Native cross-check (strings and file names only): the factory directory
  `mmx1-mifs-stage2/eso/lib/factories/` has `lib_0d85c3ca-aa14-5938-88df-
  8dcafa49fe81.so` and `lib_f20ac96e-5798-5645-b002-79c3f154460f.so`, both
  symlinks to `libdsidisplaymanagementproxy.so`; that library has the texts
  "dsi.displaymanagement.DSIDisplayManagement", "2.4.17",
  `IDL_MODULE=dsi.displaymanagement`, `IDL_MODULE_VERSION=2.4.17`,
  `FRAMEWORK_VERSION=5.7.4 MIB1MAIN I47 CI15` [V-str]. `libdmfw.so` has
  "dsi.displaymanagement.DSIDisplayManagement", "create 'DSIDisplayManagement,
  inst-no=%d master=%s" and `FRAMEWORK_VERSION=5.7.2 MIB1MAIN I47 CI15`
  [V-str]. The two interface keys were not found in either file (5.2.7
  item 7). The instance number the provider registers ("inst-no") is a
  run-time argument and is not visible in strings; [I] it is 0, because the
  HMI connects to instance 0 [V] and that connection is the one a production
  unit depends on for every context switch.

#### 5.2.2 Methods

Method id = the `short` passed to `Proxy.remoteCallMethod` (requests) or the
`case` label in `DSIDisplayManagementReplyService.handleCallMethod` (replies).
All ids below are [V-javap] (the pushed constant before each
`remoteCallMethod`, and the `tableswitch 30 to 44`). Requests and replies
share one index space, 0 to 44; the same numbering is in the unit's method
table, interface `DSIDisplayManagement`, 45 entries [V-ems]. Argument order
and wire types are [V] from the `put*`/`get*` call order in the two classes;
argument names are [V-ems] (the Java sources have no parameter names).
`int32` = `putInt32`, `string?` = `putOptionalString`, `int32[]?` =
`putOptionalInt32VarArray`.

Requests (HMI -> service):

| id | name | arguments in wire order |
|---|---|---|
| 0 | clearNotification | none (the serializable passed is `null`) |
| 1 | clearNotification | attributes: int32[]? |
| 2 | clearNotification | attribute: int32 |
| 3 | declareContexts | contextList: optional array of `DisplayContext` (5.2.3) |
| 4 | fadeToOpacity | cid: int32, displayID: int32, opacity: int32, fadingTime: int32 |
| 5 | getBrightness | cid: int32 |
| 6 | getColor | cid: int32 |
| 7 | getContrast | cid: int32 |
| 8 | getDisplayBrightness | displayID: int32 |
| 9 | getDisplayPower | displayID: int32 |
| 10 | getExtents | cid: int32 |
| 11 | getTint | cid: int32 |
| 12 | lockDisplay | displayID: int32 |
| 13 | setBrightness | cid: int32, value: int32 |
| 14 | setColor | cid: int32, value: int32 |
| 15 | setContrast | cid: int32, value: int32 |
| 16 | setDisplayBrightness | displayID: int32, percentage: int32 |
| 17 | setFramedropMode | cid: int32, displayID: int32, maxfps: int32 |
| 18 | setNotification | none (the serializable passed is `null`) |
| 19 | setNotification | attributes: int32[]? |
| 20 | setNotification | attribute: int32 |
| 21 | setOpacity | cid: int32, displayID: int32, opacity: int32 |
| 22 | setPosition | cid: int32, displayID: int32, xPos: int32, yPos: int32 |
| 23 | setTint | cid: int32, value: int32 |
| 24 | switchContext | contextID: int32, displayID: int32, sessionID: int32 |
| 25 | switchDisplayPower | displayID: int32, state: int32 |
| 26 | takeScreenshot | displayID: int32, fileName: string? |
| 27 | unlockDisplay | displayID: int32 |
| 28 | yySet | key: string?, value: string? |
| 29 | setCropping | displayID: int32, cid: int32, srcX: int32, srcY: int32, srcWidth: int32, srcHeight: int32, tgtX: int32, tgtY: int32, tgtWidth: int32, tgtHeight: int32 |

`cid` is the displayable id ("displayable" in the HMI's trace texts, for
example `ASLDisplayManagementTarget.setOpacity`: "setOpacity displayId ...
displayableId ... percentage ..."). [V] Note the argument order of
`setCropping`: displayID first, then cid; every other method that takes both
has cid first (`ASLDisplayManagementTarget.setCropping` passes
`(displayId, displayableId, ...)`, [V-ems] names agree).

Replies (service -> HMI):

| id | name | arguments in wire order |
|---|---|---|
| 30 | activeContext | contextID: int32, displayID: int32, sessionID: int32 |
| 31 | asyncException | errorCode: int32, errorMsg: string?, requestType: int32 |
| 32 | fadeComplete | cid: int32, displayID: int32 |
| 33 | fadeStarted | cid: int32, displayID: int32 |
| 34 | getBrightness | cid: int32, brightness: int32 |
| 35 | getColor | cid: int32, color: int32 |
| 36 | getContrast | cid: int32, contrast: int32 |
| 37 | getDisplayBrightness | displayID: int32, percentage: int32 |
| 38 | getDisplayPower | displayID: int32, state: int32 |
| 39 | getExtents | cid: int32, width: int32, height: int32 |
| 40 | getTint | cid: int32, tint: int32 |
| 41 | lockDisplayResult | resultCode: int32 |
| 42 | setCroppingResult | displayID: int32, cid: int32, srcX: int32, srcY: int32, srcWidth: int32, srcHeight: int32, tgtX: int32, tgtY: int32, tgtWidth: int32, tgtHeight: int32, result: int32 |
| 43 | unlockDisplayResult | result: int32 |
| 44 | yyIndication | key: string?, value: string? |

- [V] Any other id makes `handleCallMethod` throw
  a `MethodException` containing the invalid method ID.
- [V-ems] The method table has a second list, `DSIDisplayManagementListener`,
  with the same 15 replies numbered 0 to 14 in its own index space. The Java
  reply service does not use that numbering; it switches on 30 to 44.
- MIB2 (not this unit): the MIB2 table has 73 entries; its first 45 are equal
  to the 45 above. Ids above 44 do not exist here.
- [V] No reply carries a validity flag. This interface has no `update*`
  method and no `validFlag` argument (compare DSIMirrorLink, where each
  `update*` ends in `validFlag`). Source: the reply table above is complete
  ([V-javap] `tableswitch 30 to 44`, [V-ems] 45 entries), and
  `org.dsi.ifc.displaymanagement.DSIDisplayManagementListener` has exactly the
  13 methods 30 and 32 to 43. `asyncException(int, String, int)` is a method
  of the base interface `org.dsi.ifc.base.DSIListener`; `yyIndication` is
  called by reflection (`DSIDisplayManagementDispatcher.yyIndication`).
- [V] Fan-out inside the HMI: each reply is passed to every response
  listener registered for (listener class, instance 0)
  (`DSIDisplayManagementDispatcher.*`, `AbstractDispatcher.
  getResponseListenerIterator`). The only registered listener is the adapter
  of `ASLDisplayManagementTarget` (`gotEvent` case 106,
  `AdaptorFactory.createDSIListenerMethodAdapter` + `addResponseListener`).
  Reply `activeContext` ends in `ASLDisplayManagementTarget.
  dsiDisplayManagementActiveContext` (called from the generated reflection
  class `de.vw.mib.reflection.mma.LR227770590`). [I] The other replies map
  the same way, `xyz` -> `dsiDisplayManagementXyz`; reasoning: the target has
  public methods with exactly those names and no other caller.
- [V] Result codes used by `lockDisplayResult`, `unlockDisplayResult`,
  `setCroppingResult`: `org.dsi.ifc.displaymanagement.Constants`
  `RESULTCODE_OK = 0`, `RESULTCODE_NOT_OPERABLE = 1`, `RESULTCODE_ERROR = 2`,
  `RESULTCODE_NOT_SUPPORTED = 3`, `RESULTCODE_INVALID_RANGE = 4`. The HMI only
  tests `== 0` / `!= 0` (`ASLDisplayManagementTarget.
  dsiDisplayManagementLockDisplayResult`, `...UnlockDisplayResult`).
- [V] `requestType` of `asyncException` is one of the `RT_*` numbers of
  `org.dsi.ifc.displaymanagement.DSIDisplayManagement`: `RT_DECLARECONTEXTS =
  1000`, `RT_SWITCHCONTEXT = 1001`, `RT_SETOPACITY = 1002`, `RT_FADETOOPACITY
  = 1003`, `RT_SETPOSITION = 1004`, `RT_GETEXTENTS = 1005`,
  `RT_TAKESCREENSHOT = 1006`, `RT_LOCKDISPLAY = 1007`, `RT_UNLOCKDISPLAY =
  1008`, `RT_SWITCHDISPLAYPOWER = 1009`, `RT_GETDISPLAYPOWER = 1010`,
  `RT_SETDISPLAYBRIGHTNESS = 1011`, `RT_SETBRIGHTNESS = 1012`,
  `RT_GETBRIGHTNESS = 1013`, `RT_SETCONTRAST = 1014`, `RT_GETCONTRAST = 1015`,
  `RT_SETCOLOR = 1016`, `RT_GETCOLOR = 1017`, `RT_SETTINT = 1018`,
  `RT_GETTINT = 1019`, `RT_SETFRAMEDROPMODE = 1021`,
  `RT_GETDISPLAYBRIGHTNESS = 1022`, `RT_SETCROPPING = 1023`. The matching
  reply numbers `RP_*` (2000 to 2013) exist in the same class and are not
  sent on the wire by any code read here. [I] that the service fills
  `requestType` with these numbers: the name and the constant family are the
  only evidence; the HMI only prints the value
  (`dsiDisplayManagementAsyncException`).

#### 5.2.3 DisplayContext on the wire

[V] `DisplayContextSerializer.putOptionalDisplayContextVarArray` and
`putOptionalDisplayContext`; `org.dsi.ifc.displaymanagement.DisplayContext`
has the two fields `int id` and `int[] displayableList`.

The single argument of `declareContexts`:

| bytes | content |
|---|---|
| 1 | array flag: `putBool(array == null)`: 0x00 = array present, 0xFF = null. If 0xFF, nothing follows. |
| 4 | element count, `putInt32(array.length)`, big-endian |
| per element: 1 | element flag: `putBool(element == null)`: 0x00 = present, 0xFF = null (then nothing more for this element) |
| per element: 4 | `id`, int32 |
| per element: 1 | list flag (`putOptionalInt32VarArray`): 0x00 = list present, 0xFF = null (then nothing more for this element) |
| per element: 4 | number of displayables, uint32 |
| per element: 4 x n | displayable ids, int32 each, in array order |

Worked example 1, argument bytes of `declareContexts` (method id 3) with one
context {id 17, displayables [16, 56]}, 23 bytes:

```
00                array present
00 00 00 01       1 element
00                element 0 present
00 00 00 11       id = 17
00                displayableList present
00 00 00 02       2 displayables
00 00 00 10       16 (DISPLAYABLE_HMI)
00 00 00 38       56 (DISPLAYABLE_MIRRORLINK)
```

As one line: `00 00 00 00 01 00 00 00 00 11 00 00 00 00 02 00 00 00 10 00 00 00 38`.

Worked example 2, argument bytes of `switchContext(17, 0, session)` (method id
24), 12 bytes. With session = 0, the value the HMI always sends:

```
00 00 00 11       contextID = 17
00 00 00 00       displayID = 0
00 00 00 00       sessionID = 0
```

With a session number of the caller's choice, for example 0x4D314141:
`00 00 00 11 00 00 00 00 4D 31 41 41`.

[I] The displayables of a context go on the wire in the order of the Java
array at the moment of serialization. The HMI builds them unsorted (for
example `{16, 52, 19}`) and later sorts every list in place
(`ASLDisplayManagementTarget.getDisplayContext`, `Arrays.sort(displayContexts[k].
displayableList)` on first use). `declareContexts` is called before that, in
`processPowerOn`; if the DSI layer holds the call back until the provider is
connected, the sorted form could be sent instead. Not settled; the element
order has no known meaning to the service.

#### 5.2.4 Notification attributes

- [V] This interface has no notification attributes.
  `DSIDisplayManagementProvider.attributeIDs` is an empty integer array ([V-javap]:
  `iconst_0; newarray int; putstatic attributeIDs`),
  `org.dsi.ifc.displaymanagement.DSIDisplayManagement` defines no `ATTR_*`
  constant, and there is no `update*` reply (5.2.2).
- [V] The HMI subscribes to nothing on this interface. Its only uses of the
  service object are in `ASLDisplayManagementTarget` (`getService` +
  `addResponseListener` in `gotEvent` case 106, then the requests listed in
  5.2.5) and in `AslTargetSystemPowerManagementHandling` (`getService` in
  `setServiceForDisplay`, `switchDisplayPower(0, 0 or 1)` in
  `callSwitchDisplay`). Neither calls `setNotification` or
  `clearNotification` on it. (The `setNotification(9, listener)` in
  `gotEvent` case 106 is on `DSIPowerManagement`, attribute
  `ATTR_SPLASHSCREENANIMATION`.)
- [V] The six methods 0, 1, 2 (`clearNotification`) and 18, 19, 20
  (`setNotification`) still exist on the wire (5.2.2). With an empty
  attribute list `AbstractProviderBase.setNotification(DSIListener)` would
  send method 18 with no arguments; nothing calls it.
- [V-str] The provider has the texts "setNotification: requested attribute
  not implemented!" and "clearNotification received for attribute not in the
  notification matrix" (`libdmfw.so`). [I] So a `setNotification` with any
  attribute number is answered with an error trace or an `asyncException`,
  and a client has no reason to send one.
- Mapping of "updates" to replies: not applicable. All 15 replies are plain
  responses to requests (30 to 43) or the generic `asyncException` /
  `yyIndication`.

#### 5.2.5 Semantics, from the HMI's code

Displayable ids. [V] `org.dsi.ifc.displaymanagement.Constants` (55 `static
final` lines; second-reader comparison of this class: MHIG-MIRRORLINK-HMI.md
section 11). The same numbers are repeated in
`de.vw.mib.graphics.display.DisplayManager` (which spells 56 as
`DISPLAYBALE_MIRRORLINK` and omits 15, 46, 52, 54, 57).

| id | name | id | name |
|---|---|---|---|
| -1 | DISPLAYABLE_INVALID | 36 | DISPLAYABLE_HMI2 |
| 15 | DISPLAYABLE_RESERVED | 37 | DISPLAYABLE_FILE_VIDEO |
| 16 | DISPLAYABLE_HMI | 38 | DISPLAYABLE_COVERFLOW2 |
| 17 | DISPLAYABLE_REAR_VIEW_CAM | 39 | DISPLAYABLE_GOOGLE_EARTH |
| 18 | DISPLAYABLE_BROWSER | 40 | DISPLAYABLE_PUBLIC_SPLASHSCREEN |
| 19 | DISPLAYABLE_MAPVIEWER | 41 | DISPLAYABLE_3D |
| 20 | DISPLAYABLE_MAP_ROUTE_GUIDANCE | 43 | DISPLAYABLE_DIGITAL_VIDEOPLAYER_1 |
| 21 | DISPLAYABLE_MAP_INTERSECTION_VIEW | 44 | DISPLAYABLE_DIGITAL_VIDEOPLAYER_2 |
| 22 | DISPLAYABLE_MAP_3D_INTERSECTION_VIEW | 45 | DISPLAYABLE_REMOTE_HMI |
| 23 | DISPLAYABLE_MAP_JUNCTION_VIEW | 46 | DISPLAYABLE_JAPANMAP |
| 24 | DISPLAYABLE_MAP_LANDMARK_VIEW | 47 | DISPLAYABLE_FBAS_1 |
| 25 | DISPLAYABLE_DVD_VIDEO | 48 | DISPLAYABLE_FBAS_2 |
| 26 | DISPLAYABLE_TV_TUNER | 49 | DISPLAYABLE_FBAS_3 |
| 27 | DISPLAYABLE_AMI | 50 | DISPLAYABLE_MAP_IN_MAP |
| 28 | DISPLAYABLE_OPS | 51 | DISPLAYABLE_STREETVIEW |
| 29 | DISPLAYABLE_TV_AUX1 | 52 | DISPLAYABLE_CRUISING_RANGE |
| 30 | DISPLAYABLE_TV_AUX2 | 53 | DISPLAYABLE_TRAFFIC_INFORMATION |
| 31 | DISPLAYABLE_TV_VIDEOTEXT | 54 | DISPLAYABLE_REALISTIC_PICTURE |
| 32 | DISPLAYABLE_SIDE_VIEW_CAM | 55 | DISPLAYABLE_KANBAN |
| 33 | DISPLAYABLE_KOMBI_MAP_VIEW | 56 | DISPLAYABLE_MIRRORLINK |
| 34 | DISPLAYABLE_EXTERNAL_DVD_VIDEO | 57 | DISPLAYABLE_SFA |
| 35 | DISPLAYABLE_COVERFLOW | (42) | no constant |

Other constants of the same class [V]: `DISPLAYSTATE_UNKNOWN = -1`,
`DISPLAYSTATE_OFF = 0`, `DISPLAYSTATE_ON = 1` (argument `state` of
`switchDisplayPower` / `getDisplayPower`); result codes in 5.2.2.

Display ids. [V] `DISPLAYID_PRIMARY_DEFAULT = 0`, `DISPLAYID_SECONDARY = 1`,
`DISPLAYID_RSE_LEFT = 2`, `DISPLAYID_RSE_RIGHT = 3` (`Constants`). The HMI
sends 0 in every request ([V-javap] `iconst_0` at each call site) and logs an
error for a nonzero display ID in a `setOpacity` call or a
`DSIDISPLAYMANAGEMENT_ACTIVECONTEXT` reply.

Context ids. [V] They are private constants of `ASLDisplayManagementTarget`
only; `Constants` has none. A context id is a number the client invents and
binds to a displayable list with `declareContexts`.

| id | constant | displayables | declared when |
|---|---|---|---|
| 0 | DC_HMI | 16 | always |
| 1 | DC_HMI_MAPVIEW | 16, 19 | always |
| 2 | DC_HMI_AMI | 16, 27 | always |
| 3 | DC_HMI_REARCAM | 16, 17 | always |
| 4 | DC_HMI_MAP_CRUISING_RANGE | 16, 52, 19 | always |
| 5 | DC_HMI_MAP_IN_MAP_VIEW | 16, 50, 19 | High, or supplier 2/3 |
| 6 | DC_HMI_MAPINTERS3D_MAPVIEW | 16, 22, 19 | High, or supplier 2/3 |
| 7 | DC_HMI_JUNKTIONV_MAPVIEW | 16, 23, 19 | High, or supplier 2/3 |
| 8 | DC_HMI_DIGITAL_VIDEO1_HIGH | 16, 43 | High |
| 9 | DC_HMI_INTERNETBROWSER | 16, 18 | High, or supplier 2/3 |
| 10 | DC_HMI_MAP_KANBAN_STD_CHN | 16, 55, 19 | `isStdChina` |
| 11 | DC_HMI_MAP_REALISTIC_PIC_STD_CHN | 16, 54, 19 | `isStdChina` |
| 12 | DC_HMI_TV_TUNER_HIGH_JP | 16, 26 | High and `isNavJp` |
| 13 | DC_HMI_TV_VIDEOTEXT_HIGH_JP | 16, 31 | High and `isNavJp` |
| 14 | DC_HMI_TV_AUX_HIGH_JP | 16, 29 | High and `isNavJp` |
| 15 | DC_HMI_MAP_TRAFFIC_INFO_HIGH_JP | 16, 53, 19 | High and `isNavJp` |
| 16 | DC_HMI_MAP_KANBAN_HIGH_JP | 16, 55, 19 | High and `isNavJp` |
| 17 | DC_HMI_MIRRORLINK_STD2 | 16, 56 | supplier 2/3 only |
| 18 | DC_HMI_STREETVIEW_HIGH_EU | 16, 51 | High and not `isNavJp` |
| 19 | DC_HMI_GOOGLE_EARTH_HIGH_EU | 16, 39 | High and not `isNavJp` |
| 20 | DC_HMI_MAP_IN_MAP_GOOGLE_EARTH_HIGH_EU | 16, 50, 39 | High and not `isNavJp` |
| 21 | DC_HMI_MAPINTERS3D_GOOGLE_EARTH_HIGH_EU | 16, 22, 39 | High and not `isNavJp` |
| 22 | DC_HMI_JUNKTIONV_GOOGLE_EARTH_HIGH_EU | 16, 23, 39 | High and not `isNavJp` |
| 23 | DC_HMI_MAP_IN_MAP_TRAFFIC_INFO_HIGH_JP | 16, 53, 50, 19 | High and `isNavJp` |
| 24 | DC_HMI_MAPINTERS3D_MAPVIEW_TRAFFIC_INFO_HIGH_JP | 16, 53, 22, 19 | High and `isNavJp` |
| 25 | DC_HMI_JUNKTIONV_MAPVIEW_TRAFFIC_INFO_HIGH_JP | 16, 53, 23, 19 | High and `isNavJp` |

Source: [V] `ASLDisplayManagementTarget.declareDisplayContexts`; ids and
displayable numbers [V-javap] (the constant sequence of that method in the
javap text matches the table; a second reader gave the same md5,
MHIG-MIRRORLINK-HMI.md section 11).

What a High EU unit declares. [V] One `declareContexts` call with 15
elements, in this array order (element: context id {displayables as built}):

```
 0: 0  {16}            5: 5  {16,50,19}     10: 18 {16,51}
 1: 1  {16,19}         6: 6  {16,22,19}     11: 19 {16,39}
 2: 2  {16,27}         7: 7  {16,23,19}     12: 20 {16,50,39}
 3: 3  {16,17}         8: 8  {16,43}        13: 21 {16,22,39}
 4: 4  {16,52,19}      9: 9  {16,18}        14: 22 {16,23,39}
```

Which branch this unit takes, and how that is known:

- [V] `ServiceManager.highActivatorStarted` is true:
  `ASLHighEsolutionsActivator.start` sets it, and sets the supplier with
  `StartupServiceManager.setCurrentVariantInformation(1)`. So
  `getSupplier()` is 1 and the local `flag` (`supplier == 2 || supplier == 3`,
  Technisat / Delphi activators) is false: context 17 is not declared.
- [V] `ServiceManager.isNavJp` is false: it is set only in the two
  "VARIANT HIGH_JP" branches of `StartupVariantDecisionMachine.start`
  (`isIncluded(2048) && isExcluded(4096) && isExcluded(2)`). This unit has
  `asltarget.excludemask = 14384` (`mmx1-app/eso/hmi/lsd/config/target/
  system.properties` line 452; 14384 = 8192 + 4096 + 2048 + 32 + 16), which
  is `isExcluded(2048) && isExcluded(4096) && isIncluded(2)` = "VARIANT
  HIGH_EU". `isStdChina` is assigned in four places of the same method
  (decompile lines 108, 201, 297, 422), none of them inside a HIGH branch
  (lines 16 to 43 and 331 to 358).
- [V] The HIGH_EU start chain contains `WORKUNIT_DISPLAY__GENERIC`
  (`StartupVariantDefinition.buildHighFullEu_ESO_AndReturnInitialElement`:
  EARLY_CAR -> DISPLAY -> LSC), which starts DSI type 60 and sends event 106
  to ASL targets 5134 (`ASLDisplayManagementExternalTarget`) and 5135
  (`ASLDisplayManagementTarget`).
- [V] Context ids not declared on High EU: 10 to 17 and 23 to 25.

HMI request order at power-on. [V] `ASLDisplayManagementTarget.gotEvent`
case 106 -> `processPowerOn`: (1) `declareContexts(15 contexts)`; (2)
`initDataFromNamespaceEarly`: `setDisplayBrightness(0, percentage)` then
`getDisplayBrightness(0)`, held back until the HMI-ready acknowledge (event
40474) has arrived; (3) `getExtents(16)`; (4) `initFromPersistence`: for
displayable 43, `setBrightness`/`getBrightness`, `setContrast`/`getContrast`,
`setColor`/`getColor`, `setTint`/`getTint` (and the same for 27 when
`flagAmiAvailable` is set, for 17 without tint when `flagRVCAvailable == 1`).
`declareContexts` has this one call site; the HMI never declares again.

How the HMI chooses a context. [V] Views name displayables, not contexts.
`ViewCompositorImpl.switchViews` brackets every view change with
`beginDisplayContextSwitch(0)` + `enableDisplayable(16, 0)`, then the views'
own calls, then `endDisplayContextSwitch(0)`; `Canvas` widgets add their displayable
(`Canvas.enableDisplayable`). These calls go through
`de.vw.mib.graphics.display.internal.ASLDisplayManager` to ASL target 5134,
which forwards them as events 100001 to 100008 to target 5135
(`ASLDisplayManagementExternalTarget`; for displayable 56 it also sends
position, dimension and scale mode, events 100005, 100009, 100010, to the
MirrorLink target 8001).
`ASLDisplayManagementTarget.checkForSwitchContext` then sorts the enabled set
and `getDisplayContext` returns the id of the declared context whose sorted
list is equal to it. No equal list: warning that no display context matches, and
the result is 3 if the set contains 17, else 1 if it contains 19, else 0.
The switch is made only if the result differs from `currentContextId`, the
splash animation is finished (`splashScreenAnimationStatus == 2`) and HMI
ready was acknowledged. A map context is held in `queuedContextId` until the
map reports ready (event 40449).

`switchContext` and `sessionID`. [V] The HMI has two call sites, both
`switchContext(pendingContextId, 0, 0)` ([V-javap] `iconst_0 iconst_0`):
`ASLDisplayManagementTarget.switchContext(boolean)` (no lock needed) and
`dsiDisplayManagementLockDisplayResult` (after the lock). The third argument
is the constant `SESSION_DEFAULT = 0` [V-javap]. The HMI never uses another
session number.

- [V] The HMI does not match the reply to its request.
  `dsiDisplayManagementActiveContext(contextID, displayID, sessionID)` never
  reads `sessionID` and never compares `contextID` with `pendingContextId`.
  Every `activeContext` it receives is taken as the new state.
- [I] `sessionID` is an opaque number that the service copies from
  `switchContext` into the `activeContext` it sends for that switch, so that
  a caller can recognize its own switch. Reasoning: same name and position in
  request and reply [V-ems]; `libdmfw.so` has the trace format "answering SC
  %d, %d, %d" [V-str], three numbers like the three reply arguments. The
  echo itself was not read in code.

On `activeContext(contextID, displayID, sessionID)` the HMI does [V]
(`dsiDisplayManagementActiveContext`):

1. `currentContextId = contextID`; `oldDisplayLayer =
   getLayerForContext(contextID)` (0 HMI, 1 map, 2 rear-view camera, 3 video,
   4 browser; ids 4, 17 and every unknown id give 0).
2. Forgets cached video picture values and stops the two video timers.
3. If it had locked the display for this switch (`unlockDisplayPending`):
   sends `unlockDisplay(0)` and waits for `unlockDisplayResult`. Otherwise
   `endSwitchSequence()`: after the very first switch it releases a held
   display power state (`switchPendingDisplayState`, which may send
   `switchDisplayPower(0, state)`), stops the fallback timer, and if a context
   is queued it starts the next `switchContext` at once.

It does not redraw, does not re-evaluate its displayable set and does not
switch back by itself.

No `activeContext` within 10500 ms of a switch start [V]
(`SWITCH_CONTEXT_FALLBACK_TIMER_DURATION`, event 100104): if the display is
still locked the HMI sends `unlockDisplay(0)` first, then
`fallbackSwitchContext` repeats `switchContext` with the queued context, else
the last confirmed one, else 0, and starts the timer again.

On `asyncException(errorCode, errorMsg, requestType)` the HMI does [V]: one
warning trace "DSIDisplayManagement-ASYNC:ErrorCode[..] Text:'..'
RequestId[..]" (`dsiDisplayManagementAsyncException`). Nothing else; a failed
switch is only recovered by the fallback timer above.

`lockDisplay` / `unlockDisplay`. [V] The HMI locks display 0 around a
context switch only when the switch goes from a map context to a video
context or back (`hasDisplayToBeLockedDuringSwitchContext`: old layer 1 and
new layer 3, or old 3 and new 1). Sequence: `lockDisplay(0)` ->
`lockDisplayResult(resultCode)` -> `switchContext(ctx, 0, 0)` ->
`activeContext` -> `unlockDisplay(0)` -> `unlockDisplayResult(result)` -> end
of sequence. A non-zero `lockDisplayResult` makes the HMI switch without a
later unlock. A non-zero `unlockDisplayResult` is retried once with a second
`unlockDisplay(0)`, then logged as fatal.
[I] Meaning: while locked, the manager keeps the last composed picture on
screen, so the intermediate state of a switch between two hardware-layer
users is not visible. Reasoning: only the HMI's use and the name; the
provider strings identify only `DSIDisplayManagementImpl::lockDisplay`
and `unlockDisplay` [V-str]. A client that switches between HMI-layer contexts
(the HMI's own rule gives no lock for layer 0) has no need for it.

`setOpacity(cid, displayID, opacity)`. [V] The HMI sends a percentage, 0 to
100: `ASLDisplayManager.setDisplayableAlpha` converts an 8-bit alpha with
`alpha * 100 / 255`; `IBrowserController.reset` sends `setOpacity(18, 0,
100)`; the trace identifies the value as a percentage. [V-str] `displaymanager`
logs opacity changes with displayable ID, display ID and opacity. [I] 100 = opaque,
0 = invisible; what the service does with values outside 0 to 100 was not
read (`RESULTCODE_INVALID_RANGE = 4` exists).

`setPosition(cid, displayID, xPos, yPos)`. [V] The HMI sends the absolute
position of the widget that shows the displayable, in HMI pixels:
`Canvas.updateDisplayablePosition` passes `getAbsX()`, `getAbsY()`;
`IBrowserController.reset` sends `(18, 0, 0, 0)`; for the split-screen
displayables 22, 23 and 50 the values come from configuration
(`enableDisplayable`, `getNaviSplitScreenOptionDefaultInteger`). [I] Unit =
display pixels, origin top left of the 800 x 480 panel; reasoning: HMI widget
coordinates are passed unscaled. There is no size request in this interface:
`ASLDisplayManagementTarget.setDimension` and `setScaleMode` are empty; the
size of a displayable is the size of its window.

`getExtents(cid)` -> reply `getExtents(cid, width, height)`. [V] The HMI
stores a `Dimension` containing the width and height for each displayable ID
(`dsiDisplayManagementGetExtents`) and uses it as the size of that
displayable; until a reply for an id has arrived it uses the configured
default (`DEFAULT_RESOLUTION`) and asks again on every query
(`ASLDisplayManagementTarget.getExtents`). `ViewCompositorImpl.init` creates
the HMI's own surface with the extents of displayable 16. [V-str] provider
traces the ID, width and height in `libdmfw.so` and reports missing
windows by ID in `displaymanager`. [I] The reply is the pixel size of
the displayable's window as the manager knows it; what is replied for a
displayable without a window was not read.

Other requests the HMI sends [V]: `takeScreenshot(0, path)`
(`takeScreenshot`), `setCropping(0, cid, ...)` (event 100008),
`switchDisplayPower(0, 0 or 1)` (`AslTargetSystemPowerManagementHandling.
callSwitchDisplay`). Never sent by the HMI: `fadeToOpacity` (the provider
reports it as unimplemented [V-str]), `getDisplayPower`,
`setFramedropMode`, `yySet`, the notification methods.

#### 5.2.6 A second client beside the HMI

Does `declareContexts` replace or add?

- [V] The HMI side gives no answer: it declares once, the full list, and
  never again.
- [V-str] `libdmfw.so` logs `DSIDisplayManagementImpl::declareContexts`
  and the number of contexts it declares. The stage 1 `displaymanager`
  logs each declaration by context and displayable ID. Neither file has a text about removing, clearing or
  replacing contexts. The manager's own remote-control interface
  (`displaymanager.guimanager.remotecontrol.Interface`, method table in the
  same zip) declares one context per call: `DeclareContext(cid: int32, count:
  int32, dislpayableIDs: int32[])`, and has `GetContextsList()`,
  `GetContext(cid)`, `SwitchContext(cid)` [V-ems].
- [I] `declareContexts` adds: each element defines (or redefines) the context
  with that id, and contexts with other ids stay. Reasoning: stage 1 logs a
  declaration per context id and its native interface is per context;
  no "clear" wording exists. Confidence: moderate; the loop in
  `DSIDisplayManagementImpl::declareContexts` was not read (strings only), so
  a reset of the list before the loop is not excluded.
- Consequence for a client that must be safe in both cases: send one
  `declareContexts` that holds the HMI's 15 contexts exactly as listed in
  5.2.5 plus its own context. [I] This is correct under "add" (the 15 are
  redefined with equal lists) and under "replace" (nothing of the HMI's set
  is lost).

What a second client's `switchContext` does to the HMI's view:

- [V] HMI side: if an `activeContext` reaches the HMI's reply service, the
  HMI accepts it whatever its `sessionID` or `contextID` (5.2.5). After
  `activeContext(17, 0, s)` the HMI believes context 17 is active
  (`currentContextId = 17`, layer 0). It does nothing more at that moment.
  At its next view change `checkForSwitchContext` computes its own context
  (for example 0), sees that it differs from 17 and sends `switchContext(0,
  0, 0)`: the HMI takes the screen back. The trigger is any
  `ViewCompositorImpl.switchViews` and any `Canvas` that enables or disables
  its displayable, whether or not the user caused it. [I] Which HMI
  activities (popups, state changes) run through `switchViews` was not
  listed.
- [V] If such an `activeContext` arrives while the HMI waits for its own
  (sequence active), the HMI takes it as the end of its own sequence; the
  later, real one is processed the same way and leaves the HMI's state equal
  to the last reply received.
- [V] If no `activeContext` for the foreign switch reaches the HMI, the HMI
  keeps its old `currentContextId`. A view change that computes the same
  context sends nothing and logs that the ID stayed the same, so the
  foreign context stays on screen; a view change that computes another
  context sends `switchContext` and ends it.
- Not settled: whether the provider sends `activeContext` to every connected
  client or only to the caller. [V-str] The provider keeps a list of client
  reply proxies (`dsi::ServiceProviderBase::addListener(comm::Proxy&)`,
  `removeListener`). It logs the connecting agent and reports failed
  `listener_activeContext` forwarding, including an inactive listener proxy.
  The stub library logs connection and client counts. It also imports
  `dsi::ServiceProviderBase::isMyMasterAgentID(comm::AgentID const&)` and
  logs the new `DSIDisplayManagement` instance number and master. The unit's
  `dsiagentmapping.json` is `"*": [200, 500]`. What "master" changes for a client that is not agent 200 or 500
  (requests refused, replies not sent, or nothing) was not read.
- [V] There is no notification by which the HMI could learn the active
  context other than `activeContext` (5.2.4).

Minimal request sequence for mib1-aa. Preconditions outside this interface:
a comm connection, a proxy for (request UUID, instance 0) with a reply
service for the reply UUID, and a window whose caption is "56"
(see the display client notes in `MHIG-SINK-PATHS.md`). All calls are type 6 messages with the method
ids of 5.2.2.

To show displayable 56 full screen:

1. `declareContexts` (3): the HMI's 15 contexts in the order of 5.2.5,
   followed by the own context. Own context id: 17 is free on a High EU unit
   and the HMI already treats 17 as an HMI-layer context
   (`getLayerForContext`, `isMapDisplayContext`); any id above 25 is unknown
   to the HMI and is treated the same way (default branch). Displayable list:
   `[56]` to draw only the own window; `[16, 56]` (the Std2 MirrorLink
   definition) to keep the HMI window in the composition. [I] With `[16, 56]`
   the stacking order of 16 and 56 is decided by the manager, not by this
   interface; not read.
2. Optional, as the HMI does for the browser displayable: `setPosition(56, 0,
   0, 0)` (22) and `setOpacity(56, 0, 100)` (21).
3. `switchContext(ownContext, 0, session)` (24) with a non-zero `session`.
4. Wait for `activeContext(ownContext, 0, session)` (30). An
   `asyncException` (31) with `requestType` 1001 or no reply means the switch
   was not made ([V-str] `switchContext` reports the invalid context ID).

To give the screen back:

5. `switchContext(hmiContext, 0, session)` (24), where `hmiContext` is the
   `contextID` of the last `activeContext` seen that was not the own context,
   or 0 (`DC_HMI`) when none was seen. Wait for `activeContext`.
6. [I] If the HMI was not told about steps 3 and 5 it still believes its old
   context is active, which is true again after step 5 only when
   `hmiContext` is that context. With `hmiContext = 0` while the HMI believes
   1 (map), the map stays hidden until the HMI's next context change.
   Tracking the HMI's context from `activeContext` replies depends on the
   open point "who receives `activeContext`".

`lockDisplay` / `unlockDisplay` are not needed for this sequence (5.2.5).
`getExtents(16)` (10) -> `getExtents(16, width, height)` (39) is a
side-effect-free first request to prove the connection.

#### 5.2.7 Not settled by the code, and the observation that settles it

1. `declareContexts` replace or add. Observation: `DMRCClient -gcs` and
   `-gc <id>` before and after a second client's `declareContexts`; or the
   manager's context declaration messages in slog.
2. Whether the provider accepts requests from an agent that is not a master
   agent (200, 500). Observation: send `getExtents(16)` from the second
   client; reply 39, an `asyncException`, or silence.
3. Who receives `activeContext`: every connected client or the caller only.
   Observation: (a) the second client listens while the HMI changes view
   (map <-> menu) and notes whether reply 30 arrives with `sessionID` 0; (b)
   after the second client's switch, the HMI trace
   the trace from `dsiDisplayManagementActiveContext` names context 17.
4. Whether `sessionID` is echoed unchanged. Observation: reply 30 after a
   switch with a non-zero session.
5. Whether displayable 56 is known to the manager and where it is stacked
   relative to 16. Observation: a window with caption "56" plus a context
   `[56]` and one `[16, 56]`; look for missing displayable settings or an unknown displayable in slog; `DMRCClient -gd`.
6. What the service replies to `switchContext` with an undeclared id
   (`asyncException` with which `errorCode`, or nothing), and whether
   `activeContext` is sent before or after the new composition is on screen.
   Observation: switch to an undeclared id; time reply 30 against the screen.
7. Interface key: `7ac50fa4-...` / `1a51aad5-...` are the Java constants;
   they were not found in `libdmfw.so` or `libdsidisplaymanagementproxy.so`
   as text or as 32-bit words (the factory directory confirms the two UUIDs
   by the symlink names `lib_0d85c3ca-...so` and `lib_f20ac96e-...so`, and
   the library has `IDL_MODULE_VERSION=2.4.17`). Observation: the stub
   creation succeeds or the peer reports a key mismatch.
8. Which reply-service handle the HMI's proxy really sends (1 or 2, 5.2.1)
   and whether the service cares. Observation: a capture of the HMI's stub
   creation message, or success of the second client with an arbitrary
   handle.
   [V] The reply instance named in CREATE_RRSTUB is the one held by the Proxy object (`ConnectionClientHandler.connectProxyWithReply` takes `proxy.getReplyService().getInstanceID()`), after `AgentWorker.registerReplyService` has applied the mask of section 3.1.
9. `getExtents` for a displayable without a window; `setOpacity` outside 0 to
   100; unit and origin of `setPosition`. Observation: the replies and the
   screen.
10. Order of the displayable ids inside the HMI's `declareContexts` on the
    wire (as built or sorted, 5.2.3). Observation: a capture of the HMI's
    message 3; no functional effect is known.

### 5.3 DSIAudioManagement (and DSISound where needed)

Source: decompiled MHIG HMI (`lsd.jxe` sha256 7bba586c097f..., see
`docs/MHIG-MIRRORLINK-HMI.md` section 0). Paths are relative to
the decompiled MHIG Java packages unless stated. The HMI is the client
of both interfaces; the service is native (5.3.7).

Tags:

- [V] read from decompiled code, class.method cited.
- [V-javap] numeric constant, switch key or call order also read in the
  `javap/` bytecode text of the same class.
- [V-ems] argument name read from the image's own method table
  `mmx1-app/eso/ems_tables.zip` member `dsi.audio.ems_table.json` (sha256 of
  the zip 932237b5c96c..., copy of the member in
  the decoded DSI audio method table). The table lists, per
  interface, `"@name:@arg=type..."` and the method ordinal.
- [I] inference, with the reasoning.
- [MIB2] statement about the later generation, naming aid only.

Independent check of the constants: the pushed constants, string constants
and switch keys of `DSIAudioManagementProxy`, `DSIAudioManagementReplyService`,
comm `DSIAudioManagement`, `DSIAudioManagementReply`, `DSISound`,
`DSISoundReply`, `SoundUtil` and `HsmSoundConnectionHandling` have the same
md5 in the primary javap text and in the second converter's javap text
(the independent `javap` listing, see `docs/MHIG-MIRRORLINK-HMI.md` section 0).

#### 5.3.1 Identity

DSIAudioManagement:

| item | value | source |
|---|---|---|
| Java API | `org.dsi.ifc.audio.DSIAudioManagement`, `VERSION = "2.4.20"` | [V-javap] `org/dsi/ifc/audio/DSIAudioManagement` |
| listener API | `org.dsi.ifc.audio.DSIAudioManagementListener` | [V] |
| request interface UUID | `07302fa7-ae8e-5815-b570-33d89f0cfeaf` | [V-javap] `de/esolutions/fw/comm/dsi/audio/DSIAudioManagement.IPL_COMM_UUID` |
| request interface key | `9dec172b-a004-5427-a4cc-39f18a58277d` | [V-javap] `...DSIAudioManagement.IPL_COMM_INTERFACE_KEY` |
| reply interface UUID | `55183b6f-9e82-5a18-bfde-ed5ae24f6c1c` | [V-javap] `...DSIAudioManagementReply.IPL_COMM_UUID` |
| reply interface key | `db006bf0-acd2-5747-8415-366ba32075fe` | [V-javap] `...DSIAudioManagementReply.IPL_COMM_INTERFACE_KEY` |
| interface version, module version (both directions) | `"2.4.20"` | [V-javap] `IPL_COMM_INTERFACE_VERSION`, `IPL_COMM_MODULE_VERSION` |
| interface name string (both ServiceInstanceIDs) | `"dsi.audio.DSIAudioManagement"` | [V-javap] `impl/DSIAudioManagementProxy.<init>`, `impl/DSIAudioManagementReplyService.<init>` |
| call context names | `"PROXY.dsi.audio.DSIAudioManagement"`, `"STUB.dsi.audio.DSIAudioManagement"` | [V-javap] same two classes, `<clinit>` |

- [V] The proxy addresses `new ServiceInstanceID(UUID, instance, INTERFACE_KEY,
  "dsi.audio.DSIAudioManagement")` (`DSIAudioManagementProxy.<init>`);
  `instance` is the first constructor argument of
  `de.esolutions.fw.dsi.audio.DSIAudioManagementProvider`, which
  `de.esolutions.fw.dsi.admin.DSIAdmin.createProvider` passes on from
  `DSIAdmin.startService(String name, int instance)`.
- [V-javap] Instance number = 0. `StartupWorkUnitPool.WORKUNIT_AUDIO__GENERIC`
  starts the DSI id list `{35, 20, -2147352518, 58}`
  (`de/vw/mib/asl/framework/internal/startupv7r/StartupWorkUnitPool.<clinit>`);
  35 = `RuntimeGeneratedConstants.AUDIO_MANAGEMENT_S_IDX`, 20 = `SOUND_S_IDX`,
  and `SERVICE_TS_NS[35] = "org.dsi.ifc.audio.DSIAudioManagement"`,
  `SERVICE_TS_NS[20] = Classnames.DSI_SOUND`
  (`.../framework/dsi/util/RuntimeGeneratedConstants.<clinit>`).
  `ContextInfo.getInstanceIdForDsi(id)` returns 0 unless bit 31 of the id is
  set (then bit 17 -> 1, bit 18 -> 2, bit 19 -> 3); ids 35 and 20 have no high
  bits, so `ContextInfo.startDSI` calls `serviceadmin.startService(name, 0)`.
  `INST_NMBS[35] = 1` and `INST_NMBS[20] = 1` (one instance each). The ASL
  side asks for the same instance: `DSIServiceLocator.getService(Target,
  Class)` calls `getService(target, typeIndex, 0)`.
- [V] Reply-service handle rule. `DSIAudioManagementReplyService.<init>`
  builds `new ServiceInstanceID(reply UUID, nextDynamicHandle(), reply key,
  "dsi.audio.DSIAudioManagement")`; `nextDynamicHandle()` increments the counter before returning it
  on a static per-class counter that starts at 0, so the first object gets
  handle 1. TWO reply-service objects are made for one provider:
  `DSIAudioManagementDispatcher`'s field initialiser (`service = new
  DSIAudioManagementReplyService(this)`) and `DSIAudioManagementProxy.<init>`
  (`new DSIAudioManagementReplyService(dispatcher)`). `DSIAdmin.startService`
  calls `createDispatcher` before `createProvider`, so on the first start the
  dispatcher's object has handle 1 and the proxy's object has handle 2.
  The dispatcher's object (handle 1) is registered with
  `Agent.registerService(dispatcher.getService(), worker)`
  (`AbstractProvider.registerDispatcher`); the proxy's object (handle 2) is
  the `replyService` of the `de.esolutions.fw.comm.core.Proxy` and is
  registered by `Proxy.connectAsync` through
  `proxyConnector.registerReplyService`. Both deliver to the same dispatcher.
  A `DSIAdmin.restartService` makes a new pair (handles 3 and 4, and so on).
  Which of the two handles the proxy announces to the service at connect is
  decided in the Proxy/ProxyConnector core and is not answered in this
  section.
  [V] The reply instance named in CREATE_RRSTUB is the one held by the Proxy object (`ConnectionClientHandler.connectProxyWithReply` takes `proxy.getReplyService().getInstanceID()`), after `AgentWorker.registerReplyService` has applied the mask of section 3.1.
- [I] For a second client the rule that follows is: the reply-service handle
  is a number the client chooses for itself, unique among its own reply
  services of that interface; the HMI's choice (1, 2, ...) is not a value the
  service prescribes. Reasoning: the HMI derives it from a private counter
  and from nothing the service sends.

DSISound (short):

| item | value | source |
|---|---|---|
| Java API | `org.dsi.ifc.audio.DSISound` (`Classnames.DSI_SOUND`), listener `org.dsi.ifc.audio.DSISoundListener` | [V] |
| request interface UUID | `52b6f4b5-97c0-5b3f-9a7b-31a32aca2906` | [V-javap] `de/esolutions/fw/comm/dsi/audio/DSISound.IPL_COMM_UUID` |
| request interface key | `0a4da24f-b44a-5507-ae83-ae918d16a08a` | [V-javap] |
| reply interface UUID | `781e4762-ef2b-5a94-972a-3c284bdb0fd4` | [V-javap] `...DSISoundReply.IPL_COMM_UUID` |
| reply interface key | `e114fce1-06b6-5416-a949-57a6d78f9c5b` | [V-javap] |
| versions | `"2.4.20"` (interface and module, both directions) | [V-javap] |
| interface name string | `"dsi.audio.DSISound"` | [V-javap] `impl/DSISoundProxy.<init>` |
| instance | 0 (same derivation, id 20) | [V-javap] |
| reply handle | own static counter in `DSISoundReplyService`, same rule | [V] |

#### 5.3.2 DSIAudioManagement requests (HMI -> service)

Wire method id = the `short` passed to `Proxy.remoteCallMethod` in
`impl/DSIAudioManagementProxy`. Ids, serializer calls and their order
(first Java argument first) are [V-javap]
(`javap/de/esolutions/fw/comm/dsi/audio/impl/DSIAudioManagementProxy.txt`).
Argument names are [V-ems]; the Java classes carry no names. The ordinals in
the EMS table are the same numbers as the Java method ids for all 25 entries.

| id | name | arguments in wire order | argument bytes |
|---|---|---|---|
| 1 | `clearNotification()` | none (serializable is `null`) | 0 |
| 2 | `clearNotification(int[])` | OptionalInt32VarArray attributes | 1 + 4 + 4n |
| 3 | `clearNotification(int)` | int32 attribute | 4 |
| 5 | `fadeToConnection` | int32 connection, int32 terminal | 8 |
| 7 | `getActiveConnection` | int32 terminal | 4 |
| 8 | `getActiveEntertainmentConnection` | int32 terminal | 4 |
| 9 | `getVolumelock` | int32 connection, int32 terminal | 8 |
| 11 | `releaseConnection` | int32 connection, int32 terminal | 8 |
| 12 | `requestConnection` | int32 connection, int32 terminal, int32 group | 12 |
| 14 | `setNotification()` | none (serializable is `null`) | 0 |
| 15 | `setNotification(int[])` | OptionalInt32VarArray attributes | 1 + 4 + 4n |
| 16 | `setNotification(int)` | int32 attribute | 4 |
| 17 | `setVolumelock` | int32 connection, int32 terminal, bool active | 9 |
| 24 | `yySet` | OptionalString key, OptionalString value | variable |

- [V] Ids 0, 4, 6, 10, 13, 18 to 23 are not requests; they are the reply ids
  of 5.3.3. One ordinal space covers both directions: the ordinals follow the
  ASCII order of the method names of requests and replies taken together
  (`asyncException` 0 ... `yySet` 24).
- [V] The HMI calls exactly four of the functional requests: `requestConnection`,
  `releaseConnection`, `fadeToConnection`, `setVolumelock`, all from
  `de/vw/mib/asl/internal/sound/HsmSoundConnectionHandling` (5.3.5). No class
  under `de/vw/mib` calls `getActiveConnection`,
  `getActiveEntertainmentConnection`, `getVolumelock` or `yySet` (grep of
  `dsiAudioManagement.` call sites and of `yySet`).
- [V] Of the three `setNotification` forms the HMI can only emit 14 and 15,
  and of the `clearNotification` forms 1 and 2 (5.3.4).

Argument bytes of the calls the HMI makes, as examples (after the method id;
all integers big-endian):

| call | method id | argument bytes |
|---|---|---|
| `requestConnection(240, 1, 0)` | `00 0C` | `00 00 00 F0  00 00 00 01  00 00 00 00` |
| `requestConnection(20, 1, 0)` | `00 0C` | `00 00 00 14  00 00 00 01  00 00 00 00` |
| `setVolumelock(240, 1, true)` | `00 11` | `00 00 00 F0  00 00 00 01  FF` |
| `fadeToConnection(240, 1)` | `00 05` | `00 00 00 F0  00 00 00 01` |
| `setVolumelock(240, 1, false)` | `00 11` | `00 00 00 F0  00 00 00 01  00` |
| `releaseConnection(241, 1)` | `00 0B` | `00 00 00 F1  00 00 00 01` |
| `setNotification()` | `00 0E` | (none) |
| `setNotification({1, 2, 3})` | `00 0F` | `00  00 00 00 03  00 00 00 01  00 00 00 02  00 00 00 03` |

#### 5.3.3 DSIAudioManagement replies and updates (service -> HMI)

Wire method id = `case` label in
`impl/DSIAudioManagementReplyService.handleCallMethod`; ids and read order are
[V-javap] (`tableswitch 0 to 23`). Any other id throws
a `MethodException` for an invalid method ID. Argument names are [V-ems].

| id | name | arguments in wire order | kind |
|---|---|---|---|
| 0 | `asyncException` | int32 errorCode, OptionalString errorMsg, int32 requestType | response |
| 4 | `errorConnection` | int32 connection, int32 terminal, int32 errorCode | response |
| 6 | `fadedIn` | int32 connection, int32 terminal | response |
| 10 | `pauseConnection` | int32 connection, int32 terminal | response |
| 13 | `responseVolumelock` | int32 connection, int32 terminal, bool active | response |
| 18 | `startConnection` | int32 connection, int32 terminal | response |
| 19 | `stopConnection` | int32 connection, int32 terminal | response |
| 20 | `updateAMAvailable` | int32 aMAvailable, int32 sink, int32 validFlag | attribute 1 |
| 21 | `updateActiveConnection` | int32 connection, int32 terminal, int32 validFlag | attribute 2 |
| 22 | `updateActiveEntertainmentConnection` | int32 connection, int32 terminal, int32 validFlag | attribute 3 |
| 23 | `yyIndication` | OptionalString key, OptionalString value | response |

- [V] HMI tracing agrees with the EMS names. The connection handler
  `HsmSoundConnectionHandling$StateSoundConnectionHandlingConnectionHandling`
  logs connection errors with error and terminal IDs, and volume lock replies
  with connection, lock state and terminal. The
  `StateSoundConnectionHandlingInit.dsiAudioManagementAsyncException`
  trace includes the error code, text and request ID.
- [V] "response" rows are delivered to every listener registered with
  `addResponseListener` for the listener class
  (`DSIAudioManagementDispatcher.*` -> `getResponseListenerIterator`); no
  subscription is needed for them and the dispatcher does not match them to
  a request.
- [I] `asyncException.requestType` is taken to use the `RT_*` numbers of
  `org.dsi.ifc.audio.DSIAudioManagement` (reasoning: the EMS argument name
  and the constant prefix; no HMI code compares the value). The constants
  are [V-javap]: `RT_FADETOCONNECTION`
  1000, `RT_RELEASECONNECTION` 1001, `RT_GETACTIVECONNECTION` 1002,
  `RT_GETACTIVEENTERTAINMENTCONNECTION` 1003, `RT_REQUESTCONNECTION` 1004,
  `RT_SETVOLUMELOCK` 1005, `RT_GETVOLUMELOCK` 1006. (`RP_ERRORCONNECTION`
  2000, `RP_FADEDIN` 2001, `RP_PAUSECONNECTION` 2002, `RP_STARTCONNECTION`
  2003, `RP_STOPCONNECTION` 2004, `RP_RESPONSEVOLUMELOCK` 2006 exist as
  constants; they are not wire ids.) The audio ASL classes only trace an
  `asyncException`.
- [V] Valid flag of the three updates (last int32), handled in
  `DSIAudioManagementDispatcher.updateAMAvailable / updateActiveConnection /
  updateActiveEntertainmentConnection` (`AbstractDispatcher.CONFIRMATION_FLAG
  = 128`):
  - bit 7 set (`(flag & 128) == 128`): the message is the first answer to a
    `setNotification`. The dispatcher clears the bit (`flag ^= 128`),
    delivers to the listeners still in the unconfirmed list of that
    attribute and moves them to the confirmed list.
  - bit 7 clear: a change update; delivered to the confirmed listeners
    only. A listener that never got a bit-7 update for an attribute never
    receives the change updates of that attribute.
  - The remaining value is passed on unchanged. Its constants are
    `org.dsi.ifc.base.DSIListener.ATTRVALIDFLAG_UNKNOWN = 0`,
    `ATTRVALIDFLAG_VALID = 1`, `ATTRVALIDFLAG_INVALID = 2` [V]. None of the
    audio ASL handlers reads it (5.3.5).
  - [I] So the first update after a subscription is expected as 0x81 (valid,
    confirmation) and later ones as 0x01. Reasoning: the two definitions
    above; the value the native service really sends was not observed.

#### 5.3.4 Notification attributes and what the HMI subscribes to

| attribute id | constant | update reply (wire id) |
|---|---|---|
| 1 | `ATTR_AMAVAILABLE` | `updateAMAvailable` (20) |
| 2 | `ATTR_ACTIVECONNECTION` | `updateActiveConnection` (21) |
| 3 | `ATTR_ACTIVEENTERTAINMENTCONNECTION` | `updateActiveEntertainmentConnection` (22) |

- [V-javap] Constants: `org/dsi/ifc/audio/DSIAudioManagement`;
  `DSIAudioManagementProvider.attributeIDs = {1, 2, 3}`. The attribute to
  update mapping is the literal attribute id each `update*` method of
  `DSIAudioManagementDispatcher` passes to
  `getUnconfirmedNotificationListenerIterator` /
  `getNotificationListenerIterator`.
- [V] ASL-level subscriptions (each is a call on the ASL service proxy, not
  yet a wire call):

  | ASL class, place | call |
  |---|---|
  | `HsmSoundConnectionHandling$StateSoundConnectionHandlingInit.handle`, HSM entry (event 2) | `setNotification(new int[]{1, 2, 3}, listener)` [V-javap] |
  | `HsmSoundDPHandling$StateSoundDPHandlingInit.handle`, HSM entry | `setNotification(1, listener)` |
  | `HsmSoundDPHandling$StateSoundDPHandlingHandling.handle`, HSM entry | `setNotification(new int[]{2, 3}, listener)` |
  | `HsmSoundSetterHandling$StateSoundSetterHandlingInit.handle`, HSM entry | `setNotification(1, listener)` |
  | `HsmSoundSetterHandling$StateSoundSetterHandlingMain.handle`, HSM entry | `setNotification(new int[]{3, 2}, listener)` |
  | `HsmSoundWaveplayerHandling$StateSoundWaveplayerHandlingInit.handle`, HSM entry | `setNotification(1, listener)` |
  | `de/vw/mib/asl/internal/exboxm/TargetASLExBoxM` (line 335) | `setNotification(new int[]{1, 2}, listener)` |
  | `de/vw/mib/asl/internal/car/parkassistence/ASLCarParkingSystemHsmTarget.registerOnAudio` | `setNotification(3, listener)` |

- [V] What reaches the wire. All ASL calls go through
  `de/vw/mib/asl/framework/internal/framework/dsi/proxy/DSIProxyTarget.
  handlerInvoke` -> `prepareChangeNotification`, which keeps one attribute
  bit mask per ASL listener and one merged mask for the single skeleton-side
  listener. Only attributes that are new in the merged mask are forwarded
  (`mergeAttrs`, `mergeSetAttr`). If the set of new attributes has the same
  length as the interface's whole attribute list, the no-argument form is
  used (`aint.length == aint1.length` -> one-element argument array ->
  `setNotification(DSIListener)` -> `AbstractProviderBase.setNotification(
  DSIListener)` -> wire id 14). If it is empty, nothing is sent. Otherwise
  the array form is used (`CHANGE_NOTIF_IA_PTS` -> `setNotification(int[],
  DSIListener)` -> wire id 15 with the new attribute ids). The single-int
  form (wire id 16) is never produced by this path. The same holds for
  clearing (ids 1 and 2; an attribute is cleared on the wire only when no
  other ASL listener still has it, `mergeCleanAttr`).
- [I] Expected wire traffic at HMI start: one `setNotification()` (id 14),
  because the connection target (`ASL_SOUND_CONNECTION_TARGET` 1390000) is
  first in the target list of `WORKUNIT_AUDIO__GENERIC` (`{1390000, 1390001,
  1390002, 1390003, 1130000}` [V-javap]) and its first subscription names
  all three attributes. If another sound target ran its entry first, the
  wire would instead carry id 15 with `{1}` and later id 15 with `{2, 3}`
  (element order from an `IntOptHashSet`, not fixed). The start order of the
  targets inside the work unit was not traced; a service must accept 14 and
  15.
- [V] After a later attribute is first delivered, ASL listeners that
  subscribe afterwards are served from a cache
  (`NotificationDatapool.getTriggeredMsIds` / `trigger`), with no wire call.

#### 5.3.5 Semantics as the HMI uses them

##### Constants (`org/dsi/ifc/audio/Constants`)

All 196 constants of the class are identical in the Vineflower text and in
the javap text (mechanical comparison of name and value) [V-javap]; section
11 of `docs/MHIG-MIRRORLINK-HMI.md` records the same result against the
second converter.

Terminal, group, sink, availability, error:

| family | values |
|---|---|
| `TERMINAL_*` | `SINGLE_USER_DEFAULT_TERMINAL` 0, `FRONT_DRIVER_TERMINAL` 1, `FRONT_PASSENGER_TERMINAL` 2, `RSE_LEFT_TERMINAL` 3, `RSE_RIGHT_TERMINAL` 4 |
| `GROUP_*` | `SINGLE_USER_DEFAULT_GROUP` 0, `INTERNAL_MEDIEN_GROUP` 1, `AMFM_GROUP` 2, `TV_GROUP` 3, `DAB_GROUP` 4, `SDARS_GROUP` 5, `CDC_GROUP` 6, `DVDC_GROUP` 7 |
| `SINK_*` | `SINK_DEFAULT` 0 |
| `AMAVAILABLE_*` | `INITIALIZING` 1, `AVAILABLE` 3, `UNAVAILABLE` 4 |
| `ERRORCODE_RR_*` (`errorConnection.errorCode`) | `INTERNAL` 0, `REGISTRATION_MISSING` 1, `REQUEST_NOT_POSSIBLE` 2, `RESOURCE_NOT_AVAILABLE` 3, `AMPLIFIER` 4, `INVALID_SRC_SNK_ID` 5, `MISSING_AUDIBLE_TIMEOUT` 6, `STARTING_MIXER` 7, `NOT_IMPLEMENTED` 8 |

Connection labels (`CL_*`), complete list. ENT = entertainment, ANN =
announcement, FCT = function (mute, lowering, lock), SYS = speech input
(readings of the prefixes are [I] from the member names; `LC` is not
expanded anywhere in the image):

| value | name | value | name |
|---|---|---|---|
| 0 | `CL_UNDEFINED` | 1 | `CL_FCT_AMP_RELEASE_ALL` |
| 2 | `CL_FCT_AMP_WILDCARD` | 3 | `CL_FCT_AMP_MUTE_STANDBY` |
| 4 | `CL_FCT_AMP_ENTLOWERING_APS` | 5 | `CL_FCT_AMP_VOLUMELOCK` |
| 6 | `CL_FCT_AMP_MUTE_THEFTPROTECTION` | 7 | `CL_FCT_AMP_MUTE_DOWNLOADMENU` |
| 8 | `CL_FCT_AMP_MUTE_USER` | 9 | `CL_FCT_AMP_ENT_SUPPRESSION` |
| 10 | `CL_FCT_AMP_SUPPRESSION_MEDIA` | 11 | `CL_FCT_AMP_SUPPRESSION_RADIO` |
| 12 | `CL_ENT_AMP_TUNER_UKW` | 13 | `CL_ENT_AMP_TUNER_LW` |
| 14 | `CL_ENT_AMP_TUNER_MW` | 15 | `CL_ENT_AMP_TUNER_TI` |
| 16 | `CL_ENT_AMP_MEDIA_AUXIN` | 17 | `CL_ENT_AMP_MEDIA_AUXADAPTER` |
| 18 | `CL_ENT_AMP_MEDIA_CDA` | 19 | `CL_ENT_AMP_MEDIA_DVD` |
| 20 | `CL_ENT_AMP_MEDIA_MFP` | 21 | `CL_ENT_AMP_MEDIA_BTDEVICE` |
| 23 | `CL_ENT_AMP_MEDIA_DVD_DVDC` | 24 | `CL_ENT_AMP_MEDIA_CDA_DVDC` |
| 26 | `CL_ENT_AMP_TUNER_DAB` | 27 | `CL_ENT_AMP_MEDIA_DVBT` |
| 28 | `CL_ENT_AMP_TUNER_SDARS` | 29 | `CL_ENT_AMP_TUNER_IBOC` |
| 30 | `CL_ENT_AMP_PLAYBACK_TIM` | 31 | `CL_ANN_AMP_TA_TUNER_FM` |
| 32 | `CL_ANN_AMP_TA_TUNER_DAB` | 33 | `CL_ANN_AMP_PTY31_TUNER_FM` |
| 34 | `CL_ANN_AMP_PTY31_TUNER_DAB` | 35 | `CL_ANN_AMP_TUNER_DAB` |
| 83 | `CL_ANN_AMP_MENU_TTS_NAV` | 84 | `CL_ANN_AMP_MENU_TA_TUNER_FM` |
| 85 | `CL_ANN_AMP_MENU_TA_TUNER_DAB` | 86 | `CL_ANN_AMP_MENU_TTS_SDS` |
| 87 | `CL_ANN_AMP_MENU_PHONE_RINGER_OB` | 88 | `CL_ANN_AMP_MENU_HFP_RINGER_IB` |
| 89 | `CL_ANN_AMP_MENU_PHONE_VOICE` | 90 | `CL_ANN_AMP_MENU_HFP_VOICE` |
| 91 | `CL_ENT_AMP_MENU_PHONE_RINGER_MFP` | 92 | `CL_ANN_AMP_MENU_TONE_BEEP` |
| 93 | `CL_ANN_AMP_MENU_TONE_WARNING` | 94 | `CL_FCT_AMP_MENU_ENTLOWERING_APS` |
| 95 | `CL_ENT_AMP_PHONE_RINGER_MFP` | 96 | `CL_FCT_AMP_MUTEPIN` |
| 97 | `CL_ANN_AMP_PHONE_VOICE_VDA` | 98 | `CL_ANN_AMP_PHONE_RINGER_OB` |
| 99 | `CL_ANN_AMP_PHONE_VOICE` | 100 | `CL_SYS_AMP_PHONE_SPEECH_INPUT` |
| 101 | `CL_FCT_AMP_MUTE_PHONE_DOWNLINK` | 102 | `CL_LC_MUTE_TELEPHONY_GSM` |
| 103 | `CL_ANN_AMP_HFP_RINGER_IB` | 104 | `CL_ANN_AMP_HFP_VOICE` |
| 106 | `CL_FCT_AMP_MUTE_HFP_DOWNLINK` | 107 | `CL_LC_MUTE_TELEPHONY_BT` |
| 108 | `CL_FCT_AMP_BTHEADSET1` | 109 | `CL_FCT_AMP_BTHEADSET2` |
| 110 | `CL_FCT_AMP_BTHS1` | 111 | `CL_FCT_AMP_BTHS2` |
| 112 | `CL_ANN_AMP_TTS_SDS` | 113 | `CL_SYS_AMP_TTS_SDS_SPEECH_INPUT` |
| 114 | `CL_ANN_AMP_PLAYBACK_TTS_TMC_TEL` | 115 | `CL_ANN_AMP_PLAYBACK_TTS_TMC` |
| 116 | `CL_ANN_AMP_TTS_NAV_TEL` | 117 | `CL_ANN_AMP_TTS_NAV` |
| 118 | `CL_ANN_AMP_TTS_TMC_TEL` | 119 | `CL_ANN_AMP_TTS_TMC` |
| 120 | `CL_ANN_AMP_TONE_BEEP` | 121 | `CL_ANN_AMP_TONE_WARNING` |
| 122 | `CL_ANN_AMP_TONE_TOUCHSCREEN` | 123 | `CL_ANN_AMP_TONE_MESSAGING` |
| 124 | `CL_ANN_AMP_TTS_UGDO` | 125 | `CL_ANN_AMP_TTS_PHONEBOOK` |
| 126 | `CL_ANN_AMP_TTS_MESSAGING` | 127 | `CL_ANN_AMP_TTS_ONLINE` |
| 129 | `CL_ANN_AMP_TTS_TOUCHPAD` | 132 | `CL_ANN_AMP_MENU_TTS_TOUCHPAD` |
| 133 | `CL_FCT_AMP_MUTE_STANDBY_TEL` | 200 | `CL_FCT_AMP_MUTE_BTDEVICE` |
| 201 | `CL_ENT_AMP_MEDIA_MFP_BORDBOOK` | 210 | `CL_FCT_AMP_EMERGENCYCALL` |
| 211 | `CL_FCT_AMP_ABORT_MENU` | 212 | `CL_ANN_AMP_PHONE_VOICE_EC` |
| 213 | `CL_FCT_AMP_MUTEPIN_EC` | 214 | `CL_ENT_AMP_EXBOX_DMB` |
| 215 | `CL_ENT_AMP_EXBOX_AUXIN` | 216 | `CL_ENT_AMP_EXBOX_AUXADAPTER` |
| 217 | `CL_ENT_AMP_EXBOX_BTDEVICE` | 218 | `CL_ANN_AMP_EXBOX_PHONE` |
| 219 | `CL_ANN_AMP_EXBOX_SDS` | 220 | `CL_ANN_AMP_EXBOX_NAV_TEL` |
| 221 | `CL_ANN_AMP_EXBOX_NAV` | 225 | `CL_ANN_AMP_OCU_INFOCALL` |
| 226 | `CL_ANN_AMP_OCU_MANUAL_ECALL` | 227 | `CL_ANN_AMP_OCU_EMERGENCYCALL` |
| 228 | `CL_ANN_AMP_OCU_VOICEPROMPTS` | 230 | `CL_ANN_AMP_SFA_PRIO1` |
| 231 | `CL_ANN_AMP_SFA_PRIO2` | 232 | `CL_ANN_AMP_SFA_PRIO3` |
| 235 | `CL_ANN_AMP_NAV_POI` | 240 | `CL_ENT_AMP_MIRRORLINK` |
| 241 | `CL_ANN_AMP_MIRRORLINK_PHONE` | 242 | `CL_ANN_AMP_MIRRORLINK_NAV` |
| 243 | `CL_ANN_AMP_MIRRORLINK_SDS` | 244 | `CL_ANN_AMP_MIRRORLINK_ANNOUNCEMENT` |
| 250 | `CL_ANN_AMP_CARTONE_PRIO1` | 251 | `CL_ANN_AMP_CARTONE_PRIO2` |
| 252 | `CL_ANN_AMP_CARTONE_PRIO3` | | |

The HMI's own classification (`de/vw/mib/asl/internal/sound/SoundUtil`,
switch keys [V-javap]); the HMI's bookkeeping follows these sets, not the
`CL_ENT_` name prefix:

| predicate | labels |
|---|---|
| `isMediaSource` | 16, 17, 18, 19, 20, 21, 23, 24, 27, 201, 215, 216 |
| `isRadioEntertainmentSource` | 12, 13, 14, 26, 28, 29 |
| `isRadioAnnouncementSource` | 15, 31, 32, 33, 34 |
| `isRadioSource` | the two radio sets together |
| `isEntSource` | `isMediaSource` or `isRadioEntertainmentSource` or label 9 |

- [V] Label 240 (`CL_ENT_AMP_MIRRORLINK`), 30, 91, 95, 214 and 217 are NOT in
  `isEntSource`. For the HMI's sound target they are ordinary connections:
  no "one pending entertainment request" serialisation, and an
  `ASL_SOUND_RELEASE_CONNECTION` for them is forwarded to the service.

Labels the HMI sends for its own sources:

- [V] Media (`de/vw/mib/asl/internal/media/sound/MediaAudioManager.
  getAudioConnectionIdFromSourceId`, `requestAudioConnection4MediaSource`,
  `getAudioConnectionWithMediaCollector`): 20 `CL_ENT_AMP_MEDIA_MFP` for the
  media player sources (USB, SD and the default), 18 CD audio, 19 DVD,
  24 changer, 21 Bluetooth audio, 16 AUX in (215 if diagnosis feature flag 19
  is set), 17 AUX adapter / AMI (216 with feature flag 19), 9 as a transient
  (see below).
- [V] Radio (`de/vw/mib/asl/internal/radio/util/AudioConnectionUtils.
  getCorrespondingAudioConnection`): band 0 -> 13, band 1 -> 12 (both 29 in
  the NAR variant), band 2 -> 26 DAB, band 3 -> 28 SDARS.
- [V] MirrorLink (`MirrorLinkController.getAudioCLFromMirrorLinkAudioConnection`,
  `docs/MHIG-MIRRORLINK-HMI.md` section 6): 240 entertainment, 241 phone,
  242 navigation, 243 voice, 244 announcement.

##### Argument values the HMI sends

- [V-javap] `HsmSoundConnectionHandling.requestConnection(c)` ->
  `dsiAudioManagement.requestConnection(c, 1, 0)`: terminal 1 =
  `TERMINAL_FRONT_DRIVER_TERMINAL`, group 0 =
  `GROUP_SINGLE_USER_DEFAULT_GROUP`. This is the only call site of
  `requestConnection` in the HMI.
- [V-javap] `HsmSoundConnectionHandling.releaseConnection(c)` ->
  `releaseConnection(c, 1)`; `volumelockAndFadeToConnection(c)` ->
  `setVolumelock(c, 1, true)` then `fadeToConnection(c, 1)`;
  `setVolumelock(c, flag)` -> `setVolumelock(c, 1, flag)`.
- [V] The HMI ignores the terminal / sink argument and the valid flag in every
  reply and update handler (no handler reads its second or third `int`
  except for trace text).

##### ASL front end (how HMI components ask the sound target)

Events of `de/vw/mib/asl/api/sound/ASLSoundServiceIds` [V-javap for the four
ids used below]; the receiver is the sound connection target (target id
1390000, `ASLSoundAPIImpl` registers 4000002, 4000003, 4000004 on it):

| event | id | parameters | handled in |
|---|---|---|---|
| `ASL_SOUND_SET_CONNECTION` | 4000002 | int 0 connection, bool 1 "prevent fadeTo", bool 2 "answer on pause" | `...ConnectionHandling.handle` case 4000002 (and observer id 40134) |
| `ASL_SOUND_FADE_TO_CONNECTION` | 4000003 | int 0 connection | case 4000003 |
| `ASL_SOUND_RELEASE_CONNECTION` | 4000004 | int 0 connection | case 4000004 (and 40133) |
| `ASL_SOUND_SET_VOLUMELOCK` / `ASL_SOUND_RELEASE_VOLUMELOCK` | 4000011 / 4000012 | int 0 connection | cases 4000011, 4000012 |
| `ASL_SOUND_LOCK_CONNECTION` | 4000013 | int 0 connection, bool 1 lock | case 4000013 |
| `ASL_SOUND_AUDIO_CONNECTION_RELEASED` | 4000015 | int 0 connection | broadcast by the sound target on `stopConnection` |

Answer results are `de/vw/mib/genericevents/id/IdResult`: `OK` 0, `CANCEL` 11,
`ERROR` 12 [V].

##### State of the sound target (`HsmSoundConnectionHandling`)

- [V] Init state (`StateSoundConnectionHandlingInit`).
  `dsiAudioManagementUpdateAMAvailable(v, ..)`: `v == 3`
  (`AMAVAILABLE_AVAILABLE`, [V-javap]) -> transition to the
  connection-handling state, `amready = true`, on the first time event
  4000001 `ASL_SOUND_AUDIOMNGMNT_AVAILABLE` and observer event
  `ASL_SOUND_AUDIOMNGMNT_STATUS` = 1; on a later return to available a
  400 ms timer (100001) and then 4000006
  `ASL_SOUND_AUDIOMNGMNT_AVAILABLE_RESTORE_CONNECTIONS` and status 2. Any
  other value (1 initializing, 4 unavailable) -> back to the init state,
  4000005 `ASL_SOUND_AUDIOMNGMNT_UNAVAILABLE`, status 0,
  `clearPendingMapsAndConnections()`.
- [V] While not available: an `ASL_SOUND_SET_CONNECTION` for an `isEntSource`
  label is held (`pendingSetEntertainmentConnectionEvent`, only the latest
  one) and re-sent when the connection-handling state is entered; for any
  other label it is answered with result 11 and not sent; a release is
  dropped with a warning.
- [V] No request is sent to the service before `updateAMAvailable(3)`.

##### Request to audible, as the HMI does it

Common part, `StateSoundConnectionHandlingConnectionHandling.handle` case
4000002 [V]:

1. If `standby` is true and the label is 8: dropped. Otherwise the event is
   blocked and pre-set to result 12.
2. For an `isEntSource` label while another `isEntSource` request is not yet
   answered (`pendingEntConnection != -1`): the event is parked in
   `pendingEntConnectionEvent` (latest wins) and nothing is sent.
   Otherwise the event is stored in `pendingConnectionMap[label]` and
   `requestConnection(label, 1, 0)` is sent.
3. Label 8 additionally moves the state machine to `MuteRequested` unless an
   entertainment connection is currently paused.

What the service then sends, and what the HMI does with it:

- [V-javap] `startConnection(c, t)` -> `handleStartConnection(c)`. For c in
  {1, 3, 4, 5, 6, 7, 8, 100, 101, 106, 113, 200} nothing is sent back (the
  `lookupswitch` sends these straight to the common tail). For every other
  c: `pendingFadeToConnections.add(c)`, then
  - if there is no stored request for c, or the stored request has "prevent
    fadeTo" false: unless c == 9, the HMI sends `setVolumelock(c, 1, true)`
    and `fadeToConnection(c, 1)` at once;
  - if the stored request has "prevent fadeTo" true: no fade request now.
    The requester is answered with result 0 here if "answer on pause" is
    false, or if it is true and the event still carries the pre-set result
    12 (`checkForSentBackAndExecuteIfIndicated`); the requester later sends
    `ASL_SOUND_FADE_TO_CONNECTION`, which produces the same
    `setVolumelock(c, 1, true)` + `fadeToConnection(c, 1)` if c is still in
    `pendingFadeToConnections` (case 4000003; result 0, or 11 if c was
    neither pending nor the last faded-in connection).
  Common tail: for a media label event 4000000 `ASL_SOUND_MEDIA_IS_PAUSED`
  false; for an `isEntSource` label `currentlyPausedEntConnection = -1`;
  `handledAnsweredEntConn(c)` (clears the pending entertainment marker, or
  sends the parked entertainment request now).
- [V] `fadedIn(c, t)` -> `dsiAudioManagementFadedIn`: `lastFadedInConnection
  = c`; a stored request for c is answered with result 0 and removed;
  `handledAnsweredEntConn(c)`; then `setVolumelock(c, 1, false)` unless c
  was volume-locked by `ASL_SOUND_SET_VOLUMELOCK`.
- [V] `responseVolumelock(c, t, active)`: trace only. The HMI does not wait
  for it between `setVolumelock` and `fadeToConnection`.
- [V] `updateActiveConnection(c, ..)`: `standby = (c == 3)`,
  `currentConnection = c`, user-mute bookkeeping for label 8, event
  `ASL_MEDIA_AUDIO_IS_ON_TOP` for a media label, log line `" Audio
  foreground: c"`. `updateActiveEntertainmentConnection(c, ..)`:
  `previousEntConnection`, `currentEntConnection`, log line `" Audio
  entertainment: c"`, event 4000009 on a radio -> media change. Neither is
  awaited by the request path.

Minimal wire sequence for one source, in the order the code produces it [V
for each HMI step, the service steps are what the HMI code waits for]:

```
precondition   service: updateAMAvailable(3, sink, flag)          id 20
HMI            requestConnection(c, 1, 0)                         id 12
service        startConnection(c, 1)                              id 18
HMI            setVolumelock(c, 1, true)                          id 17
HMI            fadeToConnection(c, 1)                             id 5
service        fadedIn(c, 1)                                      id 6
HMI            setVolumelock(c, 1, false)                         id 17
(service       responseVolumelock per setVolumelock               id 13, traced only)
(service       updateActiveConnection / updateActiveEntertainmentConnection, ids 21 / 22, not awaited)
```

- [V] The requester's answer (result 0) is sent at `fadedIn` in the default
  case, at `startConnection` in the "prevent fadeTo" case, and at
  `pauseConnection` if "answer on pause" was set and the connection started
  in the paused condition.
- [I] The names say what the steps mean: `startConnection` = the manager has
  granted the connection and the source may start; `fadeToConnection` = the
  client declares the source ready and asks for the fade; `fadedIn` = the
  connection is audible. `ERRORCODE_RR_MISSING_AUDIBLE_TIMEOUT` (6) suggests
  the service times a granted connection that is never faded to; the HMI has
  no timer of its own on any of these steps.

Two traced sources:

- [V] MirrorLink entertainment (`MirrorLinkController.requestAudioConnection`):
  `ASL_SOUND_SET_CONNECTION(240, prevent = false, answerOnPause = false)`,
  answer event 100003. This is the default case above: the sound target
  fades in by itself on `startConnection(240, 1)`; the answer comes at
  `fadedIn(240, 1)`; `StateIdle` (100003) then calls
  `handleSoundSetAudioConnectionResponse(label, result == 0)`.
- [V] Media (USB, SD, CD and the others). `MediaSourceController.
  prepareSetMediaActive` -> `MediaAudioManager.requestAudioConnection4MediaSource`
  -> `sendAudioConnectionRequest(c, prevent = true, answerOnPause = true)`,
  answer event 100011. On result 0 `TargetMedia` (case 100011) calls
  `activateMediaSourceAfterAudioConnectionStarted(c)`, which starts or
  resumes playback (`MediaSourceController.
  activateMediaSourceAfterAudioConnectionStartedEM`); when playback runs,
  `MediaAudioManager.requestMediaFadeIn` sends
  `ASL_SOUND_FADE_TO_CONNECTION(lastAudioConnection)`, answer event 100007
  (`MediaPlayback`, `MediaSourceController`). If the fade request is
  answered 11, it is repeated at `ASL_MEDIA_AUDIO_IS_ON_TOP`
  (`handleAudioOnTop`). If the wanted label equals the last requested one
  and user mute is not active, media first requests label 9
  (`CL_FCT_AMP_ENT_SUPPRESSION`) and requests the real label when 9 is
  reported started.
- [V] Radio (`AudioConnectionUtils.requestAudioConnectionForBand`): prevent =
  true only for bands 0 and 1, answerOnPause = true; fade through
  `requestFadeIn` -> 4000003.

##### Negative answers

- [V] `errorConnection(c, t, e)` -> `dsiAudioManagementErrorConnection`: a
  warning line, for a media label `ASL_SOUND_MEDIA_IS_PAUSED` false, and
  `handledAnsweredEntConn(c)`. The stored request for c is NOT answered and
  not removed: the requester's event stays blocked with result 12 until a
  later `startConnection` / `fadedIn` / `stopConnection` for the same label
  or until the audio manager becomes unavailable
  (`clearPendingMapsAndConnections`). No retry is made by the sound target.
- [V] `stopConnection(c, t)` while a request for c is still stored and c is
  not a media label, not a radio label and not 9: the requester is answered
  with result 11 ("stopped without ever been faded in (FCT-Con which is not
  fadedIn, or due to higher priority connection in foreground)").
- [V] `asyncException`: trace only.
- [V] Requesters: `MirrorLinkController.handleSoundSetAudioConnectionResponse`
  acts on `result == 0` only; `TargetMedia` case 100011 acts on result 0
  only; neither retries on another result.

##### Pause and stop (the intermediate conditions)

- [V] `pauseConnection(c, t)` -> `handlePauseConnection`: c is removed from
  `pendingFadeToConnections`; a stored request with "answer on pause" is
  answered with result 0; for an `isEntSource` label
  `currentlyPausedEntConnection = c`; for a media label events
  `ASL_SOUND_MEDIA_IS_PAUSED` true and `ASL_SWITCH_FROM_TO_MEDIA_CONNECTION`
  false and a move to the `Switched2NonMedia` state. Nothing is sent to the
  service.
- [I] `pauseConnection` is how the service reports that a connection is
  kept but displaced by a connection of higher priority (an announcement
  over entertainment, mute over entertainment). Reasoning: the HMI treats a
  paused entertainment label as still current, keeps its volume data and
  waits for a new `startConnection` for the same label; on that the whole
  start branch runs again, including a new `setVolumelock` +
  `fadeToConnection`.
- [V] `stopConnection(c, t)` -> `dsiAudioManagementStopConnection`: c leaves
  `pendingFadeToConnections`; broadcast `ASL_SOUND_AUDIO_CONNECTION_RELEASED
  (c)` (4000015) to its observers (radio AM/FM, speech, MirrorLink, navigation,
  browser, ExBoxM); answer 11 as above when applicable; for a media label
  `ASL_SOUND_MEDIA_IS_PAUSED` false; for an `isEntSource` label
  `currentlyPausedEntConnection = -1`. Nothing is sent to the service.
- [V] There is no "fade out" or "mute" message in the interface. Mute is a
  connection of its own: label 8 (`CL_FCT_AMP_MUTE_USER`) is requested and
  released like any function connection (`requestMute`, `ASL_SOUND_PIN_MUTE`
  1073743098), 3 (`CL_FCT_AMP_MUTE_STANDBY`) is requested when system sound
  is not audible and released when it is (`applySystemSoundAudibleStatus`),
  6 for theft protection (`dsiSoundUpdateMuteTheftProtection`), 96 and 97
  for the mute pin (`requestReleaseMutPinConnections`). The effect on an
  entertainment connection shows up as `pauseConnection(ent)` and
  `updateActiveConnection(8)` or `(3)`.

##### Release

- [V] `ASL_SOUND_RELEASE_CONNECTION(c)` (case 4000004):
  - c in `isEntSource`: nothing is sent; a warning "Release connection called
    for an entertainment connection". The HMI never releases a media or
    radio entertainment label. Such a connection ends only by being replaced
    (the service sends `stopConnection` for it when another entertainment
    label is requested [I], reasoning: the handler for `stopConnection` and
    the absence of any release path).
  - any other c, not locked by `ASL_SOUND_LOCK_CONNECTION`:
    `releaseConnection(c, 1)`, the event result is set to 0 at once. No
    reply is awaited; the later `stopConnection(c, 1)` is handled as above.
  - locked c: result 11, nothing sent.
- [V] MirrorLink never asks for the release of 240
  (`MirrorLinkController.releaseAudioConnection`: the `switch` skips 0 and
  240); it releases 241 to 244. Because 240 is not in `isEntSource`, the
  sound target would forward a release of 240 if some component sent one.

#### 5.3.6 A second client beside the HMI

What the HMI code shows:

- [V] No message of the interface carries a client, owner or request id.
  A connection is named by (connection label, terminal) only, in requests
  and in replies. The two "active" attributes are one value each per
  terminal.
- [V] The HMI does not match replies to its own requests on any layer:
  `DSIAudioManagementDispatcher` hands every response to all response
  listeners; `DSIProxyTarget.resListenerInvHandler` skips its request
  tracking for this interface because
  `"org.dsi.ifc.audio.DSIAudioManagement"` is in
  `CompileGeneratedConstants.NON_SYNC_SERVICE_TS_NS` and calls
  `invokeResponseListeners(-2, ...)` (all listeners);
  `HsmSoundConnectionHandling.handleStartConnection` has an explicit branch
  for a started connection with no stored request.
- [V] Consequence inside the HMI: if the HMI receives `startConnection(c, t)`
  for a label it did not request and c is not one of {1, 3, 4, 5, 6, 7, 8,
  9, 100, 101, 106, 113, 200}, it sends `setVolumelock(c, 1, true)` and
  `fadeToConnection(c, 1)` itself, and after `fadedIn(c, t)` it sends
  `setVolumelock(c, 1, false)`.
- [V] What the HMI does with the updates when the active connection is one
  it did not request:
  - `updateActiveConnection(c)`: `currentConnection = c`, `standby = (c ==
    3)` (`HsmSoundConnectionHandling`); display data only in
    `HsmSoundDPHandling.dsiAudioManagementUpdateActiveConnection` (datapool
    1472 and 1468; an unknown label gives the default values 0 and 1);
    `HsmSoundSetterHandling` and `TargetASLExBoxM` store the value.
  - `updateActiveEntertainmentConnection(c)`: `currentEntConnection = c`;
    `HsmSoundDPHandling` writes source class 0 to datapool 1470 for a label
    outside its lists (240 is outside) and stores c;
    `HsmSoundSetterHandling` makes c the connection for sound settings and
    for the switch-on volume; park assist asks `DSISound.getMenuVolEntRange(1)`
    once.
  - `stopConnection(own label)` after the other client's request replaced
    an HMI entertainment label: the handling of "Pause and stop" above;
    no request is sent.
  - [V] None of these handlers, and none of the observers of 4000015 read
    for this section (`StateAmFmActive` only clears a flag for label 13),
    re-requests the HMI's previous entertainment label. The HMI asks again
    only when one of its components is activated again (user selects a
    source, `ASL_ENTERTAINMENT_MANAGER_ACTIVATE` 1400003 ->
    `TargetMedia`), or after an audio manager restart
    (`ASL_SOUND_AUDIOMNGMNT_AVAILABLE_RESTORE_CONNECTIONS` ->
    `TargetMedia` case 4000006, `StateAmFmActive` case 4000006).
  - [V] The HMI's entertainment manager and the media / radio components
    keep their own idea of the selected source; they are not listeners of
    this interface. They are not told that another client holds the
    entertainment connection.
- [V] Volume keys act on the foreground connection whoever requested it:
  `HsmSoundSetterHandling.changeVolume` calls `DSISound.increaseVolume(2, 1,
  steps)` / `decreaseVolume(2, 1, steps)` with label 2
  (`CL_FCT_AMP_WILDCARD`). When `DSISound.updateVolume(c, t, 0, flag)`
  arrives for the current entertainment label (and c is not 4 or 94) the
  HMI requests label 8 (`dsiSoundUpdateVolume` -> `requestMute`).

What cannot be known from the HMI side:

- Whether the service keeps connections per client or globally, and what it
  does when two clients request, fade or release the same label.
- Whether `startConnection`, `pauseConnection`, `stopConnection`, `fadedIn`
  and `errorConnection` go only to the client that requested the label or
  to every client with a registered reply service. The HMI code works with
  both. If they go to every client, the HMI will send its own
  `setVolumelock` and `fadeToConnection` for the second client's label.
- Whether the service accepts `fadeToConnection`, `setVolumelock` or
  `releaseConnection` for a label from a client other than the requester.
- Whether a client that releases an entertainment label makes the service
  restart the previous entertainment label (the HMI never does this, so its
  code shows no reaction to it).
- Whether the service's routing table has an entry for 240 on this unit
  (also open in `docs/MHIG-MIRRORLINK-HMI.md` section 10 item 6).

[I] Sequence for mib1-aa as a second client, built only from the above and
therefore untested: subscribe (`setNotification()` id 14, or id 15 with
`{1, 2, 3}`), wait for `updateAMAvailable(3, ..)`, `requestConnection(c, 1,
0)`, wait for `startConnection(c, 1)` (or `errorConnection(c, 1, e)`), send
`fadeToConnection(c, 1)` (the HMI precedes it with `setVolumelock(c, 1,
true)` and follows `fadedIn` with `setVolumelock(c, 1, false)`), treat
`fadedIn(c, 1)` as audible, `pauseConnection(c, 1)` as "stop producing
sound, connection kept", a new `startConnection(c, 1)` as "fade to again",
`stopConnection(c, 1)` as lost. To end: `releaseConnection(c, 1)`; the HMI
does this for every label outside `isEntSource`, which includes 240.

#### 5.3.7 Native side, strings and configuration only

- [V] `rcc-ifs-root/usr/lib/factories/symlink.config` (firmware tree
  `MHIG_EU_VW_K1550_MU0407-ifs`) lines 76 to 79 map the four UUIDs of 5.3.1
  to one library: `lib_52b6f4b5-...so`, `lib_07302fa7-...so`,
  `lib_781e4762-...so`, `lib_55183b6f-...so`, each to
  `/usr/lib/factories/libdsiaudioproxy.so`. So the request and the reply
  interface of both DSIAudioManagement and DSISound are served by the same
  proxy/stub library on the RCC.
- [V] The file `libdsiaudioproxy.so` itself is not in the extracted trees
  in the extracted firmware images (`find` by name: no hit; the RCC IFS directory holds
  only `libasirccpersistenceproxy.so`, `libasirccrvcproxy.so`,
  `libbrokerproxy.so` and `symlink.config`). No strings of it were read.
- [V-ems] The image's method table gives the same 25 ordinals and the
  argument names used in 5.3.2 and 5.3.3.
- [MIB2] The MIB2 method table has the same 25 method names with the same
  ordinals, and MIB2 uses the same four UUIDs. This says the interface did not change between generations;
  it says nothing about the behaviour of this unit's service.

#### 5.3.8 DSISound: method ids

Requests (`impl/DSISoundProxy`, ids and serializer calls [V-javap]).
Signature letters: i = int32, s = int16, l = int64, b = bool, S =
OptionalString, A = OptionalInt32VarArray. Unless noted the leading two
int32 are (connection, terminal) [V-ems].

| id | name | args | id | name | args |
|---|---|---|---|---|---|
| 1 | clearNotification() | - | 2 | clearNotification(int[]) | A |
| 3 | clearNotification(int) | i | 4 | createExportFile | S i |
| 6 | decreaseBalance | i i s | 7 | decreaseBass | i i s |
| 8 | decreaseEqualizer | i i i s | 9 | decreaseFader | i i s |
| 10 | decreaseInputGainOffset | i i s | 11 | decreaseLoweringEntertainment | i i i s |
| 12 | decreaseMicGainLevel | s | 13 | decreaseMiddle | i i s |
| 14 | decreaseOnVolumeLimit | s | 15 | decreaseSubwoofer | i i s |
| 16 | decreaseSurroundLevel | i i s | 17 | decreaseTreble | i i s |
| 18 | decreaseVolume | i i s | 19 | decreaseVolumeLeveling | i i s |
| 20 | getBalance | i i | 21 | getBass | i i |
| 22 | getDynSoundControl | i i | 23 | getEqualizer | i i |
| 24 | getFader | i i | 25 | getInputGainOffset | i i |
| 26 | getInputGainOffsetRange | i i | 27 | getLoweringEntertainment | i i i |
| 28 | getMenuVolEntRange | i | 29 | getMenuVolumeRange | i i |
| 30 | getMiddle | i i | 31 | getSoundSet | i i |
| 32 | getSubwoofer | i i | 33 | getSurroundLevel | i i |
| 34 | getTreble | i i | 35 | getVolume | i i |
| 36 | getVolumeLeveling | i i | 37 | importFile | S i |
| 39 | increaseBalance | i i s | 40 | increaseBass | i i s |
| 41 | increaseEqualizer | i i i s | 42 | increaseFader | i i s |
| 43 | increaseInputGainOffset | i i s | 44 | increaseLoweringEntertainment | i i i s |
| 45 | increaseMicGainLevel | s | 46 | increaseMiddle | i i s |
| 47 | increaseOnVolumeLimit | s | 48 | increaseSubwoofer | i i s |
| 49 | increaseSurroundLevel | i i s | 50 | increaseTreble | i i s |
| 51 | increaseVolume | i i s | 52 | increaseVolumeLeveling | i i s |
| 56 | revertToFactorySettings | i i | 57 | setBalance | i i s |
| 58 | setBass | i i s | 59 | setDynSoundControl | i i s |
| 60 | setEqualizer | i i i i | 61 | setFader | i i s |
| 62 | setInputGainOffset | i i s | 63 | setLoweringEntertainment | i i i s |
| 64 | setMicGainLevel | i | 65 | setMiddle | i i s |
| 66 | setNotification() | - | 67 | setNotification(int[]) | A |
| 68 | setNotification(int) | i | 69 | setOnVolumeLimit | i |
| 70 | setSoundSet | i i l | 71 | setSubwoofer | i i s |
| 72 | setSurroundLevel | i i s | 73 | setSurroundOnOff | i i b |
| 74 | setTreble | i i s | 75 | setVolume | i i s |
| 76 | setVolumeLeveling | i i s | 113 | yySet | S S |

Replies (`impl/DSISoundReplyService.handleCallMethod`; `case` labels [V],
with 95, 96 and 108 checked against the `tableswitch` offsets [V-javap];
requests and replies together fill 0 to 113 without gap or overlap):

| id | name | args | id | name | args |
|---|---|---|---|---|---|
| 0 | asyncException | i S i | 5 | createExportFileResult | i b |
| 38 | importFileResponse | i b | 53 | inputGainOffsetRange | i i i i |
| 54 | menuVolEntRange | i i i | 55 | menuVolumeRange | i i i i |
| 77 | surroundOnOff | i i b | 78 | updateActiveAmplifierCapabilities | AmplifierCapabilities(optional object) i |
| 79 | updateActiveAmplifiers | AmplifierInfo(optional object) i | 80 | updateBalance | i i s i |
| 81 | updateBalanceRange | i i i | 82 | updateBass | i i s i |
| 83 | updateBassRange | i i i | 84 | updateDynSoundControl | i i s i |
| 85 | updateEqualizer | A A i | 86 | updateEqualizerRange | i i A i |
| 87 | updateFader | i i s i | 88 | updateFaderRange | i i i |
| 89 | updateHPActivity | HeadphoneInfo(optional object) i | 90 | updateInputGainOffset | i i s i |
| 91 | updateLoweringEntertainment | i i i s i | 92 | updateMicGainLevel | i i |
| 93 | updateMiddle | i i s i | 94 | updateMiddleRange | i i i |
| 95 | updateMutePinState | b i | 96 | updateMuteTheftProtection | b i |
| 97 | updateOnVolumeLimit | i i | 98 | updateOnVolumeLimitRange | i i i |
| 99 | updateSoundSet | i i l i | 100 | updateSoundSetList | l i |
| 101 | updateSubwoofer | i i s i | 102 | updateSubwooferRange | i i i |
| 103 | updateSurrLevelRange | i i i | 104 | updateSurroundLevel | i i s i |
| 105 | updateTreble | i i s i | 106 | updateTrebleRange | i i i |
| 107 | updateVolLevelRange | i i i | 108 | updateVolume | i i s i |
| 109 | updateVolumeFocus | i i i | 110 | updateVolumeLeveling | i i s i |
| 111 | updateVolumeRange | i i i | 112 | yyIndication | S S |

Detail for the parts the connection handling touches:

- [V] No DSISound request is part of the request / fade / release sequence
  of 5.3.5. The sound connection target only subscribes and listens:
  `dsiSound.setNotification({14, 24})` and `setNotification({2, 4, 9, 21, 8,
  12, 13, 15, 17, 20, 25, 32, 33, 27})` at init [V-javap], and
  `setNotification(36)` on entry of the connection-handling state.
- [V] Attribute ids used there (`org/dsi/ifc/audio/DSISound`):
  `ATTR_MUTEPINSTATE` 14 -> `updateMutePinState` (95), `ATTR_VOLUME` 24 ->
  `updateVolume` (108), `ATTR_MUTETHEFTPROTECTION` 36 ->
  `updateMuteTheftProtection` (96).
- [V-ems] `updateVolume(connection i, terminal i, value s, validFlag i)`;
  `updateMutePinState(mutePinState b, validFlag i)`;
  `updateMuteTheftProtection(theftProtectionActive b, validFlag i)`;
  `setVolume(connection i, terminal i, value s)`; `increaseVolume` /
  `decreaseVolume(connection i, terminal i, steps s)`; `getVolume(connection
  i, terminal i)`. The valid flag follows the rule of 5.3.3 (dispatcher
  `DSISoundDispatcher`, same base class).
- [V] Reactions that produce DSIAudioManagement requests:
  `dsiSoundUpdateMutePinState(true)` -> `requestConnection(96, 1, 0)` and
  `(97, 1, 0)`, false -> `releaseConnection(96, 1)` and `(97, 1)`;
  `dsiSoundUpdateMuteTheftProtection(true)` -> `requestConnection(6, 1, 0)`,
  false -> `releaseConnection(6, 1)`; `dsiSoundUpdateVolume` with value 0
  for the current entertainment label -> `requestConnection(8, 1, 0)`
  (`HsmSoundConnectionHandling$StateSoundConnectionHandlingConnectionHandling`).

#### 5.3.9 Not settled by the code, and the observation that settles it

1. Per-client or global connection view; whether `startConnection` and the
   other responses are sent to every client. Observation: with a second
   client connected, request a label from that client and capture the HMI's
   trace (`"DSIAUDIOMANAGEMENT_STARTCONNECTION: <label>"`, trace of
   `HsmSoundConnectionHandling`) or the HMI <-> service byte stream; a
   `fadeToConnection` from the HMI for that label answers both questions.
2. Whether the RCC audio manager routes label 240 at all, and to which
   physical source. Observation: the reply to `requestConnection(240, 1,
   0)`: `startConnection(240, 1)` or `errorConnection(240, 1, e)` with e =
   5 (`INVALID_SRC_SNK_ID`) / 8 (`NOT_IMPLEMENTED`) / other; or read the RCC
   audio configuration once the RCC application partition is extracted.
3. Whether a duplicate `fadeToConnection` (one from the HMI, one from the
   second client) is harmless, and whether the service needs
   `setVolumelock` around the fade at all. Observation: the replies
   (`fadedIn`, `errorConnection`, `asyncException` with requestType 1000)
   to each variant.
4. The value of `validFlag` on the wire (expected 0x81 first, 0x01 later)
   and the value of `sink` / `terminal` in the three updates (the HMI
   ignores both). Observation: the first three update messages after a
   `setNotification`.
5. What the service does with the previous entertainment connection when a
   second client's entertainment label is released, and whether the HMI's
   sources resume. Observation: the messages after `releaseConnection(240,
   1)` (`stopConnection(240, 1)`, then a `startConnection` for the earlier
   label or none) and the two "active" updates.
6. Which form of `setNotification` the HMI sends first (id 14, or id 15
   with `{1}`), and which reply-service handle (1 or 2) its proxy announces.
   Observation: the HMI <-> broker stream at HMI start.
   [V] The reply instance named in CREATE_RRSTUB is the one held by the Proxy object (`ConnectionClientHandler.connectProxyWithReply` takes `proxy.getReplyService().getInstanceID()`), after `AgentWorker.registerReplyService` has applied the mask of section 3.1.
7. Whether the service enforces a time limit between `startConnection` and
   `fadeToConnection` (`ERRORCODE_RR_MISSING_AUDIBLE_TIMEOUT`).
   Observation: request a label, do not fade, watch for `errorConnection(c,
   1, 6)` or `stopConnection`.
8. The native library `libdsiaudioproxy.so` and the audio manager process
   are not in the extracted trees; their strings would name the routing
   table and the per-client data, if any. Observation: extract the RCC
   application partition and run `strings` on them.

## 6. What a provider (service side) must do to be found by the HMI

From the HMI's client code ([V] `AgentWorker`, `ConnectionClientHandler`,
`dsi/base/AbstractProvider`):

1. Have an agent identity that the HMI's `framework.json` knows: the HMI
   maps the `home_agent_id` it gets from the broker to a proc name and then
   to an endpoint (`ClientPool.requestConnection`: "Can't map peer" when the
   id is not in `procs[]`). On the MHIG the unused entries on node `mmx` are
   testclient 503, vdetestservice 506 and testservice 507 (DMRCClient 504 is
   used by the shipped tool, smeng 505 by name belongs to an engineering
   tool).
2. Be reachable at the endpoint that the config gives for that identity.
   For an `mmx` agent this is the file `/dev/eso/<resman.path>`, opened by
   the HMI with `open()` and used with `read()`/`write()` (1.2). A provider
   on node `mmx` therefore has to serve that path as a QNX resource
   manager. [I] The alternative that needs no resource manager is an
   identity on a TCP node, but the config fixes those addresses to 10.0.0.16
   and 172.16.250.1; a process on the MMX cannot take them without changing
   the network setup or `framework.json`.
3. Attach to the broker and announce (3.2 steps 1 to 4), then call
   `registerService(InstanceID{interface UUID, instance number, interface
   key}, own agent id)`. The HMI finds the instance with `lookupService`
   and gets a `serviceUpdate` with action 0 and the provider's agent id.
   The HMI's DSI adapter connects its proxy when the provider for that
   interface is started; a lookup that is answered "not registered" is
   retried 10 times and then dropped, and the adapter's reconnect logic
   (1.4) starts it again.
4. Accept the HMI's connection: passive handshake (2.3) with
   ANNOUNCE_FEATURE(feature 1). The HMI is the master when the provider's
   agent id is below 200.
5. Answer CREATE_RRSTUB for `(interface UUID, instance)` with
   RRSTUB_CREATED and remember `replyStubID`: every reply and attribute
   update for the HMI is a CALL_METHOD to that stub id on this connection.
   Accept PROXY_ALIVE for the stub.
6. Serve the request methods; honour `setNotification` /
   `clearNotification` per attached client; send attribute updates with
   their validity flag.
7. On shutdown: `unregisterService` at the broker; the HMI then gets action
   1, kills its proxy and its adapter starts looking again.

[V] The interface key in step 3 matters only for a client with
`ignore_ik` false; the HMI ignores it (3.1).

[V] Step 6, first update: the HMI's dispatcher delivers plain updates of an
attribute only to listeners that were confirmed by an earlier update with
bit 7 (0x80) set in `validFlag` (3.5). A provider that never sets the bit
is never heard by the HMI's listeners.

## 7. Reference byte sequences (executed vendor code)

The sequences are in `crates/eso-comm/tests/data`, and the README there
describes each file. In the table, `vectors/` is that folder. The harness that
made them is not in this repository, because it needs the vendor classes. It
ran the converted classes on OpenJDK 25.

What was executed, and what each run proves:

| Output | Vendor code that ran | Proves |
|--------|----------------------|--------|
| `vectors/ser-*.hex` (30) | big-endian extended serializer and deserializer, `DisplayContextSerializer`, broker `InstanceIDSerializer` | section 4, byte for byte, with a decode round trip |
| `vectors/msg-*.hex` (13) | `MessageSender` (protocol 5) through `PacketTransport`; decoded by `MessageReceiver` | section 2.1 and every layout of 2.2 |
| `vectors/call-*.hex` (26) | `BrokerProxy`, `AgentProxy`, `DSIKeyPanelProxy`, `DSIDisplayManagementProxy`, `DSIAudioManagementProxy`; broker frames decoded by `BrokerService` / `AgentService` | 3.4, the broker argument layouts of 3.2, and the request method ids and argument encodings of section 5 for the methods called |
| `vectors/note-*.hex` (15) | arguments by `GenericSerializable`, frame by `MessageSender`; received by `PacketTransport` + `MessageReceiver`, decoded by `DSIKeyPanelReplyService`, `DSIDisplayManagementReplyService`, `DSIAudioManagementReplyService` | that the HMI's own decoder accepts these reply-direction frames and reads the listed values from them (method ids 0, 19, 20, 21; 30, 39, 41, 43; 4, 6, 18, 19, 20) |
| `vectors/transcript-two-agents.txt` | the complete vendor agent in two JVMs (`Agent.start()`), TCP loopback, recording relay between them; client side is the unchanged `DSIKeyPanelProxy` + `DSIKeyPanelReplyService` | handshake without broker (2.3), CREATE_RRSTUB / RRSTUB_CREATED / PROXY_ALIVE order and id use (3.3), the masked reply handle (3.1), a request and seven updates in the reply direction (3.4, 3.5), DESTROY_STUB on detach |
| `vectors/transcript-broker-link.txt` | `ProtocolHandler.connectActive` against `connectPassive` with the broker flag, in memory; later frames sent with the same handlers | the four-message handshake with BROKER_ACK as the vendor code runs it; the later frames show the layouts of 3.2 in sequence, in an order taken from the code, not from a running broker client |

Which are produced and which are only accepted:

- Produced by vendor code from typed arguments (gold): all `ser-*`,
  `msg-*`, `call-*`, both transcripts.
- Accepted by vendor code (gold for the layout, not for the values): all
  `note-*`. The HMI image holds only the receiving half of the reply
  direction of a DSI interface, so the method id and the argument list of
  these frames were chosen by hand from section 5; the bytes were still
  written by vendor serializer and message classes, and the vendor's
  generated reply service decoded them with no byte left over.
- Hand-built from the specification alone: none.

Limits of what the runs show:

- The service side of the two-agent run is the vendor AGENT with a stand-in
  service written for the harness; the native services did not run. Values
  inside the updates are stand-in values.
- The byte transport under `PacketTransport` was TCP or an in-memory
  replacement. The QNX resource-manager file transport was not exercised.
- In the two-agent run `replyProxyID` of RRSTUB_CREATED is 0 and so is the
  request proxy id, so that run does not tell the two apart (3.3 is from the
  code).
- One run-time difference to the unit's JVM: the stock JVM refuses a
  private-field access of `AgentWorker$AgentTimerTask`, so the agent's 5 s
  timer does not run in the harness. Nothing recorded depends on it.

## 8. Unknowns that only a unit can settle

Protocol and transport:

1. Which agent hosts DSIKeyPanel and DSIAudioManagement, and at which
   endpoint. The RCC is probable, because their factory
   libraries are named only in the RCC's `symlink.config`; that would be
   agent MIBRoot (400) at TCP 10.0.0.16:21400. The broker's `serviceUpdate`
   answer to `lookupService` states it (`home_agent_id`). [I]
   DSIDisplayManagement is hosted by displaymanagementProc (103), endpoint
   `/dev/eso/displaymanagement`: its provider code is in `libdmfw.so`, which
   the display manager process loads, and
   that proc entry is the only one named for it; the broker's answer
   confirms or corrects this too.
2. Behaviour of a `/dev/eso/<peer>` descriptor for a native client: whether
   `read()` blocks until data is there, whether `select`/`ionotify` works on
   it, whether one `write()` must hold whole frames. The Java client only
   shows blocking reads into an 8192-byte buffer and one `write` per frame.
3. Whether a native `mmx` agent also accepts its TCP endpoint
   (10.0.0.15:21000+id) from a process on the MMX itself. If yes, a client
   needs no resource-manager access at all.
4. Whether the native broker and the native services accept an agent that
   uses one of the spare identities (testclient 503, vdetestservice 506,
   testservice 507), what epoch the broker assigns in BROKER_ACK, and
   whether a service answers CREATE_RRSTUB from an agent that did not
   announce itself at the broker.
5. What the native side puts in `replyProxyID` of RRSTUB_CREATED, and
   whether it needs PROXY_ALIVE (its config default is "disabled").
6. The native broker's update traffic after `announce`: whether it sends
   `serviceUpdate` only for looked-up instances or for all, and when it
   sends `agentUpdate`.
7. Whether a native peer ever sends strings in an encoding other than 0
   (UTF-8), and whether it sends EXIT before closing.

Per interface (details and the observation for each are in 5.1.6, 5.2.7 and
5.3.9):

8. Whether each service keeps subscriptions per client and serves an agent
   that is not in `dsiagentmapping.json` (200, 500).
9. DSIKeyPanel: the content of the first update after `setNotification`,
   the real coordinate range, keyboard and key ids, the gesture sequence of
   one touch.
10. DSIDisplayManagement: whether `declareContexts` replaces or adds,
    whether `activeContext` goes to all clients, how the HMI's next context
    switch interacts with a context that another client switched to.
11. DSIAudioManagement: whether the audio manager routes connection 240 on
    this unit, and whether replies such as `startConnection` reach all
    clients (the HMI answers a `startConnection` it did not ask for with its
    own `setVolumelock` and `fadeToConnection`, 5.3.6).

One capture answers most of 1 to 7 at once: the byte stream of the HMI's own
connections at start. Two things in the image point at ways to get it,
neither tried: [N] `mmx1-app/eso/hmi/engdefs/scripts/activateDSITracer.sh`
(a DSI-level tracer for the HMI), and [V] the `trace_peer` setting of
`comm_settings.java`, which makes the Java agent attach a transport debug
adapter to the connection with that one peer id and report its send and
receive events on the trace channel
(`comm/agent/client/ConnectionHandler.enableDebug`). A plain alternative
for the TCP peers is a packet capture of 10.0.0.15 to 10.0.0.16.
