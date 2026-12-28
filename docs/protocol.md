# SixM wire protocol

Implemented in `crates/revived-proto` (encoding) and `crates/revived-net` (acks, reliable events,
clock sync, interpolation). Any wire change bumps `PROTO` (`revived_proto::PROTO`) in the same commit
as this file. Client and server refuse a different `PROTO`.

**SixM protocol 39 (join cards and files elsewhere):** `PROTO` is 39. ServerKey (22) ends with the address the server's files are at,
which the channel id and so the signature cover, and KeyRequest (21) is as much longer (below, "Encrypted channel"). Adds message 23
(Card): a script's form before Welcome and the player's answer (below, "Join cards"). Older builds (protocols 0-38) are refused with
WrongVersion in their own version.

**SixM protocol 38 (v0.2 damage, parts and plates of vehicles):** `PROTO` was 38. Adds events 124 (CarCondition), 125 (CarParts),
126 (CarPlate), 127 (CarDents) and 128 (CarSet; below, "Cars"). Older builds (protocols 0-37) are refused with WrongVersion
in their own version.

**SixM protocol 37 (v0.6 player records):** `PROTO` was 37. Adds three script events of SixM's own, `__sixm_internal:warning`,
`__sixm_internal:warning_gone` and `__sixm_internal:warning_read` (below, "Warnings"). Older builds (protocols 0-36) are refused
with WrongVersion in their own version.

**SixM protocol 36 (v0.4 player console):** `PROTO` was 36. Adds two script events of the client's own, `__sixm_internal:command` and
`__sixm_internal:quit` (below, "The player's console"). Older builds (protocols 0-35) are refused with WrongVersion in their
own version.

**SixM protocol 35 (v0.4 clothing from scripts):** `PROTO` was 35. Adds events 122 (Dress) and 123 (Dressed; below,
"Outfits from scripts"): the outfit a server script puts on a player. The server passes a player's Outfit on at most twice a
second. Older builds (protocols 0-34) are refused with WrongVersion in their own version.

**SixM protocol 34 (v0.4 stand-in resources):** `PROTO` was 34. A resource's file list ends with the other names it answers
to, its manifest's `provide` lines (below, "Client resources"). Older builds (protocols 0-33) are refused with
WrongVersion in their own version.

**SixM protocol 33 (v0.4 functions in script events):** `PROTO` was 33. Script events may carry functions as MessagePack
extension type 6, with three events of the runtime's own to call, answer and let go of them (below, "Network events").
A resource's file list ends with its manifest's exports, and ResourceStart (event 34) says whether another follows
(below, "Client resources"). Older builds (protocols 0-32) are refused with WrongVersion in their own version.

**SixM protocol 32 (v0.4 script values):** `PROTO` was 32. Adds event 115 (StateChunk) and state value type 7 (packed: tables,
vectors other than vec3 and strings past 512 bytes; below, "State bags"), and vectors in script events as MessagePack
extension types 2 to 5 (below, "Network events"). Older builds (protocols 0-31) are refused with WrongVersion in their own
version.

**SixM protocol 31 (v0.4 player control):** `PROTO` was 31. Adds events 120 (PlayerOrder) and 121 (PlayerOrderRefused;
below, "Player orders"): what server scripts have a player's own game do. State (message 5) ends with the newest order the
game had behind it. Older builds (protocols 0-30) are refused with WrongVersion in their own version.

**SixM protocol 30 (v0.3 up to 128 players):** `PROTO` was 30. A server holds up to 128 players (48 before). A packet's
reliable part carries up to 32 events (8 before), and each rides at most once per server tick (below, "Reliable part"). An
AmbientEntity takes 38 bytes instead of 60, and an Ambient message holds up to 24 of them (12 before; below, "Ambient
sync"). A voice target lists up to 128 players (64 before). The server gives each player a budget for others' movement
(below, "Movement budget"). Older builds (protocols 0-29) are refused with WrongVersion in their own version.

**SixM protocol 29 (v0.1 game hosts):** `PROTO` was 29. AuthProof (message 14) ends with what the player's game runs on:
the host program, its version, the game version and feature bits (below; docs/sixm/hosts.md). The game reports this
itself. Hello is unchanged, so older builds (protocols 0-28) are refused with WrongVersion in their own version.

**SixM protocol 28 (v0.4 replicated convars):** `PROTO` was 28. Adds event 114 (Convars; below, "Replicated convars"): the
server settings client scripts may read (`setr`), all of them on a join and then what changes. The status answer gains the
server's `sets` convars at its end, which older launchers ignore. Older builds (protocols 0-27) are refused with
WrongVersion in their own version.

**SixM protocol 27 (v0.3 encrypted channel):** `PROTO` was 27. The server proves its key before the client says who it
is, and everything after that is encrypted to that key (below, "Encrypted channel"; docs/sixm/server-identity.md). Adds
messages 21 (KeyRequest) and 22 (ServerKey). The password hash and the identity proof (now `SixM join proof v2`) are good
only on the channel they were made for, so a server can't use them on another one. Older builds (protocols 0-26) are
refused with WrongVersion in their own version, and an older server refuses this client the same way.

**SixM protocol 26 (v0.2 pickups):** `PROTO` was 26. Adds events 112 (Pickup) and 113 (PickupOut; below, "Pickups"): the
pickups the server holds per routing bucket. The server decides who collects one, so clients never send either. Older
builds (protocols 0-25) are refused with WrongVersion in their own version.

**SixM protocol 25 (v0.2 lights, sirens and guns on the back):** `PROTO` was 25. VehicleExt gains a 13th byte, `lights`
(headlights, high beams, indicators, siren), and road vehicles carry VehicleExt too, for their engine and lights. Adds
event 57 (BackWeapons): the long guns a player carries on its back. The server gives a network aircraft to the player
flying it (below, "Vehicle classes"). Older builds (protocols 0-24) are refused with WrongVersion in their own version.

**SixM protocol 24 (v0.2 cover, sitting, drive-bys and attachments):** `PROTO` was 24. Adds PlayerState flag bits 13
(`in_cover`) and 14 (`drive_by`) and events 104 (Sit) and 105 (WeaponLook; below, "Stance"; docs/sixm/stance.md). The
game client now sends where it aims as `aim` and no longer puts the pitch in `armor`. Older builds (protocols 0-23)
are refused with WrongVersion in their own version.

**SixM protocol 23 (v0.4 bulk lane):** `PROTO` was 23. Adds messages 19 (Bulk) and 20 (BulkAck; below, "Bulk lane"):
client script downloads (ResourceData) and latent events (Latent) leave the reliable part of packets for a lane of
their own, in chunks of up to 1,120 bytes instead of 480. Older builds (protocols 0-22) are refused with WrongVersion
in their own version.

**SixM protocol 22 (v0.3 up to 48 players):** `PROTO` was 22. Welcome (message 3) gains two trailing bytes: the
server's player limit (`max_players`, 1-48) and `more`, how many players already in it left out of its roster. A
Welcome lists players while their entries (id, name length, name) fit in 900 bytes (`WELCOME_ROSTER_BUDGET`); the
rest are queued as reliable Join events, first on the new session, ahead of the motd and everything else, so the
client's first `more` Joins complete the roster. Older builds (protocols 0-21) are refused with WrongVersion in their
own version.

**SixM protocol 21 (v0.4 latent events):** `PROTO` was 21. Adds event 96 (Latent; below, "Latent events"): script
events of up to 4 MiB sent little by little, both ways. Older builds (protocols 0-20) are refused with WrongVersion in
their own version.

**SixM protocol 20 (v0.2 snapshot deltas):** `PROTO` was 20. A Snapshot's players are whole states or changes from a state
the receiver acknowledged, and their age is a varint (below, "Snapshot deltas"). Older builds (protocols 0-19) are
refused with WrongVersion in their own version.

**SixM protocol 19 (v0.5 client mod policy):** `PROTO` was 19. Adds messages 17 (ModsRequest) and 18 (ModsReport): a
server with a mod policy asks a joining player's game for its loaded mods before anything else of the join (below,
"Joining"; docs/sixm/client-mods.md). Older builds (protocols 0-18) are refused with WrongVersion in their own version.

**SixM protocol 18 (v0.2 explosions, fire and effects):** `PROTO` was 18 (14 and 16 were never released). Adds events 48-52 (Fire, FireOut, FireClear,
Ptfx, PtfxStop; below, "Explosions, fire and effects") and Explosion flag 4 (made by a server script). Older builds
(protocols 0-17) are refused with WrongVersion in their own version.

**SixM protocol 17 (v0.2 wanted levels and police):** `PROTO` was 17. Adds events 88 (WantedSet) and 89 (WantedRules;
below, "Wanted levels and police"). The server holds every player's wanted level, capped at its routing bucket's
maximum, and tells each player its bucket's rules. Older builds (protocols 0-16) are refused with WrongVersion in their own version.

**SixM protocol 15 (v0.2 synced sounds):** `PROTO` was 15. Adds events 80 (SoundPlay) and 81 (SoundStop): scripts'
networked sounds, relayed by the server to players of the same routing bucket within range (below, "Sounds").
Older builds (protocols 0-14) are refused with
WrongVersion in their own version.

**SixM protocol 13 (v0.2 scripted animations and attachments):** `PROTO` was 13. Adds events 72-77 (Anim, AnimStop,
TaskClear, Scenario, Attach, Detach; below, "Animations and attachments") naming entities by an EntityRef. The server
relays them inside the sender's routing bucket and replays what still plays or hangs to late joiners. Protocol 12 is
the interiors and map state work. Older builds (protocols 0-12) are refused with WrongVersion in their own version.

**SixM protocol 12 (v0.2 interiors and map state):** `PROTO` was 12. Adds events 64 (MapIpl), 65 (MapEntitySet),
66 (MapDoor) and 67 (MapReset): the IPLs, interior entity sets and doors the server holds per routing bucket, sent to
the bucket's players, late joiners and players moving in. Server to client only. Older builds are refused with
WrongVersion in their own version.

**SixM protocol 11 (v0.2 boats, aircraft and trains):** `PROTO` was 11 (10 is unused; the explosions work took 18). Adds PlayerState flag bit 12 (`veh_ext`: 12
bytes of landing gear, rotor, nozzle, anchor and train state after the vehicle colours) and event 56 (NetVehicle: a
network vehicle's class and the same state, with its train's engine). Older builds are refused with WrongVersion in their own version.

**SixM protocol 9 (v0.3 proximity voice):** `PROTO` was 9. Adds message 16 (Voice, unreliable Opus frames) and events
44-47 (VoiceSetup, VoiceTarget, VoiceEnd, VoiceMuted; below, "Voice"). The server picks each frame's recipients
inside the speaker's routing bucket only. Older builds (protocols 0-8) are refused with WrongVersion in their own version.

**SixM protocol 8 (v0.3 deferrals and the join queue):** `PROTO` was 8. Adds message 15 (Connecting) and Refuse
reason 7 (rejected by a server script): between the identity proof and Welcome, scripts may hold a join
(`playerConnecting` deferrals) and a full server may queue it, telling the player why it waits (below, "Joining").
Older builds (protocols 0-7) are refused with WrongVersion in their own version.

**SixM protocol 7 (v0.2 weapons and damage):** `PROTO` was 7. Hit (event 7) gains the weapon, the part hit, flags and
a damage time; State (kind 5) ends with the optional health revision the sender applied; adds events 38-43 (Loadout, Projectile,
Explosion, Health, Death, Respawn; below, "Weapons and damage"). The server holds health, armor, life and weapons.
Builds of protocols 0-6 are refused with WrongVersion in their own version, as below.

**SixM protocol 6 (v0.4 client scripts):** `PROTO` was 6. Adds events 34-37 (ResourceStart, ResourceStop,
ResourceWant, ResourceData; below, "Client resources"): the server sends its resources' client and shared scripts to
players, who run them. Older builds (protocols 0-5) are refused with WrongVersion in their own version, so nobody
joins without the server's client scripts.

**SixM protocol 5 (v0.4 network events):** `PROTO` was 5. Adds event 33 (ScriptEvent; below, "Network events"):
server scripts' `TriggerClientEvent` and players' `TriggerServerEvent`. Older builds (protocols 0-4) are refused with
WrongVersion in their own version, as below.

**SixM protocol 4 (v0.2 explicit streaming):** `PROTO` was 4. Adds events 30-32 (StreamIn, StreamOut,
StreamPolicy; below, "Player streaming"): with `scoped_sync`, a client is told when another player leaves its
interest radius without leaving the session. Older builds (protocols 0-3) are refused with WrongVersion in
their own version, as below.

**SixM protocol 3 (v0.3 player identity):** `PROTO` was 3. Adds messages 13-14 (AuthChallenge, AuthProof) and Refuse
reason 6 (identity): every player proves a persistent key before it is admitted (below, "Player identity"). Older
builds (protocols 0-2) are refused with WrongVersion in their own version, as below.

**SixM protocol 2 (v0.2 state bags):** `PROTO` was 2. Adds events 27-29 (state bags, below); nothing else
changed. A protocol-1 build (network ids, no state bags) and a protocol-0 build (0.0.91) are refused the same
way as below, with both protocol numbers in the text.

**SixM protocol 1 (v0.2 network entities):** `PROTO` was 1. The header, Hello (kind 1) and Refuse (kind 4)
keep their v0 layout in every version from now on. A server that gets a Hello of another version answers it
with Refuse 2 (wrong version) stamped with *the sender's* version and naming both protocols and builds, so a
0.0.91 client (protocol 0) shows why instead of waiting 10 s in silence (`Packet::decode_mismatched`,
`Packet::encode_as`, `revived_net::Socket::mismatched`, `Server::refuse_mismatched`; at most 20 answers a second,
one per address, shared with status queries). A client accepts a Refuse of any version the same way. A protocol-1
client facing a protocol-0 server still hears nothing: old servers drop other versions unanswered.

