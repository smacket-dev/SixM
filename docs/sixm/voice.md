# Proximity voice and channels (SixM v0.3, protocol 9)

SixM carries players' voices itself: no Mumble server, no outside service. Behaviour follows FiveM's public
[voice documentation](https://docs.fivem.net/docs/scripting-manual/voice/) and native reference, not its source.
The wire format is in [protocol.md](../protocol.md#voice-sixm-v03-protocol-9-serversrcvoicers-cratessixm-voice-docssixmvoicemd).

## How it works

- **Capture and playback** (`crates/sixm-voice`): 48 kHz mono, 20 ms Opus frames ([opus-rs](https://crates.io/crates/opus-rs),
  BSD-3-Clause, a pure Rust port of libopus, so no C toolchain is needed), devices through
  [cpal](https://crates.io/crates/cpal) (Apache-2.0, WASAPI on Windows). Each speaker has a jitter buffer
  (starts at 3 frames, at most 10, up to 5 concealed losses). Received voices are mixed with a soft limiter.
- **Push-to-talk or voice activity.** Push-to-talk is the default (key N). Voice activity uses a level gate with 200 ms hang.
- **Distance falloff.** Proximity voices play at full volume within 15% of the speaker's range, then fall quadratically to
  silence at the range (`MumbleSetAudioOutputDistance` overrides the range on the listener's side).
- **Per-player mute and volume** on the player's page of the SixM menu (F8), plus `MumbleSetVolumeOverride` for scripts.
- **The server decides who hears what**, only inside the speaker's routing bucket (see the protocol section). Clients
  can't address players in another bucket, can't join legacy channels unless the server allows it, and a muted player is
  heard by nobody.
- **Stale audio is drained** on disconnect, bucket change, channel change and server mute: the server sends VoiceEnd and
  clients drop queued and late frames from before the change.

## Server config

```toml
voice = true                  # relay voice at all
voice_proximity = true        # players hear each other by distance (false: only targets and channels)
voice_client_channels = false # clients may pick and listen to legacy channels themselves (FiveM's sv_mumble)
```

## Scripting

Server (Lua and JS): `CreateVoiceChannel(mode, maxDistance)` (0 non-spatial, 1 spatial, 2 custom, 3 temporary; returns
65535 when all 1024 are in use), `DeleteVoiceChannel`, `AddPlayerToVoiceChannel` (re-adding resets mute and deaf),
`RemovePlayerFromVoiceChannel`, `SetPlayerMutedInVoiceChannel`, `SetPlayerDeafInVoiceChannel`, `MumbleSetPlayerMuted`,
`MumbleIsPlayerMuted`. Players leave every channel on disconnect. `MumbleCreateChannel` is accepted and does nothing
(channels need no creation).

Client (Lua and JS): the `Mumble*` voice target family (`MumbleSetVoiceTarget`, `MumbleAddVoiceTargetPlayer(ByServerId)`,
`MumbleAddVoiceTargetChannel`, the clear and remove forms), `MumbleSetVoiceChannel`, `MumbleClearVoiceChannel`,
`MumbleAddVoiceChannelListen`, `MumbleSetTalkerProximity`, `MumbleSetAudioInputDistance`, `MumbleSetAudioOutputDistance`,
`MumbleSetVolumeOverride(ByServerId)`, `MumbleIsPlayerTalking`, `NetworkIsPlayerTalking`, `MumbleIsConnected`,
`MumbleSetActive`, `NetworkSetVoiceActive`, `NetworkSetTalkerProximity`, `NetworkSetVoiceChannel` and their getters.
`MumbleGetVoiceChannelFromServerId` only knows the player's own channel (others give -1).
`MumbleSetAudioInputIntent`, `MumbleSetServerAddress` and `MumbleSetSubmixForServerId` are accepted and do nothing.
Typings are in `crates/sixm-js/types`.

## Player settings

The SixM menu has Settings > Voice chat (on/off, push-to-talk or voice activity, key, microphone, speakers, volume,
microphone gain). Settings are kept in `%APPDATA%\SixM\voice.txt` (`enabled`, `mode` push/voice, `key`, `input`,
`output`, `volume`, `mic`, `vad`). `SIXM_VOICE=0` turns voice off for that game (useful for a second game on one PC,
which would otherwise share the microphone). If the audio devices can't be opened the client logs why and tries again
every 10 s.

## Testing on one PC

`cargo test -p revived-server --test session voice` covers the recipient matrix, buckets, draining, channels, mute,
rate limits, protocol refusal and scripts. With bots:

```sh
revived-bot --name Talker --voice-tone 440 --voice-range 60   # sends a tone as voice
revived-bot --name Near                                         # logs "voice: heard frames ..." every 2 s
```

In game, start one game against a local server with a `--voice-tone` bot standing next to the spawn: the tone should
be heard, fade with distance and stop beyond the range. Hold the push-to-talk key and a `--voice-listen on` bot logs
the frames it hears.

Still to check in game: audio quality and latency through WASAPI, the device pickers, the push-to-talk key while the
game has focus, falloff by ear, and mute/volume from the player page.
