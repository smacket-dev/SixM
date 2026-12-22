# Synced sounds

SixM v0.2, wire protocol 15. Client scripts play game sounds with FiveM's natives, and a coordinate or entity sound
played with `isNetwork` set is heard by every nearby player of the same routing bucket. Behaviour follows FiveM's
public native reference (`PLAY_SOUND_FROM_COORD`, `PLAY_SOUND_FROM_ENTITY`, `PLAY_SOUND_FRONTEND`, `GET_SOUND_ID`,
`RELEASE_SOUND_ID`, `STOP_SOUND`, `HAS_SOUND_FINISHED`, `SET_VARIABLE_ON_SOUND`), not its source. Wire details are
in [protocol.md](../protocol.md) ("Sounds").

## Natives (client Lua and JavaScript)

| Native | What it does |
| --- | --- |
| `GetSoundId()` | A free id, 1 to 65535, or -1 when all 100 are taken |
| `ReleaseSoundId(id)` | Stops the sound if it plays and frees the id |
| `PlaySoundFrontend(id, name, set, p3)`, `PlaySound(id, name, set, ...)` | An interface sound, never networked |
| `PlaySoundFromCoord(id, name, x, y, z, set, isNetwork, range, p8)` | A sound at a place (`x` may be a `vector3`) |
| `PlaySoundFromEntity(id, name, entity, set, isNetwork, p5)` | A sound on an entity; it moves with it |
| `StopSound(id)` | Stops it, here and for everyone who hears it |
| `HasSoundFinished(id)` | True once it ended, was stopped, or never played |
| `SetVariableOnSound(id, variable, value)` | A sound variable (a siren's pitch), here only |

- **Ids.** `-1` plays a sound nobody holds; its id is freed when it ends. Playing again under an id stops what
  played there first. A name or set is at most 64 bytes; a set of `0` or `nil` is no set.
- **Range.** `range` is in metres: 0 means 60 m, the most is 500 m. `PlaySoundFromEntity` has no range argument
  and uses 60 m.
- **Cleanup.** When a resource stops, its sounds stop (for other players too) and its ids are freed.

## Who hears a networked sound

- The client plays it and sends `SoundPlay`. The server keeps it while it plays and, ten times a second, tells
  the players **of the same routing bucket** within its range to play it, so someone who walks up to a long alarm
  hears it then. A hearer who walks out of range (past 110% of it plus 5 m, so the edge doesn't flap) is told to
  stop. The sender's own game plays it; the server never sends it back.
- **On the player's ped** (`PlaySoundFromEntity(id, ..., PlayerPedId(), ...)`) it follows that player. On a
  network entity it follows the entity and ends when the entity is deleted. Other entities are sent as their place
  at the time, since client scripts don't have network ids for entities yet.
- **It ends for everyone** when the script stops or releases it, when it finishes, when its resource stops, when
  its player leaves the server or moves to another routing bucket, and when the player on whose ped it plays leaves.
  A player moved to another bucket also stops hearing the old bucket's sounds.
- **Limits.** 10 networked sounds a second per player (burst 30); at most 32 playing per player (one more stops the
  oldest); a sound placed more than 1 km from its sender is refused, as is one on a player who isn't in the bucket.
  `Server::sound_stats()` counts sounds played, ended, starts and stops sent, rate drops, refusals and evictions.

## In this game build

No GTA VI audio native is named for build 1.0.2.1 yet (`tools/shvi/shvi_native_names.json` has none), so the
Windows game host turns the `sounds` group off: the natives log once per resource that they do nothing here, and
sounds from other players aren't heard. Networked sounds are still sent and relayed, so the whole path works as
soon as the host can play them. When the host can't tell whether a sound finished, a `-1` sound counts as over
after 10 s; a held id plays on for others until the script stops or releases it.

## Tests

- [Session tests](../../server/tests/session/sounds.rs): range, the default range, walking in and out of range,
  sounds on a player and on a network entity, bucket isolation and moves, leave, replacement, eviction, refusals
  and the rate limit, all over the encoded wire.
- [Client tests](../../crates/sixm-lua-client/tests/sound.rs) on the mock game: ids, every play native, the network
  flag, sounds finishing, other players' sounds, resource cleanup and a game that can't play sounds.

## Not verified in game

To check once audio natives are mapped: that sounds play at the right place and follow a ped, the default range
by ear, that a looping sound stops for the other game on stop, leave and bucket change.
