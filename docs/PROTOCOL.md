# Overlan — Wire Protocol (v1)

All multi-byte integers are little-endian unless stated otherwise.

## Transport

Overlan speaks UDP. Every datagram starts with a one-byte message type.
When UDP to the server is unavailable, the client opens a TCP connection to
the server (default port 443) and sends the same datagrams, each prefixed by
its length as a big-endian `u16`.

| Type | Name | Direction |
|---|---|---|
| `0x01` | HandshakeInit | initiator → responder |
| `0x02` | HandshakeResponse | responder → initiator |
| `0x03` | Transport | both |
| `0x04` | Relay | client ↔ server |
| `0x05` | Punch | peer → peer |

Unknown types and malformed datagrams are dropped silently.

## Cryptography

- Handshake: `Noise_IK_25519_ChaChaPoly_BLAKE2s` with prologue
  `b"overlan/1"`. The initiator always knows the responder's static key in
  advance (the server key from the invite; peer keys from the server's peer
  list), so both sides are authenticated after one round trip.
- Transport: ChaCha20-Poly1305 with the keys from the completed handshake.
  The 96-bit nonce is `0x00000000 || counter_le64`. Counters start at 0 and
  never repeat within a session.
- Replay protection: a 2048-entry sliding window per session. Packets older
  than the window or already seen are dropped.
- Rekeying: the initiator starts a new handshake when a session is older
  than 120 s or has sent 2^60 messages; between peers the responder steps in
  at 150 s if that did not happen. A session is rejected after 180 s.
  The previous session stays valid for 10 s after a new one is established so
  in-flight packets are not lost. A responder that holds a live session keeps
  sending on it until the first packet arrives on the new one, so a lost
  `HandshakeResponse` loses nothing.

## Session indices

Each side picks a random non-zero 32-bit index for every session it takes
part in. Datagrams are addressed by the receiver's index, not by the source
address, so sessions survive endpoint changes (Wi-Fi to cable, NAT rebinding).
The endpoint of a session is updated to the source of the latest packet that
authenticates successfully.

## Messages

### HandshakeInit (`0x01`)

```
u8   type = 0x01
u32  sender_index
[]   noise message 1  (ephemeral 32 | encrypted static 48 | encrypted payload)
```

### HandshakeResponse (`0x02`)

```
u8   type = 0x02
u32  sender_index
u32  receiver_index
[]   noise message 2  (ephemeral 32 | encrypted payload)
```

### Transport (`0x03`)

```
u8   type = 0x03
u32  receiver_index
u64  counter
[]   ciphertext  (plaintext + 16-byte tag)
```

The plaintext is empty (keepalive) or starts with a one-byte kind:

| Kind | Content |
|---|---|
| `0x00` | one raw IPv4 packet (peer sessions only) |
| `0x01` | one control message (see below) |
| `0x02` | `u32 node_id` + a peer datagram to pass on to `node_id` (shortcut request, peer sessions only) |
| `0x03` | `u32 node_id` + a peer datagram that `node_id` sent through the sender (shortcut delivery) |
| `0x04` | `u32 probe_id` + zero padding: a path MTU probe, sent only to members that announced bit 1 of `Hello`; the receiver answers with `MtuAck` on the same path |

A member passes on only `Transport` datagrams, only over its direct path to
the receiver, never forwarded traffic again, and within a rate budget per
member. The inner datagram is end-to-end encrypted between the two ends.

### NAT probe (`0x06`, server probe port only)

```
u8   type = 0x06
u32  node_id
[8]  token
```

Sent from the client's main socket to the server's probe port (main port + 1,
announced with `ProbePort`), carrying the token from `ProbePort`, which only
the client and the server know; other probes are ignored. The server answers
only over the client's
session (`ProbeSeen`), never to the probe's source, so the port cannot be used
for reflection, and answers at most one probe per second per member.

### Relay (`0x04`)

```
u8   type = 0x04
u32  node_id
[]   inner datagram  (a HandshakeInit, HandshakeResponse or Transport
                      belonging to a peer session)
```

- Client → server: `node_id` is the destination peer.
- Server → client: `node_id` is the source peer, stamped by the server from
  the authenticated session the frame arrived on. The server never trusts a
  source id supplied by a client.

The server forwards relay frames only between endpoints that hold an
authenticated, non-expired server session. The inner datagram is end-to-end
encrypted between the peers; the server cannot read or alter it undetected.

### Punch (`0x05`)

```
u8   type = 0x05
[16] random nonce
```

Unauthenticated, ignored on receipt. Its only purpose is to open a NAT
mapping toward a peer's candidate endpoint during hole punching.

## Handshake payloads

Payloads are postcard-encoded structs.

Client → server (`ClientHello`):

