# Example radio and phone

Voices that sound like a radio or a phone, with [audio submixes](../../docs/sixm/voice.md#voice-effects).
Original SixM code.

- `/radio 5` puts you on frequency 5, `/radio` turns it off. **B** switches between talking on the radio and to who is
  near. Hold your push-to-talk key to talk, as always.
- `/call <server ID>`, then `/answer` or `/hangup` on the other side. You hear the phone at your right ear.
- While you talk on the radio or the phone, players near you don't hear you. In a call, **B** still switches to the radio.

[server.lua](server.lua) keeps who is on which frequency or call, [client.lua](client.lua) sets the voice targets and
the submixes. Start it with `ensure radio-example`. Not verified in game.