**Versioning since builds reach the PC (B100), protocol 0:** `PROTO` stayed 0. A change that older builds can't read
(a new event type, a new field) goes in together with a server **version floor** (`MIN_PATCH_0_0` in
revived-server): once the server is at least that version it refuses older clients with WrongVersion and
a "please update" text, instead of a silent `PROTO` mismatch. A `PROTO` bump is only for a change the
floor can't cover. Floors so far: 0.0.33 (Outfit), 0.0.35 (shooter id in
Shot and Hit), 0.0.47 (vehicle colours, B102; Ambient message and events, B99), 0.0.50 (aim direction, B117), 0.0.54 (AmbientKill with `how` and the ped activity slots, A109/A110), 0.0.57 (WorldWeather, A113), 0.0.61 (VehicleStatus, A114), 0.0.62 (VehicleStatus health scale fixed, area hosting, A118), 0.0.63 (vehicle presets, AmbientCombat, Wanted, A114/A116). A floor only protects a new server from old clients: run the
server from the same release as the clients.

## Packet
UDP, at most 1200 bytes before encryption (1222 after), little-endian, hand-written encoding (no serde formats on the wire).
```
magic    u32  'RVV0'
proto    u16  protocol version (0)
kind     u8   message kind
flags    u8   bit0 = has reliable part
session  u32  0 before Welcome, then the server's session id
seq      u16  this packet's sequence number (wraps)
ack      u16  newest seq received from the peer
ackbits  u32  which of the 32 before `ack` were received
-- body by kind --
```
Header is 20 bytes. Strings are `u8 len + utf8`, cut at a char boundary to their limit.

**Reliable part** (only when `flags` bit0 is set), between the header and the body:
```
count    u8   1..32 (8 before protocol 30)
count × (rseq u16, len u16, event: type u8 + body)
```
Events are numbered by `rseq` (wraps) and resent in every packet until a packet that carried them is
acked through `ack`/`ackbits`. At most 32 in flight (8 before protocol 30); more wait in a queue.
The server sends many packets a tick to a player in a crowd, so there an event rides at most once a tick: in the tick
it was queued, the next one, and then every other one until its ack. A client that has 24 packets it has not answered
sends an Events message at once, because one ack names only the newest 33. The receiver drops
duplicates and delivers events in `rseq` order. Any message kind can carry a reliable part; kind 8
(`Events`) has no body and is used when there is nothing else to send.