```rust
struct ClientHello {
    protocol: u16,            // 1
    app_version: String,
    device_name: String,      // display name, max 32 chars
    join_token: Option<[u8; 16]>,
    owner_key: Option<[u8; 32]>, // only with the bootstrap token, see below
}
```

The very first device to join uses the **bootstrap token** that the server
prints once when it is installed (the admin app reads it over SSH). That
handshake must also carry `owner_key`, the Ed25519 public key generated on
the owner's device; the server stores it and gives that member the `Owner`
role. The bootstrap token is then destroyed.

Server → client (`ServerHello`):

```rust
struct ServerHello {
    node_id: NodeId,          // u32, stable per member
    address: Ipv4Addr,        // overlay address
    prefix_len: u8,           // e.g. 16
    network_name: String,
    owner_key: [u8; 32],      // Ed25519 public key that signs move notices
    role: Role,               // Member | Owner
}
```

`ClientHello` also carries `fresh: bool`: `true` when the client holds no
state from an earlier session (it just started, or lost the server). The
server then sends the full initial state (`Peers`, `ChatHistory`, the latest
`Move`) again once the session is confirmed; a rekey sends `false`. A client
whose local addresses changed on a live link also sends `true`: the welcome
brings its public address and the NAT check for the new network.

Peer → peer (`PeerHello`): `{ node_id: NodeId, stamp: u64 }`. The responder
accepts the handshake only if the initiator's static key matches the key the
server published for that `node_id`, and only if `stamp` is greater than the
last one it accepted from that peer. Stamps are seeded from the initiator's
wall clock (ms) and incremented per handshake, so they keep increasing across
restarts and a captured handshake cannot be replayed to replace a live
session.

A member whose clock was set back before a restart sends stamps the others
refuse. Two rules connect it again within seconds. A member that refuses a
stamp while its session with that peer has been silent for 3 s starts a
handshake itself. A lower `node_id` without a session for 5 s answers the
other side's handshake although its own is pending; it uses that session only
once a packet authenticated with its keys arrives, which a replayed handshake
can never produce.

Who initiates between peers:

- Normally the peer with the lower `node_id`, for new sessions and rekeys.
- The higher `node_id` initiates too after 2.5 s online without a session.
  This recovers when the lower id still holds a stale session (the other
  side restarted).
- Tie-break: the lower id ignores an initiation while its own handshake is
  pending or its session is younger than 2.5 s; the higher id always accepts
  and abandons its own pending handshake. Both sides converge on one session.
- A session set up through the relay resets the direct path; hole punching
  finds it again.

A device that is not a member and presents no valid token receives no
response.

### Session confirmation

Right after processing `HandshakeResponse`, the client sends one transport
keepalive on the new session. The server sends its initial state
(`Reflexive`, `Peers`, `ChatHistory`, the latest `Move`) only after that
first authenticated transport message arrives. This guarantees the client
already holds the session keys, so the initial state is never lost to UDP
reordering.

Likewise, after a rekey the server keeps sending on the previous session,
and keeps the client's endpoint, until the first transport message arrives
on the new one. A client that does not receive the initial state within 3 s
of a `fresh` handshake handshakes again.

## Control messages

Postcard-encoded enums. Receivers ignore variants they do not understand so
newer clients and servers interoperate within protocol version 1.

Client → server:

| Message | Purpose |
|---|---|
| `Endpoints { local: Vec<SocketAddr> }` | local candidate endpoints for hole punching |
| `Connect { peer: NodeId }` | request candidates to start hole punching |
| `Presence { hosting: Option<Hosting> }` | what the member is hosting (game name, optional port) |
| `Chat { text: String }` | group chat (max 1000 chars) |
| `Stats { server_rtt_ms: u32, loss_pct: u8 }` | self-reported link quality |
| `Admin { id: u32, request: AdminRequest }` | owner-only operations |
| `Ping(u32)` | latency probe, answered with `Pong` |
| `Nat { hard: bool }` | result of the NAT check (accepted only after a verified probe over UDP) |

Server → client:

| Message | Purpose |
|---|---|
| `Peers(Vec<PeerInfo>)` | full member snapshot (sent after hello) |
| `PeerChanged(PeerInfo)` / `PeerRemoved(NodeId)` | incremental updates |
| `Candidates { peer: NodeId, endpoints: Vec<SocketAddr> }` | punching candidates (reflexive first, then local) |
| `Reflexive(SocketAddr)` | the client's public endpoint as seen by the server |
| `Chat { id: u64, from: NodeId, text: String, at: u64 }` | chat message; `id` is unique and increasing (seeded from the clock at server start) |
| `ChatHistory(Vec<ChatEntry>)` | recent history for late joiners |
| `Move(SignedMoveNotice)` | server move notice |
| `AdminResult { id: u32, result: AdminResponse }` | answer to an admin request |
| `Removed` | the member was removed; the client must forget the network |
| `Pong(u32)` | answer to `Ping` |
| `NetworkRenamed(String)` | the owner renamed the network |
| `ProbePort { port: u16, token: [u8; 8] }` | the NAT probe port and the secret to echo in probes |
| `ProbeSeen { token: [u8; 8], addr: SocketAddr }` | where a NAT probe came from |
| `PeerNat { peer: NodeId, hard: bool, ports: Vec<u16> }` | a peer's NAT check result and the public ports seen from it (sent before `Candidates`) |

