# Second game session of 2026-12-27: the weapon, weather and seating fixes

LarpMoreBetter 0.8.1 with game 1.0.2.1 ran a test build of commit 4f3f8b4 (main a87d4b4 plus changed headings, protocol 35) on one
PC: client, server and launcher, server on loopback, no other players. The game was driven through screen control. "Seen" means
on the screen, "log" means the client's or server's log. It repeats what failed in the
[session before](2026-12-27-lmb-sixm7.md).

| Check | Result |
| --- | --- |
| The game's weapon list after joining | Passed, log. 131 weapons with their hashes. |
| `GiveWeaponToPed` with 60 rounds, `SetPedAmmo` to 12 | Passed, seen and log. The gun and its ammo show in the game's HUD, and 12 rounds were left after the change. Two pistols share one ammo pool. |
| `RemoveWeaponFromPed` | **Failed**, log. The gun stayed. The game command SixM used does something else. |
| Weather set by a script (`RAIN`) | Passed, seen and log. It rained on wet roads for more than 6 minutes over 8 readings, and through a race. |
| Typing in chat with T, `/commands` | Passed, seen and log. The box opened, and text and commands reached the server. |
| Chat lines while playing | **Missing**, seen. They showed only on the F8 menu's PvP page. |
| `TaskWarpPedIntoVehicle`, `TaskLeaveVehicle` | Passed, seen and log |
| `SetEntityHeading` on the player | Passed, seen. The log had 90° right after, and 116° five seconds later, when the view may have been turned. |
| `SetEntityCoords` on the player | Passed, seen, with the car they sit in |
| Reading the player's clothes (`/outfit`) | Passed, log. 47 items. |
| Street race: `/race`, lobby, panel, clock, start, reset, `/race leave` | Passed, seen. The route's start is on a porch beside the road, and no checkpoint was driven through. |
| Driving a car SixM made | **Failed**, seen and log. A server's car fell to the ground, but one that was moved while it rested kept hanging in the air at its old tilt. A car from the F8 spawner hung about 1.2 m up. |

Part of the driving test was spoiled by keys of LarpMoreBetter itself. **F5**, the race's reset key then, also switches its "force
on-foot mode", and **Backspace** opens the menu of its frame generation add-on, which takes the keyboard. Both were off again for
the last cars. The race now resets with Home.

What failed is changed in code since. Those changes haven't run in the game yet.