## Messages
| kind | name | dir | body |
|---|---|---|---|
| 1 | Hello | c→s | name (u8 len + utf8, ≤ 24), password hash (32 bytes, below, "Joining"; covers the channel since protocol 27), revived version (u16 ×3), title exe SHA-256 (32 bytes) |
| 2 | Challenge | s→c | salt (16 bytes), the first reply to a Hello without a valid hash |
| 3 | Welcome | s→c | player id u8, tick rate u8 (20), server time u64 µs, players already in (count u8 × (id + name)), max players u8, more u8: players already in not listed, who follow as the session's first reliable Joins (protocol 22) |
| 4 | Refuse | s→c | reason u8 (1 = wrong build, 2 = wrong version, 3 = password, 4 = full, 5 = name taken, 6 = identity: proof failed, challenge expired, or that identity is already playing; protocol 3; 7 = rejected: a server script refused the join or didn't finish checking it in time; protocol 8) + text |
| 5 | State | c→s | client time u64 µs, PlayerState, health acknowledgment tag u8 (0 = not yet applied; 1 = followed by applied revision u8, including revision 0), order revision u16 (0 = none; protocol 31) |
| 6 | Snapshot | s→c | server time u64 µs, count u8, count × (id u8, back u8, age ms varint ≤ 65535, then a PlayerState if back is 0, else a StateDelta from this player's state in the packet `back` before this one) (protocol 20; below, "Snapshot deltas") |
| 7 | Ping | c→s | t0 u64 (client time at send; every 1 s) |
| 8 | Events | both | no body; carries only the reliable part |
| 9 | Bye | both | reason u8 (0 leaving, 1 server shutdown, 2 removed by the server: kick, ban or script; SixM v0.5, no `PROTO` change since receivers already treat unknown reasons as an ended session) |
| 10 | Pong | s→c | t0 u64 (echoed), t1 u64 (server time at reply). Client takes t3 on receipt: rtt = t3 − t0, offset = t1 − (t0 + t3)/2; the lowest-rtt of the last 8 samples wins |
| 11 | Ambient | both | time u64 µs (sender's clock), count u8 (≤ 24), count × AmbientEntity (38 bytes; 12 and 60 before protocol 30). c→s only from the ambient host; s→c the host's entities near the receiver (B99) |
| 12 | Entities | both | time u64 µs (sender's clock), count u8 (≤ 16), count × EntityWrite (60 bytes, below). c→s owner writes; s→c the accepted ones, to everyone else in the world, with `scoped_sync` only to those the entity is in scope for (protocol 1) |
| 13 | AuthChallenge | s→c | scope (32 bytes: names the server), nonce (32 bytes, fresh, good once for 10 s). The answer to a Hello that passed the version, build and password checks (protocol 3) |
| 14 | AuthProof | c→s | nonce (32, echoed), key (32: the player's Ed25519 public key for this scope), signature (64) over `"SixM join proof v2\0"` ‖ scope ‖ nonce ‖ channel id (protocol 3; the channel since 27), then the game's host (protocol 29): name (u8 len, ≤ 16), version (u8 len, ≤ 24), game version (u8 len, ≤ 16), features u32 (bit 0: a mod loader for add-ons). Texts hold only `a-z 0-9 . _ -`; anything else is refused as malformed |
| 15 | Connecting | s→c | text (u8 len + utf8, ≤ 250), position u16, queued u16. The proof was accepted and the join waits: scripts' progress text, and the place in the queue (1 = next; both 0 while not queued). Sent on every change and as the answer to every resent proof (protocol 8) |
| 16 | Voice | both | speaker u8, gen u8, epoch u8, target u8 (0 = normal talk, 1-30 = a voice target), range_dm u16, seq u16, len u16 (1-400) + one Opus frame (48 kHz mono, 20 ms). c→s: speaker, gen, epoch and range are ignored (the server fills them). s→c: the speaker's id and generation, the receiver's own epoch, the mode in `target` (0 proximity, 1 direct) and the falloff distance in decimetres. Unreliable, never resent (protocol 9) |
| 17 | ModsRequest | s→c | nonce (32: this join's AuthChallenge nonce). The server has a client mod policy and waits for the game's mods. Sent once the proof is in and as the answer to every resent proof until the report is whole (protocol 19) |
| 18 | ModsReport | c→s | nonce (32, echoed), total u16 (mods loaded; at most 128 are listed), part u8, count u8, count × (name: u8 len + utf8, ≤ 80; sha256 32 bytes, zeros = unreadable). Part *n* holds mods 8n to 8n+7 of those listed, so count must match; no mods is one empty part (protocol 19) |
| 19 | Bulk | both | seq u32, then to the end of the packet: events as len u16 + (type u8 + body), only ResourceData and Latent. The packet has no reliable part; its header's seq, ack and ackbits are 0 (protocol 23; below, "Bulk lane") |
| 20 | BulkAck | both | next u32 (every segment before it arrived), sack (64 bytes: bit *i*, lowest first, is segment next + 1 + *i*). Header as in Bulk (protocol 23) |
| 21 | KeyRequest | c→s | the client's one-time X25519 key (32), then 225 zero bytes (96 before protocol 39). Always in the clear (protocol 27; below, "Encrypted channel") |
| 22 | ServerKey | s→c | the server's Ed25519 key (32), its one-time X25519 key (32), signature (64), files (u8 len + utf8, ≤ 128: the address the server's files are at, empty = its own; protocol 39). Always in the clear (protocol 27) |
| 23 | Card | both | kind u8 + body, only between the proof and Welcome (protocol 39; below, "Join cards") |

### Events (reliable part)
| type | name | body |
|---|---|---|
| 1 | Join | id u8, name str ≤ 24 |
| 2 | Leave | id u8 |
| 3 | Chat | id u8, text str ≤ 200 |
| 4 | EnterVehicle | seat u8 |
| 5 | ExitVehicle | none |
| 6 | Shot | shooter id u8, origin f64×3, dir f32×3 (unit), weapon hash u32 |
| 7 | Hit | shooter id u8, target id u8, damage u16, weapon hash u32, component u16 (the part hit, the game's number), flags u8 (1 will kill, 2 silenced, 4 explosion, 8 melee), time ms u32 (the shooter's estimate of the server clock, low 32 bits) (protocol 7 added the last four) |
| 8 | Weather | type hash u32, blend f32 (0..1) |
| 9 | Clock | minutes since midnight u16 |
| 10 | Outfit | id u8, count u8 (≤ 64), then count × (item hash u32, variant u32) |
| 11 | AmbientOffer | on u8 (0/1), c→s: this client can host ambient sync (B99) |
| 12 | AmbientHost | id u8, s→c: who the receiving player gets the ambient world from now: its own id = it hosts the area it is in, another id = it follows that host, 0 = nobody (B99; per player since 0.0.62, A118); 255 = the bucket's population is off, the game makes no NPCs or traffic (SixM v0.2, no version change: older clients suppress their own population too) |
| 13 | AmbientOutfit | key u16, count u8 (≤ 64), then count × (item hash u32, variant u32): an ambient ped's outfit, c→s only from the host, s→c to the others (B111, 0.0.50+). From 0.0.64 the list may end with an extra part (below, "Outfit asset references"); the server passes it on unread |
| 14 | AmbientKill | key u16, how u8 (1 died, 2 went down: knocked out / incapacitated): what happened to a player's copy of the ambient host's ped `key` on their screen; c→s from anyone but the host, s→c to the host only, whose game kills the ped or knocks it out and then reports that state to everyone (A110, 0.0.52+; `how` from 0.0.54). The server's `Ambient::kill` (B119) passes it on only for a key it holds as a ped of the current host, `how` 1 or 2, at most 16 per player per second From 0.0.68 `how` >= 0x80 is a hit, not a death (A119): the low 7 bits are the damage the sender's own shots did to its copy, in steps of 2 health points, summed over 200 ms; the host fires a bullet with that damage into the original and sets the health if the bullet did not do it. From 0.0.87 `how` 3 is "threatened": the sender points a gun at its copy (at most once a second per ped); the host gives its ped the intimidated task towards the nearest armed body, and the server passes 3 only to a host of 0.0.87 or newer (an older one would kill the ped), on the hits' budget. From 0.0.90 `how` 4 is "I threaten store staff" (the copy has the sender's own store ped hidden under it): never passed on; the server makes the sender host its area (`Ambient::rob`: like wanted level 1 for 180 s, the newest robber wins, a wanted host keeps it) so the store's own script runs the hold-up in the robber's game; servers before 0.0.90 drop it |

| 15 | WorldWeather | prev u32, next u32, blend f32 (0..1): the two weather types the title blends and how far. c→s from every client every 5 s; the server relays the weather authority's (the ambient host, else the lowest player id) to the others and sends the last one to joiners (A113, 0.0.57+) |
| 16 | VehicleStatus | id u8, key u16, doors_open u8, doors_broken u8, tyres u8, windows u8 (bit = door, wheel or window index), body u8, engine u8 (health 0..250 = the title's 0..1 x 250; 0.0.61 scaled it wrongly and set every copy to 0): a vehicle's parts and health, sent when they change and again every 15 s while not pristine. key 0 = the car the sender sits in (the server fills id and relays to the others); key != 0 = the ambient host's vehicle `key` (from the host only, relayed with id 0) (A114, 0.0.61+). A118 (0.0.62+): key != 0 goes only to the players following that host |
| 17 | AmbientCombat | key u16, weapon u32, target u8, flags u8, shots u8: what an ambient host's ped does with a gun. weapon = the item hash in its hand (0 = none any more), target = the player id it has as its target (0 = not a player), flags bit0 in combat, bit1 gun on its target, bit2 in or going into cover, bit3 police; shots = a wrapping count of shots fired (the receiver plays the difference, at most 4 at once). c→s from a host when it changes (at most every 120 ms per ped) and every 3 s while armed; relayed to the players following that host (A116, 0.0.63+). The server drops a host's past 40/s on average (burst 120; B121) |
| 18 | Wanted | id u8, level u8 (0..6): a player's wanted level as their own game has it. c→s on change and every 10 s while above 0; the server fills id and relays to everyone else. The host of that player's area sends its police after the player's body (A116, 0.0.63+). The server drops a player's past 2/s on average (burst 6; B121). Protocol 17: the server holds the level, caps it at the routing bucket's maximum (a report above it is answered with WantedSet) and gives joiners everyone's level above 0 |
| 19 | VehicleLook | id u8, key u16, count u8 (≤ 200), then count × item hash u32: the parts fitted to a vehicle (the title's installed items: paint, wheels, body parts, variant pieces). key 0 = the car the sender sits in (the server fills id and relays to the others); key != 0 = the ambient host's vehicle `key` (from a host only, relayed with id 0 to its followers and kept, at most 320 per host, for players who start following later: up to 120 of the vehicles still held, fed a few at a time so other reliable events don't wait behind them, B121) (A114, 0.0.63+) |
| 20 | WorldObject | id u8, model hash u32, place f32×3, state u8 (bit 0 broken, bit 1 fully looted): an object of the world (a display case, glass, a till) broke or was emptied on the sender's game (A123, from 0.0.69). c→s from any client (id ignored), at most 20 a second per player; the server fills id, relays it to everyone else and keeps the states (by model and exact place, at most 2000) for players who join later (300 at once). The receiver gives its own object of that model at that place (within 0.12 m) the same state. |

| 22 | NetCreate | req u16 (≠ 0), kind u8, model u32, place f32×3. c→s: network the sender's local entity; the sender owns it (protocol 1) |
| 23 | NetSpawn | NetId, owner u8, epoch u16, req u16, kind u8, model u32, place f32×3. s→c: entity exists; `req` is the creator's request number in the creator's copy, 0 in all others. Sent to everyone on creation, and to joiners (through the paced backlog) for every live entity |
| 24 | NetOwner | NetId, owner u8, epoch u16. s→c: new owner (migration or a server decision); writes now need `epoch` |
| 25 | NetDelete | NetId. c→s from the owner; s→c to everyone: gone |
| 26 | NetRefused | req u16, why u8 (1 world full, 2 per-player limit of 256, 3 bad kind or place, 4 the routing bucket's entity lockdown; added without a protocol change: older clients read it as an unknown reason). s→c |
| 27 | StateSet | Bag, key str ≤ 64, rev u64, Value. s→c: a state bag key's new value (Value none = removed) at revision `rev` (protocol 2) |
| 28 | StateWrite | Bag, key str ≤ 64, Value. c→s: the sender sets a key of its own player bag or of an entity it owns (protocol 2) |
| 29 | StateRefused | Bag, key str ≤ 64, why u8 (1 read-only, 2 not the entity's owner, 3 no such bag, 4 bag or world full, 5 rate). s→c (protocol 2) |
| 30 | StreamIn | id u8. s→c: player `id` came within the receiver's interest radius; full-rate snapshots follow (protocol 4) |
| 31 | StreamOut | id u8. s→c: player `id` left the receiver's interest radius but is still in the session; it is now sampled every `interval_ms` of the policy, or never (protocol 4) |
| 32 | StreamPolicy | enter_m u16, exit_m u16, interval_ms u16. s→c, once after the Welcome when the server runs `scoped_sync`: the receiver's world's radii and distant sample interval (protocol 4) |
| 33 | ScriptEvent | part u8 (0 first, 1 more); first: name str ≤ 128, total u32 (≤ 16384); then len u16 (≤ 480) + bytes. Both ways: one chunk of a script network event (protocol 5; below, "Network events") |
| 34 | ResourceStart | name str ≤ 64, list [u8; 32], size u32 (≤ 4 MiB), more u8 (0/1; protocol 33). s→c: resource `name` has client scripts; `list` is the SHA-256 of its file list and `size` its length; `more`: another ResourceStart follows, and no resource starts before the last of them (protocol 6; below, "Client resources") |
| 35 | ResourceStop | name str ≤ 64. s→c: resource `name` stopped (protocol 6) |
| 36 | ResourceWant | n u8 (1-16), then n × [u8; 32]. c→s: send these blobs, by SHA-256 (protocol 6) |
| 37 | ResourceData | part u8 (0 first, 1 more); first: digest [u8; 32], size u32 (≤ 4 MiB); then len u16 (≤ 1120) + bytes. s→c, in the bulk lane: one chunk of a wanted blob (protocol 6) |
| 38 | Loadout | rev u16, current u32 (weapon in hand, 0 none), count u8 (≤ 64), count × (weapon hash u32, ammo u16). c→s: the sender's weapons as its game has them, after applying loadout revision `rev`; s→c: the server's list after a script changed it, under a new `rev` (protocol 7) |
| 39 | Projectile | id u8, weapon u32, model u32, origin f64×3, velocity f32×3 (m/s). Both ways: a grenade, rocket or other projectile (protocol 7) |
| 40 | Explosion | id u8, kind u16 (the game's explosion type), place f64×3, damage scale f32, camera shake f32, flags u8 (1 audible, 2 invisible, 4 made by a server script: id 0, every game deals its damage; protocol 18), owner u32 (network id, script form; 0 none). Both ways (protocol 7) |
| 41 | Health | id u8, health u8 (a full bar is 200), armor u8, rev u8. s→c: a player's health and armor as the server holds them (protocol 7) |
| 42 | Death | id u8, killer u8 (0: no player), weapon u32 (0: unknown). s→c to everyone in the world (protocol 7) |
| 43 | Respawn | id u8, place f32×3, heading f32 (radians). c→s (id ignored): the dead sender asks to come back there; s→c to everyone in the world: it is back, at full health (protocol 7) |
| 44 | VoiceSetup | range f32 (0-1000 m; 0 = muted), channel u32 (0 = proximity), listen count u8 (≤ 16) × channel u32. c→s: the sender's talker range and legacy Mumble channel (protocol 9) |
| 45 | VoiceTarget | target u8 (1-30), count u8 (≤ 128; 64 before protocol 30) × player id u8, count u8 (≤ 16) × channel u32. c→s: replaces voice target `target` (empty lists clear it) (protocol 9) |
| 46 | VoiceEnd | id u8, gen u8. s→c: drop queued audio. id = another player: their audio below generation `gen` is stale; id = the receiver: frames with an epoch other than `gen` are stale (protocol 9) |
| 47 | VoiceMuted | id u8, muted u8 (0/1). s→c: the server muted or unmuted that player's voice (protocol 9) |
| 48 | Fire | id u8, fire u32, handle u16, place f64×3, children u8 (≤ 25), gas u8 (0/1). c→s (id, fire 0): the sender started its fire `handle`; s→c: world fire `fire` (from 1) burns, started by player `id` as `handle` (0 and 0: a server script) (protocol 18) |
| 49 | FireOut | id u8, fire u32, handle u16. c→s: the sender's fire `handle` is out; s→c: world fire `fire` is out (fire 0 to its starter: refused) (protocol 18) |
| 50 | FireClear | id u8, place f64×3, radius f32 (0-500 m). Both ways: every fire within radius goes out (protocol 18) |
| 51 | Ptfx | id u8, handle u16, asset u32, effect u32 (joaat), place f64×3 (offset when on an entity), rotation f32×3 (degrees), scale f32 (0-100), entity u32 (network id, script form; a player's ped is its id), axis u8 (bits 1 x, 2 y, 4 z), flags u8 (1 looped, 2 on entity). Both ways: a networked particle effect (protocol 18) |
| 52 | PtfxStop | id u8, handle u16. Both ways: player `id`'s looped effect `handle` stopped (protocol 18) |
| 56 | NetVehicle | NetId, epoch u16, class u8, VehicleExt (13 bytes, below), engine NetId (0:0 = none). c→s from the vehicle's owner under its epoch; s→c the newest accepted state to everyone else in the world, to late joiners after the NetSpawn, and to the owner too when a script set it (protocol 11) |
| 57 | BackWeapons | id u8, count u8 (≤ 2), then count × weapon hash u32 (none 0, none twice). c→s (id 0) the long guns the player carries, the one in hand included, on every change; s→c less those a loadout its game reported doesn't hold and those a script took away, to everyone else in the world when that changes and to late joiners. Receivers don't show the one in the player's hands (protocol 25) |
| 64 | MapIpl | name str (1-64 bytes, lowercase), state u8 (0 clear, 1 active, 2 removed). s→c: an IPL of the receiver's routing bucket (protocol 12) |
| 65 | MapEntitySet | interior point f32×3, name str (1-64 bytes, lowercase), state u8 (as MapIpl). s→c: an entity set of the interior at that point (protocol 12) |
| 66 | MapDoor | door hash u32, model u32, place f32×3, state u8 (0-6 as `DoorSystemSetDoorState`, 255 = removed), ratio tag u8 (0 none, 1 then f32 in -1..1). s→c: a door of the bucket's door system (protocol 12) |
| 67 | MapReset | (empty). s→c: the receiver left its routing bucket; it undoes the bucket's map state before the next bucket's (protocol 12) |
| 72 | Anim | id u8, ped EntityRef, dict str (≤ 64), name str (≤ 64), blend in f32, blend out f32, duration i32 (ms; -1 = the clip's length), flags u32 (1 loop, 2 hold last frame, 16 upper body, 32 player control; others kept), rate f32 (0-10). Both ways: c→s for the sender's own ped or a network ped it owns (id ignored); s→c to the rest of the world, `id` = the player who started it (0 = a server script, sent to the ped's own player too) (protocol 13) |
| 73 | AnimStop | id u8, ped EntityRef, dict str, name str, blend out f32. Both ways, as Anim (protocol 13) |
| 74 | TaskClear | id u8, ped EntityRef, how u8 (0 tasks, 1 immediately, 2 secondary). Both ways: ends the ped's animations and scenario (protocol 13) |
| 75 | Scenario | id u8, ped EntityRef, name str (≤ 64), place f32×3, heading f32 (degrees, 0-360), flags u8 (1 at the place, 2 play the enter clip). Both ways (protocol 13) |
| 76 | Attach | id u8, entity EntityRef, to EntityRef, bone i32 (the game's bone index, or 0x40000000 \| bone tag), offset f32×3 (each ≤ 50 m), rotation f32×3 (degrees), flags u8 (1 soft pinning, 2 collision, 4 is ped, 8 fixed rotation). Both ways; entity and to differ (protocol 13) |
| 77 | Detach | id u8, entity EntityRef, flags u8 (1 dynamic, 2 collision). Both ways (protocol 13) |
| 80 | SoundPlay | id u8 (c→s 0; s→c the player playing it), sound u16 (that player's number for it), anchor (below), name str (1-64), set str (≤ 64, may be empty), range f32 (0-500 m; 0 = 60 m). c→s: a script played a networked sound; s→c: play it (protocol 15) |
| 81 | SoundStop | id u8 (c→s 0), sound u16. c→s: the sound was stopped, released or finished; s→c: stop it (protocol 15) |
| 88 | WantedSet | level u8 (0..6). s→c to the player itself: the server set its wanted level (a server script, or a report above its bucket's maximum); its game takes it and reports it back with Wanted (protocol 17) |
| 89 | WantedRules | max u8 (0..6), dispatch_off u32 (bit n = FiveM dispatch service n is off; bits 1-15 only). s→c on join, on a routing bucket move and on every change: the rules of the receiver's bucket (protocol 17) |
| 96 | Latent | id u32 (the sender's number for the event), part u8 (0 first, 1 more, 2 cancel); first: name str ≤ 128, total u32 (1 to 4 MiB); first and more: len u16 (1-1120) + bytes. Both ways, in the bulk lane: one part of a latent script event (protocol 21; below, "Latent events") |
| 104 | Sit | id u8, scenario u32 (the game's scenario type hash; 0 = up again). Both ways: a player sits, leans or otherwise uses a scenario of the world (protocol 24; below, "Stance") |
| 105 | WeaponLook | id u8, weapon u32, count u8 (≤ 16), count × item hash u32. Both ways: what is fitted to the weapon the player holds (protocol 24; below, "Stance") |
| 112 | Pickup | pickup u32, model u32 (0 = no prop), pos f32×3, heading f32 (degrees, 0 to under 360). s→c: a pickup of the receiver's bucket can be collected; the same number again replaces it (protocol 26; below, "Pickups") |
| 113 | PickupOut | pickup u32. s→c: it was collected or removed (protocol 26) |
| 114 | Convars | count u8, then per part: name str ≤ 64 (letters, digits, `_ - . :`), total u16; unless total is 0xFFFF (clients may no longer read it), at u16, len u16, bytes. s→c: parts of convars' values, at most 480 bytes of parts (protocol 28; below, "Replicated convars") |
| 115 | StateChunk | u16 len 1-480, bytes. Both ways: bytes ahead of the packed value in the next StateSet or StateWrite (below, "State bags"; protocol 32) |
| 120 | PlayerOrder | rev u16, order (below, "Player orders"). s→c to the player itself: a server script has its game do this (protocol 31) |
| 121 | PlayerOrderRefused | rev u16, why u8, text str ≤ 120. c→s: the game didn't carry that order out (protocol 31) |
| 122 | Dress | rev u16, count u8 (≤ 64), then count × (item hash u32, variant u32); no item 0 or 0x52564F31. s→c to the player itself: wear exactly this until told otherwise; count 0 = what it wore before (protocol 35; below, "Outfits from scripts") |
| 123 | Dressed | rev u16, why u8, count u8 (≤ 64), count × item hash u32, text str ≤ 120. c→s: what came of that outfit, and the items the game doesn't have (protocol 35) |
| 124 | CarCondition | net, epoch u16, rev u16, condition (18 bytes; below, "Cars"). Both ways: a network vehicle's locks, damage and fuel (protocol 38) |
| 125 | CarParts | net, epoch u16, rev u16, count u8, count × item hash u32 (ascending, none 0 or twice). Both ways: the parts fitted (protocol 38) |
| 126 | CarPlate | car (below, "Cars"), rev u16, 8 bytes of `A-Z`, `0-9` and space. Both ways (protocol 38) |
| 127 | CarDents | car, rev u16, part u8, parts u8 (≤ 15), len u16 (≤ 860), bytes. Both ways: one part of a car's dents (protocol 38) |
| 128 | CarSet | net, epoch u16, rev u16, change (below, "Cars"). s→c to the owner: a script did this to its vehicle (protocol 38) |

Ids in Chat, Outfit, Shot and Hit are the sender's: clients send 0, the server fills them in.

## Network entities (SixM v0.2, protocol 1; `server/src/netid.rs`, `revived_net::netview`)
Behaviour follows FiveM's public documentation of OneSync network ids, ownership and orphan modes, not its source.
- **NetId** = index u16 (1..4096, a slot) + gen u16 (the slot's lifetime generation, never 0). Every world
  (routing bucket) issues its own; they never cross worlds. Ids are not game handles: each game binds them to
  its own entities. Freeing a slot raises its generation (wrapping past 0) and the slot is not handed out again
  for 5 s, so packets about the last occupant drain first.
- **kind**: 1 vehicle, 2 ped, 3 object; anything else is refused on decode.
- **EntityWrite** (60 bytes): NetId, epoch u16, place f64×3, rotation quaternion f32×4, velocity f32×3,
  health u16 (65535: not known, such as before any game has the entity; receivers leave the health alone).
- **Owner and epoch.** Each entity has one owner (a player id, or 0: the server holds it and nobody writes) and
  an epoch that starts at 1 and rises on every owner change. The server applies a write only if the slot is
  live, the generation matches, the sender is the owner and the epoch is the current one; it counts each kind of
  refusal (`NetStats`). So a write delayed past a migration (also one from a player who got the entity back
  since), and a write naming a freed or reused slot, change nothing. Receivers apply the same test with
  `NetView` and also drop a relay older than the newest applied.
- **Relay.** Accepted writes go out once per tick, the newest per entity, in `Entities` messages to everyone
  in the world except the owner. So that a lost last write doesn't leave a resting entity in the wrong place, every place is
  sent again now and then: 32 entities every quarter of a second in a joiner's first 10 seconds, then 16 a second in turn.
- **The server's moves.** A place set by the server is sent to everyone, the owner included, and repeated until
  the owner's writes show it, for up to 2 s. The owner's writes from before that are refused.
- **Hand-over.** The driver of a network vehicle becomes its owner (within 6 m, 15 m for an aircraft, by model and seat; not
  trains). A server-made entity whose owner is more than 350 m away goes to the nearest player within 300 m
  ([who owns an entity](sixm/entity-sync.md#who-owns-an-entity)).
- **Owner leaves** (Bye, timeout or a restarted session): each of its entities goes to the nearest remaining
  player with a known place (else the lowest id). With nobody left, client-created entities are deleted;
  server-created ones (`Server::create_entity`) stay unowned and go to the next player that joins. A restarted
  session gives up its entities the same way and learns the world again from its backlog.
- **Joiners** get a NetSpawn for every live entity through the paced backlog. An owner change or delete that
  happens while a spawn is still waiting there updates or removes it, so the joiner never learns a stale owner.
- **Server API** (for the scripting runtime): `create_entity`, `delete_entity`, `set_entity_owner`.
- **In the game:** [entity-sync.md](sixm/entity-sync.md).
- **Not yet:** clients asking for ownership, and spawns by distance (every player of a world knows all its entities).

## State bags (SixM v0.2, protocol 2; `server/src/statebag.rs`, `revived_net::statebag`)
Behaviour follows FiveM's public state bag documentation (GlobalState, `Player(id).state`, `Entity(e).state`,
replicated or not, `sv_stateBagStrictMode`), not its source.
- **Bag** on the wire: kind u8, then 0 = global (nothing more), 1 = player (id u8, not 0), 2 = entity (NetId).
  Names as FiveM writes them: `global`, `player:<id>`, `entity:<net index>`; the bag itself keeps the generation,
  so a bag never outlives its entity into the next one in the slot.
- **Key**: 1-64 bytes of UTF-8, no control characters. **Value**: type u8, then 0 none (the key is removed),
  1 bool (u8 0/1), 2 int (i64), 3 float (f64, finite), 4 string (u16 len ≤ 512 + UTF-8), 5 bytes (u16 len ≤ 512),
  6 vec3 (f32×3, finite), 7 packed (u16 len 1-480 + bytes). Anything else is refused on decode. The largest event is
  under 700 bytes.
- **Packed values** (protocol 32) are one MessagePack array with one value in it, packed as script events' arguments are:
  a table, another vector or a string past 512 bytes. At most 8 KiB. All but the last 480 bytes or fewer go ahead in
  `StateChunk`s. Other events may come between them, but no other state event, and the connection joins them before
  anything reads the event. A value whose pieces pass 8 KiB, or that doesn't unpack, is dropped with its event.
- **Limits** (server): 128 keys and 64 KiB per bag, of which 16 KiB last written by clients, and 2 MiB per world; a write
  past them is refused with 4. Client writes: 30 a second per player on average, burst 60, and 8 KiB a second, burst
  32 KiB (5 past either).
- **Who writes.** The server, any bag. A client: its own player bag and the bag of an entity it owns now (by the
  netid registry), never the global bag, and nothing when the server has `state_bag_strict = true`. A refused
  write gets `StateRefused` to the sender only; the client drops its own unconfirmed value. An accepted one goes to
  everyone in the world, the writer included, as `StateSet` (a write that changes nothing gets the server's current
  value back, to the writer only).
- **Replicated or local-only.** The server may set a key local-only: it is kept and handlers see it, but no client
  hears of it (a key that was replicated is removed on clients). Client local-only writes never leave the client.
- **Revisions.** Every change in a world takes the next number of that world's counter (u64). The global bag is one
  bag for the whole server: the root world numbers its changes and every routing bucket holds the same copy under
  that number. A receiver ignores a `StateSet` older than the revision it holds for that key, removals included.
- **Scope.** Player and entity bags live in their routing bucket and reach only its players; the global bag reaches
  every bucket. Inside a world every player hears every bag (entities are not streamed in or out yet, v0.2 item 2).
- **Lifetime.** An entity's bag is removed with its id (`NetDelete`), a player's with its `Leave`; receivers drop
  them on those events, and a `StateSet` for an entity id the receiver does not hold live is ignored. Nothing is
  sent for the removal and change handlers are not called.
- **Joiners** (and restarted sessions) get every replicated key as `StateSet` through the paced backlog, after the
  NetSpawns: global, then players, then entities, oldest revision first, at most 4096 (the newest win). A change
  made while a player's backlog still drains goes behind it, replacing a pending copy of that key in place, so it
  never overtakes the spawn or the older value. The same goes for a player with 128 or more unacknowledged events (more
  changes than its link carries), and for NetSpawns, except the creator's own. A deleted entity takes its waiting events
  with it.
- **Change handlers** (FiveM's `AddStateBagChangeHandler`): `Server::add_state_handler(key, bag filter, f)` runs
  after every accepted change in any world, with bucket, bag, key, value, revision, replicated and source (player
  id, 0 = server); global changes once. `StateView::add_change_handler` does the same on a client for changes it
  can see (its own writes, the server's sets, a refusal that takes a write back).
- **Server API** (for the scripting runtime): `set_state(bucket, bag, key, value, replicated)`, `state(...)`,
  `add_state_handler`, `remove_state_handler`.
- **Scope:** with `scoped_sync`, an entity's bag goes only to players the entity is in scope for. A NetSpawn is followed by
  the bag's current keys, and a NetDelete ends the bag for that player ([details](sixm/scoped-sync.md#network-entities)).
- **Not yet:** per-key client write permissions beyond ownership, nested keys (FiveM's `x:y` convention works as a plain key).

## Network events (SixM v0.4, protocol 5; `revived_proto::netevent`, `revived_net::netevent`, `server/src/netevent.rs`)
Behaviour follows FiveM's public documentation of network events (`TriggerClientEvent` to a player or `-1`,
`TriggerServerEvent`, `RegisterNetEvent`, `source`), not its source.
- **Payload.** An event is a name (1-128 bytes of UTF-8, no control characters) and its arguments packed as one
  MessagePack array (nil, booleans, integers, floats, strings or bin, arrays, maps; vectors as `ext 8` of type 2, 3 or 4 for
  that many components and 5 for a quaternion (x, y, z, w), big-endian f32s, or f64s where an f32 would lose something
  (protocol 32); functions as `ext 8` of type 6 (protocol 33); no other extension types, no nil or NaN
  map keys, at most 32 levels within an argument and 131,072 values in all). At most 16 KiB; senders refuse more (a Lua error in the caller).
- **Chunks.** A payload goes as consecutive ScriptEvent chunks of up to 480 bytes: the first names the event and its
  total size, the rest carry bytes only. Script events are never urgent, so they keep their order among themselves;
  other events may sit between two chunks. The receiver joins chunks until it holds `total` bytes. A `more` chunk with
  no event open, a chunk past the total, or a new first chunk while one is open drops that event (counted). A restarted
  session forgets a half-received event.
- **Client to server.** Each player may send 20 events a second on average (burst 50) and 8 KiB of payload a second
  (burst 32 KiB); the whole size is charged at the first chunk, and an event over budget is dropped with the rest of
  its chunks. Whole events wait for the script runtime with the sender's id (`source`) and routing bucket. Only
  handlers of resources that called `RegisterNetEvent` for the name run; an event nobody registered, or one whose
  arguments don't unpack, is dropped and logged. The server never relays a client's event to other clients.
- **Server to client.** `TriggerClientEvent(name, id, ...)` goes to that player in whichever bucket it is; `-1` goes
  to every connected player in every bucket, as in FiveM. The server API can also address one bucket
  (`EventTarget::Bucket`). A player with 512 or more reliable events waiting is skipped (counted; for one player,
  the script's log says so). A client delivers only events its scripts registered and counts the rest. A client
  sends at most 256 waiting reliable events' worth of script events.
- **Functions (protocol 33).** The extension holds a big-endian u64, the number the sender gave its function; at most 256 in
  one event. It is good only between the sender and the peer it went to. Three events, which only the runtimes send and
  no script can send or handle, go with it, both ways and in the same budgets, except that a client's answers to the
  server's calls are free:
  - `__sixm_internal:funcCall` `(function, call, [arguments])`. `call` is the caller's number for the answer, 0 for none.
  - `__sixm_internal:funcReply` `(call, true, [results])` or `(call, false, reason)`. The server gives players no reason
    from its scripts' errors.
  - `__sixm_internal:funcDrop` `(function, times, function, times, ...)`: the receiver holds these no more, having got each
    `times` times since it last said so. A function sent again meanwhile stays.
  The owner refuses a call for a function it did not send to that peer, or took back. Everything between two peers ends
  with the session, and a resource's functions with the resource. The server holds at most 1,024 functions of a player's and
  keeps 1,024 for one; a client keeps 4,096 for the server. An event past what a receiver may hold is dropped.
- Client scripts send and receive these events since
  protocol 6 (below); the bot's `--net-event` and `--listen` send and log them too.

## Bulk lane (SixM v0.4, protocol 23; `revived_proto::bulk`, `revived_net::bulk`)
Client script downloads and latent events, both of which may take thousands of packets. They used to share the reliable
part's 8 events in flight, which carried 19 KB/s at best, less with every millisecond of ping, and made ordinary
events wait behind them.
- **Segments.** Whole events, 1 to 32 of them, are packed into segments of up to 1,176 bytes, one to a packet. A segment
  is resent as it was until acknowledged. The receiver delivers segments in order, whatever the order of the ordinary
  events: the two lanes never wait for each other, and nothing orders an event of one against an event of the other. One
  exception: after a join or a routing bucket move the server holds latent events back until the player has acknowledged
  the world it entered with. Changes queued behind that don't hold them back.
- **Outside the sequence.** Bulk and BulkAck packets take no `seq` and ack nothing in their header, so a burst of them
  can't push other packets out of the 33 an ack names. They count as a sign of life.
- **Acks.** The receiver acks every second new segment at once and the rest, copies included, with one ack on its next
  poll (client) or tick (server), naming everything that arrived. At most 512 segments are on their way or waiting for a
  gap. An ack is always 88 bytes: a relay passes a player 32 bytes for each byte the player sends
  (docs/sixm/hosting.md), so two segments' ack earns the next two.
- **Loss.** A segment is lost when a later one was acknowledged and its own ack is overdue by the usual round trip plus
  four times its variation (at least 40 ms), or after more than twice that with no later ack, doubling with every
  silence.
- **Window.** 10 segments at first, at least 4. It doubles every round trip until the path shows a limit, then grows by
  a sixteenth (at least one segment) for each round that used it up. It shrinks when even the quickest round trip of a
  round is longer than the shortest one of the last 10 to 20 s by a quarter and 25 ms (a queue is building up), or when
  more than 3% of 40 or more segments were lost. So a download backs off before it delays the game's own packets, and
  the random loss of a bad link hardly slows it. When a whole window goes unanswered it starts again from 4 and doubles
  up to half of what it was.
- **Rate.** On top of the window, the server sends each player at most `download_rate` KiB/s (256; 16-2048), resent
  segments included. Clients send at 256 KiB/s at most and keep latent events to their own budget (below).
- **Sharing.** Ordinary packets go out first each tick. A download and latent events to one player get half the room
  each while both have something to send, taking turns at an odd packet. Only what may go out now is queued, so the rest
  can still be cancelled.
- **Limits.** A receiver ignores segments past the 512 and acks of segments never sent. A segment that doesn't decode,
  or is empty, or holds more than 32 events or any other kind, is skipped, and so is a ResourceData or Latent in the
  reliable part of a packet; from a player either is evidence for the anticheat's `events` check, looked at once a tick.
  Segments waiting for a gap take up to about 600 KB per player on the server (512 of 1,176 bytes) on top of the latent
  events' own limits. The sender believes acks: a modified client that acks segments it never got makes the server send
  faster, but at most at `download_rate`, and only loses its own data.

Speeds measured with bots are in [the capacity notes](sixm/CAPACITY.md#2026-12-22-bulk-lane-throughput).

## Latent events (SixM v0.4, protocol 21; `revived_proto::netevent`, `revived_net::latent`, `server/src/netevent.rs`)
FiveM's `TriggerLatentClientEvent(name, player, bps, ...)` and `TriggerLatentServerEvent(name, bps, ...)`, from their
public documentation. The payload is packed as for a network event and delivered to the same handlers.
- **Parts.** Up to 4 MiB in Latent parts of up to 1,120 bytes (992 in the first; 480 for events slower than
  4,480 bytes a second): the first names the event and its size, the rest carry
  bytes. Every part names its event by the sender's id, so several latent events and ordinary events interleave. An
  empty part, a size of 0 or over 4 MiB, or a name starting `__sixm_internal:` is refused on decode.
- **Rate.** Each event earns `bps` payload bytes a second per receiver, kept for at most 0.25 s (or one part). 0 or less
  sets no limit of its own. Parts travel in the bulk lane (above) as it has room, so ordinary events don't wait for
  them. Concurrent events take turns. An event so slow that it earns no part in 15 s sends the bytes it has earned.
- **Speed.** What the bulk lane carries: up to `download_rate` to a player, and the budget below from one.
- **Limits.** One side has at most 16 events part-sent to a peer, in two lanes that never wait for each other: 8 small
  ones (up to 64 KiB) and 8 larger ones, which hold at most 8 MiB in all from the server to a client and 4 MiB from a
  client to the server. Further ones wait their turn. An event may start before an older one of its lane that doesn't
  fit yet, as long as the older one still fits beside all that overtook it once those before it are done. A receiver
  drops an event that would pass 16 events or those bytes (8 x 64 KiB for small ones on top), one opened twice or one
  past its size (counted as broken), and ignores parts of no open event. It buffers bytes as they arrive, not the size
  claimed.
- **Budgets.** A client sends at most 64 KiB/s of latent payload in all and starts at most 10 latent events a second
  (burst 10). The server allows each player 96 KiB/s (burst 256 KiB) and 20 starts a second (burst 50), apart from the
  budget for ordinary events, and drops the rest of an event over budget. Server scripts may have 256 latent events
  (64 MiB) on their way, client scripts 64 (16 MiB); one payload to many players counts once.
- **Held memory.** The server drops a player's event when none of its parts came for 60 s (counted as broken). It holds
  at most 64 MiB of half-received events for all players; past that, the player holding the most loses theirs (counted
  as over budget). Neither counts as cheating.
- **Ending.** Cancel makes the receiver forget its part. A player who leaves, times out or starts a new session loses
  what was on its way in both directions; a routing bucket move doesn't interrupt it. Stopping the sending resource
  doesn't either. Players who join after the call don't get the event.

## Client resources (SixM v0.4, protocol 6; `revived_proto::resource`, `revived_net::resources`, `server/src/delivery.rs`)
FiveM's public documentation has clients download the client files of the server's resources and cache them by
content. SixM does that over the game connection:
- **Announce.** For every running resource with `client_scripts` or `shared_scripts`, in start order, the server sends
  ResourceStart: the name and the SHA-256 and size of its *file list*. A file list is `n u16`, then for each file
  `path str ≤ 200, size u32, sha256 [u8; 32]`: the shared scripts, then the client scripts, in manifest order, at most
  256 files, 4 MiB each and 16 MiB in all. Paths are relative and `/`-separated, with no `..`, `.`, empty parts, `\`
  or `:`. After the files (protocol 33) come the manifest's `export` lines: `n u16` (≤ 256), then `n` names `str ≤ 128`.
  Then (protocol 34) come its `provide` lines, the other resource names it answers to: `n u8` (≤ 32), then `n` names `str ≤ 64`.
  ResourceStart's `more` is 1 while another one follows at once, as in the row a new player gets. The client starts none of
  a row before its last one is there, so scripts can tell a resource that is coming from one that isn't. A new player, or a new session of a player, gets every ResourceStart right after the Welcome; a start,
  restart (always announced again, even with the same files) or stop later goes to everyone. Server scripts are
  never sent.
- **Ask.** The client asks for each blob (a list, then the files it names) it doesn't hold, by SHA-256, at most 16 per
  ResourceWant. It keeps blobs in memory while a resource uses them, and the game client also in a cache folder
  (`sixm-cache/resources/` next to its DLL), one file per digest, read back only if the contents still match. A
  rejoin downloads only what changed.
- **Send.** The server answers wants only for digests of resources it announces now (others are counted and
  ignored), at most 1,024 waiting per player. Each blob goes as consecutive ResourceData chunks of up to 1,120
  bytes, the first with its digest and size, in the bulk lane (above), so chat and script events get through during a
  large download.
- **Check and start.** The client checks every whole blob against its SHA-256 and drops one that doesn't match, and
  refuses a list with a bad path or size (that resource never starts). It starts resources in announced order: one
  still downloading holds back those after it, as they may depend on it. ResourceStart for a running resource
  restarts it; ResourceStop stops it; a new session stops everything until the server announces it again.


## Weapons and damage (SixM v0.2, protocol 7; `server/src/weapons.rs`, docs/sixm/weapons.md)
Behaviour follows FiveM's public documentation of `weaponDamageEvent`, `explosionEvent`, `startProjectileEvent` and
the weapon natives, not its source. Weapon, model and explosion numbers are GTA VI's own, passed through.
- **Health is the server's.** Each player has health (200 is full), armor (up to 100), a life and a revision. Hits from
  other players change them on the server only: armor takes damage first, `will kill` empties both. Every change the
  server makes raises the revision and goes out as Health to everyone in the world. A player's game sets its own
  health and armor to its Health and then sends that revision in its States; the server believes a State's health and
  armor only when its revision is present and current. Motion is still processed before any acknowledgment. Then a lower value is damage the server didn't see (a fall, a car,
  the game's own peds) and is taken; a higher one is healing, taken as reported, or with `health_strict = true` only up
  to 100 (natural regeneration) and corrected with a new Health at most once a second. Health 0 without the DEAD flag
  says nothing (a State that doesn't fill it in). Snapshots carry the server's health, armor and DEAD flag.
- **Death.** Health 0 from a hit is death credited to the shooter. A State with the DEAD flag is a death the game saw;
  it is credited to the last player who hurt the victim within 10 s, else to nobody. Death goes to everyone. The dead
  take no damage and deal none, and their own claims of life are corrected.
- **Respawn.** A dead player sends Respawn with where its game puts it. The server agrees once `respawn_delay_ms`
  (default 5000) has passed since the death: full health, no armor, a Respawn to everyone and a Health. Earlier asks are
  dropped (the client asks again).
- **Hits.** Checked as before (B98: range, rate, self-hits, PvP rule), and dropped if either player is dead. With
  server scripts running, a hit waits one server pass for `weaponDamageEvent` handlers; a handler that calls
  `CancelEvent` drops it. An applied hit goes to its target (its game plays the reaction only) and its new Health to
  everyone.
- **Weapons.** The server keeps each player's last Loadout and changes it for scripts (`GiveWeaponToPed`,
  `RemoveWeaponFromPed`, `RemoveAllPedWeapons`, `SetPedAmmo`), sending the player its new list under a new loadout
  revision; a report about an older revision is ignored, so a removed weapon doesn't come back. At most 4 reports a
  second (burst 12). Once a loadout is known, a Shot with a weapon it doesn't hold is dropped (weapon 0 is never
  checked) and each shot counts one ammo down. Others see the weapon in hand and aiming in PlayerState as before.
- **Projectiles and explosions.** Dropped if non-finite, a projectile faster than 1000 m/s or starting more than 50 m
  from its sender, an explosion more than 1000 m from its sender, or over 10/s each (burst 30). Otherwise they wait for
  `startProjectileEvent` or `explosionEvent` handlers (cancelable) and go to everyone in the world within 400 m. An
  explosion within 4 m of one another player reported in the last 1.5 s is the same one, and is dropped before the handlers.
- **First report.** The server sends no Loadout until the session's first one from the game. It takes that one whatever
  revision it names: weapons scripts gave until then are added and those they took away go. A list the server knew before
  (a game that restarted, or `RemoveAllPedWeapons`) stands instead. If the result differs from the report, or the
  revision does, it goes back under a new revision.
- **The game client** names a health revision only once the game shows its values, and doesn't take a Hit's damage off
  itself. Its Loadouts start with revision 0 each session.
- **Not yet:** a projectile's fall in Projectile, whether an Explosion may harm the receiver, damage to vehicles and the game's own peds through this path, and server-side
  hit validation beyond range and rate (cheat detection is its own roadmap row).

## Explosions, fire and effects (SixM v0.2, protocol 18; `server/src/effects.rs`, docs/sixm/effects.md)
Behaviour follows FiveM's public documentation of `explosionEvent`, `ptFxEvent`, `fireEvent` (by name) and the client
natives, not its source.
- **Server explosions.** A server script's `AddExplosion` goes as Explosion with id 0 and flag 4 to everyone in the
  world within 400 m; every game deals its damage itself. A player's explosion (no flag 4) is shown without damage by
  the others: its own game deals and reports it.
- **Fires are the server's.** A player's Fire is dropped (and FireOut, fire 0, goes back to it) if non-finite, more than
  300 m from it, past 16 of its own or 128 in the world, over 2/s (burst 8, shared with FireClear), or canceled by a
  `fireEvent` handler. Otherwise the world numbers it and sends it to everyone there, the starter too, and to players
  who arrive later while it burns. It goes out on the starter's FireOut, a FireClear over it, the starter leaving the
  world, or after 10 minutes.
- **Effects.** A Ptfx is dropped if non-finite, more than 500 m from its sender (an offset over 50 m on an entity), over
  10/s (burst 30), past 32 looped ones of its own or 256 in the world, or canceled by a `ptFxEvent` handler. One-shots go
  to players within 400 m, looped ones to everyone in the world and to players who arrive, until a PtfxStop or the
  owner leaves.
- **Cheat findings.** Explosions, fires and effects dropped for place, rate or caps, and explosion types listed in
  `ac_blocked_explosions` (always dropped), are findings of the `explosions` check.

## Voice (SixM v0.3, protocol 9; `server/src/voice.rs`, `crates/sixm-voice`, docs/sixm/voice.md)
Behaviour follows FiveM's public [voice documentation](https://docs.fivem.net/docs/scripting-manual/voice/), not its source.
- **The server picks recipients.** A client sends each 20 ms Opus frame once (message 16, target 0 or a voice target). The server
  looks only at players in the speaker's own world (routing bucket) and sends a copy to each recipient: proximity talk to
  players within the speaker's range (+2 m slack), legacy channel and listen matches only with `voice_client_channels = true`,
  server channels by their mode (non-spatial: everyone in it; spatial: within the channel's distance; muted members are not
  heard, deaf members hear nothing), and voice targets to the listed players and channels. A target names players by id;
  the server binds each id to that admission, so a reused id never inherits someone else's target. Direct beats proximity
  when a listener matches both. A server-muted player is heard by nobody.
- **Stale audio is drained.** Each speaker has a generation and each receiver an epoch, carried in every s→c frame. On
  disconnect, bucket change, legacy channel change and mute the server bumps them and sends VoiceEnd, so clients drop queued
  frames and late packets from before the change.
- **Limits.** 60 frames a second per speaker (burst 120); frames over 400 bytes, targets over 30 and unknown channels are refused.
  Config: `voice` (default true), `voice_proximity` (true), `voice_client_channels` (false; FiveM's `sv_mumble`-style freedom).

## Wanted levels and police (SixM v0.2, protocol 17; `server/src/wanted.rs`, docs/sixm/wanted.md)
- **The server holds every player's level.** Wanted (18) reports are capped at the bucket's maximum; one above it is
  answered with WantedSet (88) down to it. Every accepted report is relayed (receivers forget a level unheard for
  25 s). A server script's `SetPlayerWantedLevel` is held at once and sent as WantedSet; the game reports it back.
- **Rules per routing bucket** (WantedRules, 89): the maximum (0..6) and the dispatch services that are off. Sent on
  join, on a bucket move (with the mover's level capped there) and on every change. Clients apply the lower of
  their scripts' maximum and the server's, and either side's services off. GTA VI has one police dispatch switch:
  it is off while service 1 (police automobile) is off.
- **The wanted player hosts the police** of its area (ambient sync, A116); when it leaves, the area goes to the next
  host, the most wanted first. While a bucket's police dispatch is off a wanted level doesn't move hosting.

## Stance (SixM v0.2, protocol 24; `server/src/stance.rs`, docs/sixm/stance.md)
- **Flags in every state:** crouching (bit 10), `in_cover` (bit 13) and `drive_by` (bit 14, only with `in_vehicle`; `aim`
  says where). Nothing to keep: a joiner sees them in the first snapshot.
- **Sit (104) and WeaponLook (105)** are said on change and again every 10 s. The server fills in the id, keeps the
  newest per player, relays changes only, and tells joiners and the players of a bucket someone moves to. A
  look's items are sorted, without doubles or zeros.
- Nobody sits dead or in a vehicle: the server says `scenario` 0 for them itself and refuses such reports. Both kinds
  together are limited to 5 a second per player (burst 15); getting up is always let through.

## Animations and attachments (SixM v0.2, protocol 13; `revived_proto::anim`, `server/src/anims.rs`, docs/sixm/animations.md)

An **EntityRef** names what an animation or attachment acts on:

```
tag u8 = 1 player   -> id u8              (that player's own ped)
tag u8 = 2 network  -> NetId (index u16, gen u16)
tag u8 = 3 prop     -> owner u8, key u16 (≠ 0), model u64 (≠ 0)   (a client-local object, copied by each viewer)
```

Names (dictionaries, clips, scenarios) are printable ASCII without spaces, at most 64 bytes. Floats must be finite.
A client may only animate or attach its own ped, its own props and network entities it owns; others are counted
as refused. An attachment target must be in the same world: a player there, a live network entity, or one of the sender's own props. The server caps props at 32 per player, subjects at 1024 per world, and reports at 20 a second (burst
40). It keeps per world each ped's playing clips (at most 4), its scenario and each entity's attachment; late
joiners get attachments (parents first), then scenarios, then clips that loop, hold or still have time left, with
the remaining duration. It forgets a player's entries when they leave, die (their clips end and peds attached to
others drop), or change bucket (carried to the new bucket); and an entity's when it is deleted.

## Vehicle classes (SixM v0.2, protocol 11; `revived_proto::vehicle`, `server/src/netid.rs`, docs/sixm/vehicles.md)
- **Classes** are the game's own `eVehicleType` numbers (`veh_class`: 0 car, 1 plane, 2 quad, 5 heli, 6 blimp, 7 bike,
  8 bicycle, 9-11 boat, 12-13 train; 0xfe trailer and 0xff unknown are SixM's). The server never derives one from a
  model: the owner's game reports it (`veh_type`, NetVehicle `class`) or a script names it (`CreateVehicleServerSetter`).
- **VehicleExt** (13 bytes since protocol 25, 12 before): gear u8 (0 deployed, 1 closing, 2 opening, 3 retracted, 4 broken, 0xff none), rotor u8
  (0-255 = rotor or propeller speed 0-1), nozzle u8 (VTOL, 0 forward flight - 255 hover), bits u8 (bit0 engine on,
  bit1 anchored, bit2 train runs forward, bit3 train stops at stations, bit4 tail boom broken), main_rotor u8 and
  tail_rotor u8 (health ÷ 4, 0-250; 0xff unknown), track u8 (0xff none), carriage u8 (0 = the engine, 0xff none),
  cruise f32 (train cruise speed m/s, |v| ≤ 200), lights u8 (bits 0-1 headlights: 0 up to the game, 1 off, 2 on; bit2
  high beams, bit3 left and bit4 right indicator, bit5 siren, bit6 siren without sound; bit7 must be 0). Any other value
  is refused on decode.
- **Players' own vehicles** of every class carry it in PlayerState (bit 12; road vehicles since protocol 25). A road
  vehicle without it has its engine on and its lights up to the receiver's game. **Network vehicles** carry it in NetVehicle: only the
  owner, under the current epoch, may report (others are counted as refused); the server keeps the newest, relays it
  once a tick at most, and hands it to the next owner on migration with the entity. A train link must name another
  live vehicle of the same world that isn't known to be something other than a train, else it is dropped (the rest
  still lands); carriages of a deleted engine lose their link, and a routing bucket move drops it. Late joiners get
  engines before carriages. Senders send on change; a rotor change under 1/16 is not worth a packet (`VehicleExt::differs`).
- **Pilots own aircraft** (protocol 25, `server/src/pilots.rs`): four times a second the server looks for players in the
  pilot's seat (`seat` 0, class 1, 5 or 6, alive) without a network aircraft, for 5 s after they sat down. The nearest network
  vehicle of the same model within 15 m whose known class is an aircraft becomes theirs, unless another player is
  flying it or sat at its controls first
  (NetOwner, new epoch). The player's own `pos` must be within 25 m of `veh_pos`, and a player takes at most one over
  every 2 s. This happens once per flight, so a script's `set owner` during it stands. The aircraft stays
  with its last pilot after landing. A pilot can't `NetDelete` an aircraft the server made.

## Cars (SixM v0.2, protocol 38; `revived_proto::car`, `server/src/cars.rs`, `crates/sixm-lua-client/src/cars.rs`, docs/sixm/vehicles.md)
- **A car** in CarPlate and CarDents is u8 0, net, epoch u16 for a network vehicle, or u8 1, player id u8, model u32 for the car that
  player drives and the server doesn't know. The other events are only about network vehicles.
- **Condition**: lock u8 (0-15), then masks u8 (bit n = door, tyre or window n) for doors open, doors broken off, tyres burst,
  windows gone and windows down, bits u8 (bit0 the tyres can't burst; the others must be 0), dirt u8 (0-150, 0xff unknown),
  body, engine and tank health u16 (0-1000), fuel u16 (thousandths of the tank, 0xffff unknown), capacity u16 (decilitres, 0 unknown).
- **Dents**, once their parts are joined: groups u16 (≤ 256), points u16 (≤ 2048), groups × u16 (ascending, < 4096), points × i16×3
  (1/512 m from the car's middle). No bytes: no dents.
- **Change**: what u8, index u8, value u16; what 13 (everything at once) is followed by a condition, and value says which of it to
  take: bit0 lock, 1 doors open, 2 doors broken off, 3 tyres, 4 windows gone, 5 windows down, 6 bits, 7 dirt, 8 body, 9 engine,
  10 tank, 11 fuel, 12 capacity.
- **Who may say it.** Only the owner, under the current epoch. Each of the four kinds has a revision of its own. The server keeps the newest of each kind and sends it to
  the bucket's other players who know the vehicle, and to late joiners after its NetSpawn. A script's change raises the kind's revision
  (a repair the condition's and the dents'). A condition from up to 64 changes before gets those done to it again; other reports from
  before a change are refused, and the owner makes them again. Parts, plate and dents a script set go to the
  owner as well, a changed condition as a CarSet. A new owner has all of it already, and the one before is told all of it.
- **Limits.** The server passes a car's condition on every 250 ms and its dents every second at most, and takes 40 conditions, 5 parts
  or plates and 6 KB of dents a second from one player, with room for bursts. A world holds 4 MiB of dents.

## Sounds (SixM v0.2, protocol 15; `revived_proto::sound`, `server/src/sound.rs`, docs/sixm/sounds.md)
- **Anchor**: tag u8, then 1 Coord: place f32×3; 2 Player: id u8, place f32×3; 3 Entity: NetId, place f32×3. Every
  place is finite and within 100 km; any other tag, place, an empty name or a range outside 0-500 is refused on decode.
  s→c the place is where the server has the player or entity now; a receiver plays there if it can't find them.
- **The server picks hearers**: players of the sound's world (routing bucket) within its range, worked out again ten
  times a second; entering players get SoundPlay, players past 110% of the range + 5 m get SoundStop. Sounds on a
  player end with its leave or bucket move; sounds on an entity end with it; an entity the world doesn't hold makes a
  Coord sound. The same `sound` again replaces the playing one (SoundStop, then SoundPlay).
- **Limits.** 10 plays a second per player (burst 30), 32 playing per player (more stop the oldest), places more than
  1 km from the sender refused.
## Map state (SixM v0.2, protocol 12; `revived_proto::map`, `server/src/map.rs`, docs/sixm/map-state.md)
- The server holds, per routing bucket, IPLs (by lowercase name) and interior entity sets (by interior point and
  lowercase name), each active or removed, and doors (by the script's door hash) with model, place, lock state and
  optional open ratio. At most 512 IPLs, 512 entity sets and 1,024 doors per bucket. Only server scripts change it;
  a client's map event is dropped.
- A change goes to every player of the bucket, replacing a still-queued copy of the same IPL, set or door in a
  joiner's backlog. A joiner (and a restarted session) gets the bucket's state at the front of its backlog: IPLs,
  then entity sets, then doors. A player moving buckets gets MapReset, then the new bucket's state.
- State 0 (clear) means the bucket stops holding a state: the receiver puts back what its game had before the
  server's first state for that IPL or set. Door state 255 takes the door out of the door system.

## Pickups (SixM v0.2, protocol 26; `revived_proto::pickup`, `server/src/pickups.rs`, docs/sixm/pickups.md)
- The server holds at most 512 pickups per routing bucket, collected ones included. Only server scripts make, change and
  remove them. A client's Pickup or PickupOut is dropped. A place that isn't finite or lies outside the world, or a
  heading outside 0 to 360, is refused on decode.
- **Collection.** With each newest State the server looks which pickups the player stands at. The first living player on
  foot within the radius that has a use for the reward gets it, through Loadout or Health. Scripts may refuse first.
- A change goes to every player of the bucket, replacing a still-queued copy for the same pickup in a joiner's backlog. A
  joiner (and a restarted session) gets the pickups that can be collected. MapReset clears them on a bucket move.

## Player orders (SixM v0.4, protocol 31; `revived_proto::order`, `server/src/orders.rs`, docs/sixm/player-control.md)
- An order is a kind u8 and its fields:

| Kind | Order | Fields |
| --- | --- | --- |
| 0 | Coords | pos f64×3, each within 1000 km of the origin |
| 1 | Heading | f32, degrees, 0 to under 360 |
| 2 | Freeze | on u8 (0 or 1) |
| 3 | Velocity | f32×3 m/s, at most 500 in all |
| 4 | Model | model hash u32 |
| 5 | Warp | vehicle NetId (of the receiver's bucket), seat i8 (-1 driver, to 15) |
| 6 | Leave | flags u32 |
| 7 | Control | on u8 (0 or 1), flags u32 |
| 8 | ForgetWarps | none: the player leaves its bucket, so Warps not carried out yet are dropped |

- An unknown kind or a field out of range is refused on decode.
- **Revisions.** Each order has a u16 revision, one more than the last. They start at 1 with a session and skip 0 when
  they wrap. The server has at most 8 orders under way, plus a ForgetWarps. The others wait on the server, where a newer
  one of the same kind takes the place of an older one (Warp and Leave are one kind here).
- **Order.** The game carries them out one after the other. One is behind it when the game shows it, when it was refused, or
  when a newer one took over.
- **State** names the newest order that was behind the game when the state was read. The server ignores a revision
  that it hasn't sent. Until a Coords or Warp is behind the game, the server puts the target in place of the reported position, for
  scripts and for other players. The cheat checks see the reported one.
- **Refusals.** PlayerOrderRefused gives a reason: 1 this game can't (the server won't send that kind again in this session), 2 not now, 3
  it was tried and failed. It counts once, and only for an order the server sent.
- A new session of the same player gets the model, a freeze, taken controls and all orders that weren't done, under new
  revisions. Orders wait until the world the player entered with has gone out, and a warp into a vehicle until that vehicle's
  NetSpawn has. On a bucket move ForgetWarps goes ahead of the
  NetDeletes of the old bucket.
- A client's PlayerOrder is dropped.

## Outfits from scripts (SixM v0.4, protocol 35; `revived_proto::outfit`, `server/src/dress.rs`, `crates/sixm-lua-client/src/outfit.rs`, docs/sixm/clothing.md)
- The server holds at most one outfit for each player: the last one a script set. While it does, every other player gets that
  list as the player's Outfit, whatever the player's game reports. What the player wore before is kept as its own clothes, and its game's reports
  count again once the outfit is taken off.
- **Dress** names it to the player's game under a revision, one more than the last (from 1 with a session, skipping 0). A
  newer outfit takes the place of one that wasn't sent yet, and there are at most four a second. A new session of the same
  player gets the outfit held for it again.
- The game puts it on, and again after a respawn, a model change or whatever else gives the player a new body.
- **Dressed** says what came of a Dress with items: 0 worn, but for the items listed, which the game doesn't take; 1 this game
  can't dress anyone (the server sends no more in this session); 2 it was tried and failed. The server takes the listed items
  off the outfit it holds. After 1 or 2, or if no item is left, it holds none any more. A Dressed for any other revision than
  the last one sent is dropped, and so is a client's Dress.
- **Outfit** relays: a player's list goes to the others up to three times at once, then at most twice a second, the newest one then. A player who
  arrives (in the session or in the bucket) gets everyone's at once, and the others get theirs.

## The player's console (SixM v0.4, protocol 36; `revived_proto::netevent`, `server/src/netevent.rs`, docs/sixm/player-console.md)

Two network events (event 31's encoding) that only the client itself sends. No script can send, register or handle them, and the server
sends neither.

- `__sixm_internal:command` `(line)`: up to 1,000 bytes without control characters, no leading `/`. The server runs it as a command with the
  player's own permissions, or tells the player it doesn't know it. Unlike an unknown `/` line in the chat, it is never relayed.
  It counts against `rateLimiter_netCommand` with the commands from the chat; what is over is dropped.
- `__sixm_internal:quit` `(reason)`: up to 128 bytes without control characters. The last one before a Bye is the reason in the
  server's log and in `playerDropped`, as `quit: <reason>`. Without a Bye it does nothing.

Anything else in them is counted as broken and dropped. Answers come as Chat events with id 0.

## Warnings (SixM v0.6, protocol 37; `revived_proto::netevent`, `server/src/records.rs`, `crates/sixm-lua-client/src/warning.rs`, docs/sixm/player-records.md)

Three network events (event 31's encoding) that no script can send, register or handle.

- `__sixm_internal:warning` `(id, by, reason)`, server to client: a moderator's warning. The client shows it until the player holds the
  key that confirms it for 3 seconds, from a press that began after the warning was there. The server has one on a player's screen
  at a time and sends it again every 30 seconds until it is confirmed; the same id is the same warning. `by` is empty for the server itself.
- `__sixm_internal:warning_gone` `(id)`, server to client: it was undone and leaves the screen.
- `__sixm_internal:warning_read` `(id)`, client to server: the player confirmed it. The server takes it only from the player it sent that
  id to, 2 or more whole seconds after it first did. A client that is sent one it confirmed already answers again.

## Join cards (SixM, protocol 39; `revived_proto::card`, `server/src/connecting.rs`, docs/sixm/joining.md)
A script's `deferrals.presentCard` while a join waits. Message 23 on the encrypted channel, without a reliable part, so each side asks or
sends again until it has what it needs:

| kind | name | dir | body |
|---|---|---|---|
| 0 | Offer | s→c | card u32 (0 = none), size u32 (≤ 262,144), change u16: counts what was shown before; a lower one than the newest is ignored. Sent on every change and with every answer to a resent proof |
| 1 | Piece | s→c | card u32, index u16, len u16 (1-1000) + JSON. All but the last have 1000 bytes |
| 2 | Got | s→c | card u32, n u16, have u16: the pieces of answer *n* the server has (bit = index) |
| 3 | Get | c→s | card u32, from u16, count u8 (≤ 16): send these pieces. Again after 250 ms |
| 4 | Answer | c→s | card u32, n u16 (from 1), piece u8, pieces u8 (≤ 16), len u16 (1-1000) + JSON |

A player gets 512 KiB of cards a second (128 KiB at once) and may answer twice a second (4 at once). Pieces past that wait until they are asked
for again; answers past that, and to another card than the one shown, are dropped.

## Replicated convars (SixM v0.4, protocol 28; `revived_proto::convar`, `server/src/convar_sync.rs`, docs/sixm/console.md)
- Only convars set with `setr` are sent. Those set with `set`, every `sv_` name and names that hold secrets never leave
  the server, and a client's Convars event is dropped.
- **Parts.** A value of up to 4,096 bytes of UTF-8 without control characters travels as consecutive parts, each naming its
  offset and the value's whole size. Short values are one part, and an event holds as many parts as fit. A part out of
  place drops the value, and the receiver keeps what it had.
- **Join.** A new or restarted session gets every replicated convar before its first ResourceStart, on the same ordered
  lane, so a client script reads them from its first line. All together take at most 32 KiB of names and values.
- **Changes** go to every player in every routing bucket, at most 8 KiB a second after a burst of 16 KiB. A convar that
  changes again before its turn is sent once, with its newest value. Names ignore case.
- **Status answer.** After the player names: count u8 (≤ 24), then per `sets` convar its name (≤ 64) and value (≤ 128), both
  u8 length and UTF-8, at most 512 bytes together. One that doesn't fit, also because the
  answer would pass 1,200 bytes, is left out. An answer that ends at the player names has none.

## PlayerState (53 bytes on foot, 129 in a vehicle, 133 with vehicle colours; +13 with vehicle ext; +4 with aim)
```
flags     u16  bit0 in_vehicle, bit1 paused/menu, bit2 aiming, bit3 firing, bit4 dead,
               bit5 jumping, bit6 ragdoll, bit7 in_interior, bit8 veh_colours (wire only, B102),
               bit9 climbing/vaulting, bit10 crouching (B116; older builds pass them through),
               bit11 aim_dir (wire only, B117), bit12 veh_ext (wire only, protocol 11),
               bit13 in_cover, bit14 drive_by (protocol 24)
pos       f64×3  world metres (x + 32·sx, y + 32·sy, z)
heading   f32    radians, 0 = facing +y (north), counter-clockwise seen from above (+90° = facing -x,
                 west): heading = atan2(-forward.x, forward.y) of the ped's forward row (A66, B95)
vel       f32×3  m/s
move      u8     0 idle, 1 walk, 2 run, 3 sprint, 4 swim, 5 climb, 6 fall
model     u32    ped model hash (joaat), 0 = unknown/default
health    u8, armor u8
weapon    u32    hash, 0 = none
-- if in_vehicle --
veh_model u32, veh_type u8, seat u8 (0 = driver, any other seat = its slot in the car + 1, so the front passenger is 2; 0xff = not known; until 0.0.83 receivers took it as the slot itself, one seat too far)
veh_pos   f64×3, veh_rot f32×4 (quaternion), veh_vel f32×3, veh_angvel f32×3
steer f32, throttle u8, brake u8
-- if in_vehicle and veh_colours (0.0.47+) --
colours   u8×4   the game's paint indices: primary, secondary, pearlescent, wheel. Absent = unknown,
                 the receiver keeps the car's own colours. bit8 without in_vehicle is ignored.
-- if in_vehicle and veh_ext (protocol 11) --
ext       13 bytes  VehicleExt (see "Vehicle classes"). bit12 without in_vehicle is ignored.
-- if aim_dir (0.0.50+), always last --
aim_yaw   u16    where the player aims, same convention as heading, in 2π/65536 steps (0.0055°)
aim_pitch i16    + up, ±32767 = ±90° (clamped)
```
**Aim (B117):** `PlayerState::aim = Some([yaw, pitch])` (radians) replaces A105's stopgap of the camera yaw in
`heading` and the pitch in `armor` while AIMING. Send it whenever the player aims (AIMING, FIRING or DRIVE_BY), `None`
otherwise. `heading` is the body's facing; while aiming on foot the game client sends the aim's yaw there too, since
a body on foot turns to where it aims. Receivers interpolate it (yaw the short way) only between two
samples that both have it.
The `in_vehicle` flag decides whether the vehicle part follows. A whole state is 53 to 150 bytes; the server packs a
tick's movement by encoded size into 980 bytes per datagram (`server/src/snapshot.rs`), which leaves at least 190 for
reliable events: seven drivers with colours and aim as whole states, usually everyone as deltas.

### Movement budget (SixM v0.3, protocol 30; `server/src/snapshot.rs`)
Each player gets at most `movement_rate` (32 KiB a second) of other players' movement. While everyone due fits, everyone due
goes out every tick, as before. Past it the nearest 12 still go out every tick, and at least two of the others: whoever is
most overdue for their distance first (every tick within 50 m, every second within 150 m, every third within 400 m, every
fourth beyond). A receiver draws a player it hears of less often further in the past (up to 500 ms) so they move without
stopping. In a crowd that needs more, shots from over 60 m away are dropped for a player whose reliable queue is full.

### Snapshot deltas (SixM v0.2, protocol 20; `revived_proto::delta`, `revived_net::baseline`)
Integers written as varint take 7 bits per byte, low bits first, with the top bit set on all but the last byte (32 bits
at most). A signed step is zigzag coded first (0, -1, 1, -2 ... as 0, 1, 2, 3 ...).
```
StateDelta (2 bytes when nothing changed)
parts     u16    which of the following are present, bit 0 first. bit 15 must be 0
flags     u16            bit0   PlayerState.flags without bits 8, 11 and 12 (refused if set)
pos       3 steps        bit1   1/1024 m
heading   1 step         bit2   1/8192 rad
vel       3 steps        bit3   1/256 m/s
move      u8             bit4
model     u32            bit5
health    u8, armor u8   bit6
weapon    u32            bit7
aim       u16, i16       bit8   as in PlayerState
veh_pos   3 steps        bit9   1/1024 m
veh_rot   4 steps        bit10  1/16384
veh_vel   3 steps        bit11  1/256 m/s
veh_angvel 3 steps       bit12  1/256 rad/s
controls  1 step, throttle u8, brake u8   bit13  steering in 1/256
ext       13 bytes       bit14  VehicleExt
```
- Steps are added to the baseline's value; everything else replaces it. The sender keeps the state the receiver ends up
  with, so rounding (at most half a step) never adds up.
- **Baseline:** per receiver and player, the newest state sent in a packet the receiver's `ack`/`ackbits` confirmed.
  Losing a Snapshot needs no resend: the next one is measured from the same baseline.
- **Whole state (full resync):** for a player not acknowledged yet on this session, when nothing was acknowledged for
  20 samples of that player (1 s at full rate) or the baseline is more than 255 packets back, when the player got in or
  out of a vehicle or changed vehicle, seat or colours, started or stopped aiming, when a value isn't finite or moved too
  far for a step, and whenever it is no larger.
- **Receiver:** keeps the last 53 states per player, by packet, until the session ends. A packet with a delta whose
  baseline it lacks is treated as lost: nothing in it is used and it is not acknowledged. So the server's baseline
  stops moving and whole states follow within 20 samples.
- A baseline is named by its packet, not by who held the id, so a reused player id needs no reset.

## Ambient sync (B99, the plumbing for A80; off unless the server has `ambient = true`)
Host-authoritative traffic and pedestrians.
```
AmbientEntity (38 bytes; 60 before protocol 30)
key       u16    the host's handle, stable while the entity exists
kind      u8     0 vehicle, 1 ped
model     u32    model hash (low 32 bits)
pos       f32×3  world metres (f64 before protocol 30). NaN if any field of the sender's entity was not finite,
                 so the receiver refuses it
rot       f32×2, i16×2  quaternion: x and y exact, z and w in steps of 1/32767. Peds (A109, 0.0.52+): slots 2 and 3 are the yaw (z, w); slot 0 = scenario type
                 hash, low 24 bits; slot 1 = move blend ratio × 50 (8 bits) | activity flags << 8 (bit0 phone
                 task, bit1 item interaction, bit2 in a conversation, bit3 in a scenario, bit4 down: writhing or ragdoll, not dead) | scenario hash top
                 8 bits << 16; both whole numbers below 2^24 stored as f32 (finite, exact)
vel       i16×3  steps of 1/64 m/s
flags     u8     bit0 driven (vehicle has a driver), bit1 dead/wrecked, bit2 police,
                 bit6 parked (B116/A101: no driver, standing; the receiver matches its own parked car)
```
- **Host choice:** a client with `ambient = true` (revived.toml / `REVIVED_AMBIENT=1`) sends AmbientOffer{on}
  once per join. **Area hosting (A118, 0.0.62):** every player has a *source*: itself (it hosts the area it is
  in) or a host within 100 m (`AREA_JOIN_M`). A follower more than 160 m (`AREA_LEAVE_M`) from its host, or
  whose host left or stopped offering, joins a host within 100 m or hosts its own area; its game keeps the
  copies it had of the old host's NPCs and cars and runs them as its own from then on (walkers get the title's
  wander task, drivers its drive-wander task). Two hosts that come within 100 m of each other become one area:
  the one that travelled more in the last 5-10 s follows the other (the lower id hosts when neither moved 15 m
  more), so a place keeps the NPCs it had. Players who can't host (no offer) follow the nearest host. The
  server sends each player its own source in AmbientHost on every change and on join. Entities, outfits,
  AmbientKill and ambient VehicleStatus stay inside one area (keys are a host's own). Before 0.0.62 there
  was one host for the whole session.
- **Vehicle look (A114, 0.0.63):** for a vehicle entity `rot` is a yaw quaternion, so `rot[0]` and `rot[1]` are
  free: they carry the vehicle's **preset hash** (low and high 16 bits as whole numbers; 0, 0 = unknown). In
  1.0.2.1 a vehicle's variant, paint and fitted parts are one preset, kept at appearance component +0x2E4; the
  receiver applies it to its copy with the title's `_APPLY_VEHICLE_PRESET_BY_HASH` and reads the two slots as 0
  afterwards. A player's own car carries the same hash in `VehicleState.colours` (4 bytes, little-endian; B102's
  field, which had no source until now).
- **Host → server:** the host's client reports its entities near any player at 10 Hz (5 Hz before 0.0.52; at most 96 per report, 48 before,
  nearest first, in messages of up to 24). Reports from anyone else are dropped; non-finite entities too. The server
  orders samples **per entity** by the report's `time` (B118): a report that arrives after a newer one doesn't
  move an entity back, but its other entities still count. After 250 ms without a newer sample any report wins
  (a host that restarted its clock). Messages of one scan share a `time`, so they all count.
- **Server → others:** at 10 Hz (5 Hz before 0.0.52) each other player gets the host's entities within **150 m**
  of their own position, nearest first, at most 96. All of it goes or none: past a player's budget (the size of its movement budget; twice that
  with up to 16 players on the server) the updates come less often. An entity not reported for 1 s is
  dropped from the relay; receivers treat an entity missing from the relays for ~1 s as gone. A host change
  clears everything (keys are per host).
- **Parked cars (B117):** entities with the PARKED flag don't count toward the 96: each player also gets up to 48
  parked cars (nearest first; 24 before 0.0.61), and the server keeps a parked car 5 s after its last
  report, so the host may send its parked list round-robin (e.g. 12 per message, ~1 Hz each) instead of every scan.
- **Outfit asset references (A115, 0.0.64):** an outfit list (AmbientOutfit, and a player's own outfit) may end
  with the pair `[0x52564F31, n]` (n = 1..6), then `[f32 bits of the ped's scale, 0]`, then n references of three
  u32 each, padded with a zero to whole pairs. A reference names the outfit asset the title dressed that ped
  from (its body and base clothes). The items before the marker are cut to make room (64 pairs in all). A
  receiver from 0.0.64 dresses an NPC copy from the first reference alone, the way the title dresses a new ped
  (stream the reference, apply it); c93-57: 22 of 23 copies exact that way, 4 of 52 from the items. A list
  without the extra part is handled as before; a build before 0.0.64 offers the extra pairs to the title's
  add-item command, which knows no such items. The host sends a ped's list again when it changes (read every
  6 s) and holds a list without a reference and under 10 items back for up to 12 s.
- **Ped outfits (B111):** the host sends each reported ped's outfit once as a reliable AmbientOutfit (the game
  captures at most 4 per scan into `game::AMBIENT_OUTFITS_OUT`; the session sends up to 8 per tick). The server
  keeps the newest 256 per key for the current host, relays each to everyone else, and gives a joiner (or a
  restarted session) AmbientHost first, then the outfits of up to 64 peds it still holds. A host change forgets
  them. Receivers get them in `game::AMBIENT_OUTFITS_IN` (key -> items), filled after the game has heard of the
  host, so a host change in the same batch can't wipe them.
- **Client:** relays older than one already passed on are dropped (UDP reorder). The game side goes through
  `GameApi::ambient_host / ambient_report / ambient_apply` (all default to nothing, so a game without A80's
  code ignores ambient sync).
- Test fixture: `revived-bot --ambient-host N` offers and reports N fake cars around itself; every bot logs
  the host and the ambient entities it received. `revived-server --ambient` switches it on.

## Smoothing (revived-net `InterpBuffer`)
Remote players are drawn 100 ms behind the synced server clock, interpolated between the two
snapshots around that time (position and velocity linearly, heading the short way round, vehicle
rotation by normalised lerp; discrete fields from the older one). Past the newest snapshot they
extrapolate along their velocity for up to 250 ms, then freeze. Streamed-out players (protocol 4) are drawn
further back and extrapolate longer: see "Player streaming".

## Player streaming (SixM v0.2, protocol 4; `server/src/scope.rs`, `revived_net::stream`)
Only with `scoped_sync = true`; otherwise no stream event is sent and every player stays streamed in.
- After the Welcome the server sends StreamPolicy with the player's world's `stream_radius` (enter_m),
  `stream_radius + stream_hysteresis` (exit_m) and `distant_interval_ms` (per routing bucket; defaults
  1,000 m, 1,100 m, 200 ms).
- Every player is streamed in for a receiver from its Join (or the Welcome roster). Each tick the server checks
  each pair in three dimensions: a streamed-in player beyond exit_m gets StreamOut, a streamed-out player at
  enter_m or closer gets StreamIn. The event rides in that tick's snapshot packet. Only transitions are sent.
  A receiver without a position (still loading) changes nothing and gets everyone at full rate.
- A streamed-out player is sampled every interval_ms (the first sample at once), or never with 0.
- Leave means the player left the session, whatever its stream state. A Join for a reused id starts streamed
  in. Stream events are urgent (they go ahead of bulk world data) but keep their order with Join and Leave,
  so a receiver's view always ends in the server's state, whatever was lost or reordered.
- Clients release a streamed-out player's body and keep its id, name and map position. They draw it
  `100 + 2 × interval_ms` ms behind the server clock with up to 1 s of extrapolation (`StreamView::tune`),
  so a lost sample is bridged instead of freezing it.

## Encrypted channel (SixM v0.3, protocol 27)
Code: `revived_net::secure` (channels), `revived_net::udp` (when they are used), `revived_proto::auth` (signatures). What
players and hosts see is in [server-identity.md](sixm/server-identity.md).

**Opening one.** The client draws a one-time X25519 key and sends KeyRequest every 500 ms, with a blank Hello beside it:
no name, zero password hash and exe hash, the real version. A server of another protocol can't read the KeyRequest but
answers the Hello with a Refuse. A protocol 27 server ignores the Hello and answers with ServerKey, which is never larger
than the request. Then, with ‖ for joined bytes:

```
channel id   SHA-256("SixM channel v1\0" ‖ PROTO u16 ‖ server key ‖ client one-time key ‖ server one-time key ‖ files address)
signature    Ed25519 by the server key over "SixM server proof v1\0" ‖ channel id
shared       X25519(own one-time secret, the other's one-time key); all zeros is refused
key c→s      SHA-256("SixM channel to server v1\0" ‖ channel id ‖ shared)
key s→c      SHA-256("SixM channel to client v1\0" ‖ channel id ‖ shared)
```

A client that expects another server key stops here. It has sent nothing that says who the player is.

**Sealed datagrams.** Every other packet, in both directions:
```
magic    4    "SXS1"
tag      u32  first 4 bytes of the channel id
counter  u32  per direction, never reused; the top bit marks a packet sealed ahead of time
sealed        ChaCha20-Poly1305 of the packet without its magic and PROTO, + 16 byte tag
```
The 12 bytes in front are authenticated, and the counter is the nonce. A packet grows by 22 bytes, so a datagram is at
most 1222. Each counter is taken once, and none more than about 960 behind the newest. Packets sealed ahead are numbered
and checked apart: the client keeps a Bye ready for the moment the game is closed.

**What stays in the clear.** KeyRequest, ServerKey, server list queries, and a Hello or Refuse of another protocol
version. A client takes a Refuse in the clear only while no server has proved its key, and then shows a text of its own,
not the one in the packet. A server never acts on a Hello
in the clear except to refuse its version. Anything else in the clear is dropped.

**Sessions belong to a channel.** The server remembers the channel of a challenge, a waiting join and a session, next to
its address. A packet from the same address over another channel can't touch them, and someone else who joins from that
address is refused (Refuse 6) while the player there was heard within a second. A restarted game opens a new channel and
joins again ("Joining", 5).

**Limits.** A server answers 200 key requests a second (100 at once), 20 of them for one address (/64 on IPv6). Channels
of players and waiting joins last as long as those do. Others lapse after 10 s, and past 256 that nothing valid came
over, 1024 in use, or 16 of either per address, the oldest goes. A repeated request gets the same answer. A flood from
forged addresses, which one machine can send, can keep new players out while it lasts, but not touch those already in.

**One-time keys** are dropped with the channel, so someone who records traffic and later gets the server's
`sixm-server.key` can't read it.

## Player identity (SixM v0.3, protocol 3)
Identifiers follow FiveM's public documentation of player identifiers (`type:value`, `GetPlayerIdentifiers`, ACE
`identifier.` principals), not its source. Code: `revived_proto::auth` (keys, proofs, identifiers),
`revived_net::identity` (the player's file), `server/src/lib.rs` (`challenge`, `auth_proof`, `admit`).
- **The player's identity** is one random 32-byte seed in `sixm-identity.key` (text: `sixm-identity-v1`, then 64 hex
  digits), in `%APPDATA%\SixM` (next to the DLL without `%APPDATA%`; `SIXM_IDENTITY` names another file, for a second
  game on one PC). Created on first start (owner-only where the OS has modes); a file that can't be read is never
  replaced: that session plays under a temporary identity and says so in `sixm.log`. Losing the file means a new
  identity; copying it moves the identity. Bots use a key fixed by their name, or `--identity FILE`.
- **Per-server keys.** For a server whose scope is `scope` the client signs with the Ed25519 key whose seed is
  SHA-256(`"SixM scoped key v1\0"` ‖ seed ‖ scope). No two servers see the same public key, so servers can't link a
  player by it.
- **Scope.** 32 bytes naming the server: `identity_scope` in the config, else `sixm-server.identity` in the server's
  working folder (created on first start, kept; not a secret). Servers that share a scope (one community, several
  hosts) see the same identifiers. A server built in code without one uses all zeros (tests).
- **Identifier.** `sixm:` + the first 40 hex digits of SHA-256(`"SixM identifier v1\0"` ‖ scope ‖ public key): stable
  for one seed on one scope, different on every other scope. The server also gives each player `ip:<address>`;
  neither is ever sent to other clients. Server API: `Server::identifiers(id)`, `Server::identity_scope()`. They
  become ACE principals `identifier.sixm:...` and `identifier.ip:...` (docs/sixm/permissions.md).
- **Verification** is strict (`verify_strict`; weak keys refused). Every challenge is fresh (OS randomness), bound to
  the address it was sent to, the newest one per address counts, it is used up by any proof (good or bad), and it
  lapses after 10 s (`AUTH_CHALLENGE_TTL_US`). A proof for an address with no challenge out is ignored; one with an
  older nonce gets the current challenge again; a bad or expired one gets Refuse 6. At most 64 challenges are out at
  once (the oldest goes).
- **One identity plays once** per server, across routing buckets: a second join with a key that is playing is refused
  (Refuse 6) unless the player holding it has been silent for 1 s (`TAKEOVER_SILENT_US`), which it then replaces (a
  restarted game, B106, now from any address and under any name).
- **Bound to the server** (protocol 27). The proof covers the channel, whose id holds the key the server proved. A server
  that passes a proof on to another server sends it over another channel, where it doesn't verify (Refuse 6).
- **What a scope still allows.** A scope isn't secret, and the client uses the one it is told. A server that claims
  another's scope learns the public key and identifier a player has there. It can't act as that player with them.
- **Not yet:** third-party identifiers (`license`, `discord`, ...) come later; bans (SixM v0.5) and deferrals (protocol 8) are in.

## Joining (B91, `revived_net::ClientLink` + `revived-server`)
The client opens an encrypted channel first ("Encrypted channel"). Packets before Welcome have `session` 0, `seq`/`ack` 0 and no reliable part.
1. The client sends Hello every 500 ms until answered, with a zero password hash until it has a salt.
2. The server checks, in order: version (major and minor must equal the server's; patch may differ;
   else Refuse 2), build (if the server has `exe_sha256` set, the Hello's must match; else Refuse 1),
   password (below), then (protocol 3) sends an AuthChallenge. The client answers with AuthProof, resent every
   500 ms instead of the Hello until Welcome. With the proof in: identity (Refuse 6, "Player identity"), bans and
   the allowlist (Refuse 6), the game's host (Refuse 1 if `sixm_allowedHosts` doesn't list it, protocol 29), name (case-insensitive, Refuse 5; an empty name becomes `player<id>`). Then, on a server
   with a client mod policy (protocol 19), ModsRequest until the whole ModsReport is in (Refuse 7 for a refused mod, or
   after 30 s). Then (protocol 8) the join waits under a temporary id: server scripts' deferrals (Connecting with their text; Refuse 7 for a
   refusal or after `deferral_timeout`), then the queue (Connecting with the place; Refuse 4 when the server is full
   and `queue_size` is 0 or reached). Every resent proof is answered with the current Connecting; a waiting client
   silent for 5 s, or one that sends Bye (session 0), gives up its place. Room is checked when the join leaves the
   queue, which is ordered by priority (ACE principals, `queue_priority`) and then arrival, across all routing
   buckets. See [docs/sixm/joining.md](sixm/joining.md). A resent Hello (the
   challenge was lost) gets the same challenge; a resent proof after a lost Welcome gets the Welcome again.
3. Password: with none set, any hash is accepted and there is no Challenge. With one set, the first
   Hello gets a Challenge with a fresh salt (a zero-hash Hello gets the same salt again, in case the
   Challenge was lost); a Hello with the right hash (password, salt and channel id, `revived_proto::password_hash`) is let in; any other non-zero hash
   gets Refuse 3.
4. Welcome starts the session: its header carries the session id, and both ends start a fresh
   `Connection` (seq 0, no acks). Player ids are 1..255, lowest free; id 0 is the server (motd chat).
5. A proof from an address already in, with the same key and name: if the server has heard nothing from it since
   Welcome, the Welcome was lost and is sent again on the same session. Otherwise (the client restarted) the server
   starts a **new session id** for the same player id; a joined client that gets a Welcome with a different session
   id starts over with it. Another key at that address is another player: refused (Refuse 6) while the one there was heard within a second (`TAKEOVER_SILENT_US`), else the old one leaves first. Since protocol
   3 a late copy of a Hello alone only gets a challenge, which a joined client ignores.
6. Right after Welcome the server queues, reliably: first a Join for each player already in that the Welcome had no
   room for (protocol 22; the Welcome's `more`), then motd (Chat from id 0, if set), Clock, Weather (if set).
   Everyone else gets Join.

## Server rules
- Every 50 ms (20 Hz) each player gets one or more Snapshots with the newest State of every *other* player
  that has sent one, as deltas or whole states packed by size; `age_ms` is how long ago that State arrived. Older-than-newest States are
  ignored.
- Ping is answered at once with Pong. A player silent for 10 s is dropped with Leave; so is one
  that sends Bye. On shutdown (stdin line `quit`) the server sends Bye reason 1 to everyone.
  Clients send reason 0. A client reports reason 1 as a server shutdown, reason 2 as being removed (a kick or
  ban; the reason arrives as a server chat line in the same packet, see docs/sixm/admin.md), another reason as an
  ended session, and 10 s of silence as a lost server (it writes the reason to its status file).
- **A lost goodbye.** For 15 s after it removes a player (reason 2), the server answers what their old session still sends
  with that Bye again, at most five times a second. A new join over the same address isn't touched.
- **An old self just heard.** A proof whose identity was heard over another connection within the last second is left
  unanswered for up to 2 s after its challenge (the client repeats it). Then the old self is either silent and replaced,
  in whichever routing bucket it was, or still playing and the newcomer is refused. A name in use in another bucket is
  refused at the proof, not at the Hello.
- **Coming back.** After reason 1 or silence the client joins again by itself, as a new join over a new channel and only
  to the same server key. It doesn't after reason 2 or a Refuse (docs/sixm/monitoring.md, "Players come back by themselves").
- Names are unique (case ignored): NameTaken otherwise. **Except (B106, 0.0.48; SixM v0.3):** a join with a joined
  player's key (protocol 2 and older: name and IP), whose old self has been silent for 1 s or more, replaces it
  (Leave for the old id, then a normal join, checked before Full). That's a client restarted after a crash or a
  killed larp (no Bye), which used to be refused until the old player timed out. Another key under a silent
  player's name is refused (NameTaken) until that player is gone.
- Chat is relayed to everyone but the sender, with `id` set by the server to the sender's id.
- **Not relayed in v0:** EnterVehicle, ExitVehicle, Shot, Hit sent by a client (the events carry
  no sender id; vehicle state is in PlayerState anyway). They're counted and dropped. Relaying them
  needs a sender id: a wire change for M2/M3.
- The server owns the clock: Clock goes to everyone every 30 s; the game clock starts at
  `clock_start` and advances one minute per `seconds_per_minute` real seconds. Weather goes to
  joiners when set (no weather changes yet).
- Outfit (A77) is relayed to everyone else with the sender's id. Up to 515 bytes: it rides on packets with room
  for it, so with big in-vehicle snapshots it can wait for a Pong or a short batch. The server keeps each player's
  newest Outfit and queues them all on a new or restarted session right after Welcome (B102), so a late joiner
  doesn't wait for the 10 s resend; a player's outfit goes when they leave.
- **Shots and hits (B98, shooter-authoritative v1, `server/src/combat.rs`):** Shot goes to every other player within
  400 m of its origin (or with no state yet); dropped if non-finite, a zero direction, more than 50 m from the
  shooter's last position, or over 20/s (burst 30). Hit goes to its target only; dropped for a self-hit, an unknown
  target, shooter and target more than 1000 m apart, or over 20/s (burst 30); damage above 250 is cut to 250.
  Both carry the shooter's id. The target's client applies the damage to its own player (A79). **Protocol 7:** the
  server applies it instead; see "Weapons and damage".
- **PvP rule and passive mode (B129, ROADMAP P3.2, `server/src/pvp.rs`; no wire change):** server `pvp` = `off`
  (no player hurts another), `opt-in` (players join passive), `on` (default, as before; players join active) or
  `teams` (as `on`, and teammates can't hurt each other). A Hit is also dropped unless both players are PvP-active.
  Players switch with chat commands, which the server takes out of the chat and answers with a Chat from id 0
  (others get one line when someone's state changes): `/passive` (refused for 120 s after the player delivered a
  hit: the server sees hits, not deaths), `/pvp` or `/passive off` (active after a 30 s countdown, passive until
  then; the client should keep the weapon away), `/team N` (1-8, 0 = none; `teams` only), `/pvp status`. Other
  chat starting with `/` is relayed as before. State is kept by name, so a quick rejoin keeps an unfinished lock.
- The client gives up on a server silent for 10 s.
- **Client, snapshots (B97):** batches of one tick can arrive out of order. The client keeps each entry that is
  newer (`server_time_us`) than the last one it passed on for that player, from any packet; per player, times only
  go forward.
- Config file `revived-server.toml` (flat `key = value`): `port` (7777), `bind` ("0.0.0.0"),
  `password` (""), `max_players` (16, valid range 1–128 since protocol 30), `movement_rate` (32 KiB/s a player, 8–1024; protocol 30), `download_rate` (256 KiB/s a player, 16–2048; protocol 23), `motd`, `exe_sha256` (""),
  `clock_start` (720), `seconds_per_minute` (2.0), `weather` (0 = none), `ambient` (false), `pvp` ("on"; also
  `--pvp RULE`, B129), `identity_scope` (64 hex digits, "" = `sixm-server.identity`; SixM v0.3), `record` ("" = off;
  B107: a folder; each run writes `session-<unix time>/<nn>-<name>.path`, one path file per player stint at
  10 Hz, replayed with `bot/replay/replay.py`; also `--record DIR`). Example:
  `server/revived-server.example.toml`.