Peer ↔ peer:

| Message | Purpose |
|---|---|
| `Ping { id: u32 }` / `Pong { id: u32 }` | path latency, answered on the path it came from |
| `Move(SignedMoveNotice)` | gossip of the latest move notice |
| `Hello { features: u32 }` | supported features (bit 0: shortcuts, bit 1: path MTU probes, bit 2: keeps its direct address when packets arrive from another one), sent on every new session |
| `Routes(Vec<RouteReport>)` | the sender's direct round trips to other members (max 100) |
| `OpenDoors` | the sender starts a "many doors" attempt now |
| `MtuAck(u32)` | answer to a kind `0x04` probe with this id |

## Diagnostic reports

Members send the owner of the network diagnostics (a summary of each game, a
crash report, a described problem) over the same encrypted session. They are
control messages, `ClientMessage::Report(ReportRequest)` and
`ServerMessage::Report(ReportReply)`, appended after every older variant, so
older peers ignore them. The server stores them; only the owner can read them.

A server that takes reports says so once per session with
`Report(Enabled { max_bytes })` right after the welcome. A client never sends a
report before that: an older server stays silent and the client keeps its
queue.

A report is one blob: the gzip-compressed JSON summary, followed by the
optional Windows minidump. Its header says the report's `id` (chosen by the
sender, the same for every attempt), the `kind` (`session`, `crash`,
`problem`), the game title and the two lengths. The summary is at most
128 KiB compressed, the dump at most 512 KiB, both together at most 640 KiB.

