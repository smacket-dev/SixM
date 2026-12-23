# Example pickups

Five pickups the server holds: a pistol, ammo, health, armour and a money case that only a script rewards.
Original SixM code. See [the guide](../../docs/sixm/pickups.md).

- `/pickups [prop]` puts them in a row four metres north of you, or takes them away. `prop` is the name of a prop of
  the game to show. Without one they are collected all the same, but nothing shows.
- From the server console: `pickups <x> <y> <z> [prop]`.
- [server.lua](server.lua) shows the two events: `sixm:pickupCollecting`, which a script can cancel, and
  `sixm:pickupCollected`.

Start it with `ensure pickup-example`. `/pickups` needs the ACE `command.pickups`.