| Request | Purpose |
|---|---|
| `Begin(ReportHeader)` | starts (or resumes) an upload; answered with `Ack { id, next }` (the offset to continue from) or `Stored { id }` when the server has it already (remembered for an hour; the report's id is also kept beside the file, so a repeat after a server restart is sent again but stores nothing new) |
| `Chunk { id, offset, data }` | up to 1000 bytes at `offset`; the sender keeps 8 chunks in flight; chunks may be resent and nothing is stored twice |
| `List { skip }` | owner only: a page of the stored reports, newest first |
| `Fetch { id, offset, count }` | owner only: up to 16 chunks of a stored report |

| Reply | Purpose |
|---|---|
| `Enabled { max_bytes }` | the server takes reports |
| `Ack { id, next }` | the bytes before `next` are in |
| `Stored { id }` | the report is on disk |
| `Rejected { id, reason }` | `Invalid` (malformed, over a limit, or a summary that is not gzip), `RateLimited`, `Busy` (too many uploads) or `Failed` (disk) |
| `Listing { skip, total, entries }` | answer to `List` |
| `Data { id, offset, total, summary_len, data }` | answer to `Fetch` |
| `NotFound { id }` / `Denied` | unknown report / the asker is not the owner |

Per member the server allows a burst of 6 uploads and then one every
5 minutes, 2 MiB of reports and then 2 MiB an hour, and 16 uploads in flight
in all; an upload that sends nothing for 2 minutes is dropped. The owner may
read in a burst of 40 requests and then 20 a second. Reports are kept in
a folder per member (`<node>-<name>/<UTC time>_<kind>.json.gz` and `.dmp`),
20 MiB per member (the oldest go first, the newest always stays) and 1 GiB for all members together, for 30 days.
The server does not interpret the JSON: it is for people.

## Liveness

- Clients send a keepalive to the server every 15 s when idle and a `Ping`
  every 2 s (latency, loss and jitter).
- Peers exchange an encrypted `Ping` every 2 s on every usable path (direct,
  relay, shortcut). These tiny probes keep NAT mappings open and measure each
  path; traffic follows the fastest (see ARCHITECTURE.md).
- The server marks a member offline after 45 s without traffic.
- A client that hears nothing from the server for 4.5 s handshakes again
  while keeping its session (a restarted server answers at once; one that
  was only quiet just rekeys). After 10 s it considers the session lost.
- Peer sessions are end to end: they survive server restarts and outages
  (a session that only has a shortcut is renewed over it; versions up to
  0.21 do not pass handshakes on, so there it ends after 180 s),
  and a peer the server reports offline keeps its session while it still
  answers (20 s).
- A member that loses the server may drop its relayed peer sessions
  (versions up to 0.13 do). When it is reported online again and nothing
  arrived on a relayed session with it for 3 s, a new session is set up at
  once.
- While game traffic flows, the path it takes is probed every 300 ms (every
  150 ms after a lost probe). A lost probe makes each packet also travel the
  next best path; three in a row leave the path at once. A probe counts as
  lost after round trip + max(round trip, 4 x jitter) + 100 ms, between
  300 ms and 2 s.
- A direct path silent for 7 s is abandoned; traffic falls back to the relay
  immediately (the session is kept) and punching is retried every 30 s, or
  every 10 s while game traffic flows to a peer whose direct path worked.
- After sleep (noticed from a jump of the wall clock or a pause of the
  timers) a client handshakes with the server at once and probes every
  path; after more than 20 s it also sets up new peer sessions.

## Hole punching

1. Peer A sends `Connect { peer: B }` to the server.
2. The server sends `Candidates` to A (B's endpoints) and to B (A's).
3. The peer with the lower `node_id` is the initiator. It sends
   `HandshakeInit` to every candidate every 250 ms for up to 10 s. The other
   peer sends `Punch` to every candidate on the same schedule.
4. The first candidate that answers becomes the direct path; within the next
   second one with a round trip shorter by 10 ms replaces it. Until then, and
   if punching fails, the peer session is established through `Relay`.
5. Between two members that announce `Hello` bit 2, the other candidates are
   still probed, once a second, for the rest of the 10 s. Every other address
   that answers (at most 4, one per IP) gets a `Ping` every 2 s like the path
   in use, until it has been silent for 5 minutes. Each side sends to the
   address that measures fastest from its end, by the rules in
   ARCHITECTURE.md (with loss counting only above 25 %, and no
   quick return to an address that was left); the two sides need not agree.

A packet from another address does not move the direct path while the current
address works. A new port at the same IP is followed at once (the NAT mapping
changed), and a new IP as soon as a probe to the current one is lost and
nothing arrived from it for 500 ms. Versions up to 0.21 always send to the
address the latest packet came from, so their other addresses are not
measured.

## Invites

```
u8      version = 1
[32]    server static public key
[16]    join token
u8      endpoint count (1..=4)
        per endpoint: u8 family (4 | 6), [4 | 16] ip, u16 port
u8      network name length (<= 32)
[]      network name (UTF-8)
```

Encoded as `OVL1-` followed by Crockford base32 without padding. The server
stores only `BLAKE2s(token)`, an expiry (default 7 days) and a label. Tokens
are single-use.

## Move notices

```rust
struct MoveNotice {
    server_key: [u8; 32],
    endpoints: Vec<SocketAddr>,
    sequence: u64,            // strictly increasing
    issued_at: u64,           // unix seconds
}
struct SignedMoveNotice { notice: MoveNotice, signature: [u8; 64] } // Ed25519 by the owner key
```

Clients accept a notice only if the signature verifies against the owner key
received in `ServerHello` and `sequence` is greater than the last accepted
one.

## Overhead and MTU

Per-packet overhead on a direct IPv4 path: IP 20 + UDP 8 + header 13 + kind 1
+ tag 16 = 58 bytes (78 over IPv6, +5 when relayed). The overlay interface MTU
is 1380, which fits common PPPoE and IPv6 paths without fragmentation.

### Path MTU

Members that announce `Hello` bit 1 probe each path (direct, relay,
shortcut) with padded kind `0x04` payloads whose size equals an inner packet
of 1380, 1300, 1232, 1180, 1100, 1000, 900, 750 and 576 bytes, three tries
per size, 400 ms apart, largest first; the largest size answered with
`MtuAck`, however late, is the path's limit. A full path is re-checked every minute, a limited one
every 30 s, and all are probed again after a network change.

An inner packet over the limit of its path goes on another path that carries
it; otherwise it is split into IPv4 fragments (RFC 791) when it may be, or,
with the DF bit set, dropped and answered to the local operating system with
an ICMP "fragmentation needed" (RFC 1191) naming the limit, so that TCP
and path-aware programs shrink their packets. Members without bit 1 are
assumed to carry 1380.

## Priority

The engine and the service never let small latency-critical packets wait
behind bulk traffic. An inner packet is a *game input* when its DSCP is CS5
or higher (EF, 46, is what Overlan Play sets) and *small* when it is UDP and
at most 256 bytes. An outer datagram of at most 320 bytes is sent with
DSCP EF and read from the socket and the virtual interface before bulk
datagrams. Small inner packets to one member (unicast, at most 512 bytes)
also travel a second path when one is available, within a budget of
24 KiB/s per member and 96 KiB/s in all; the receiver drops the second copy
as a replay. This needs nothing from the peer: a version that does not know
about it drops the duplicates like those of path racing.
