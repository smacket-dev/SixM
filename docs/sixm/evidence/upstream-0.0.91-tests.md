# ReVIvedMP 0.0.91 multi-player tests

The checklist SixM inherited from ReVIvedMP 0.0.91, kept as history. The "machine results" are that project's, not
SixM's. SixM's own checklist is [TESTS.md](../../../tools/sixm/kit/TESTS.md).

Host = the player running the server (and the world host: joins first). Joiners = everyone else. Everybody starts
from a free-roam save past the prologue (the host's Chapter 3 save works). Meet up first: F8 -> Players -> pick a
player -> Enter -> Teleport to them.

## TM. The new F8 menu (new in 0.0.91, do these first)
Keys: arrows move, Enter selects, Backspace goes back, Left/Right change, F searches, Shift+Enter favourites or
saves a spot. (While you type a search the game also sees the letters: your character may walk. Known, A144.)
1. F8: does the menu show on the left in your launcher theme? Settings: try Theme, Selected row, Menu side and
   Menu size. Anything hard to read, cut off or overlapping?
2. Self: God mode, Never wanted, Heal, **Armor**, **Run speed** (Left/Right) and **Infinite stamina**. Do armor,
   faster running and endless sprinting work?
3. Vehicles: Left/Right through the categories, F and type part of a name, Enter to spawn. Shift+Enter on a car:
   does it show under Favourites with a star?
4. Teleport: Places with a search, Shift+Enter somewhere to save a spot and go back to it from My saved spots,
   **Back to the last spot**, **Coordinates** (type `X, Y, Z`, Enter).
5. Players -> a player: Teleport to them, Get into their car (when they drive), **Set a waypoint to them**.
6. Settings -> Controls and hotkeys: give God mode a key (Enter, then F2), close the menu, press F2.
7. Anything in your menu design that you expected and didn't find? (Locked rows say what they wait on.)

## TR. Store robbery (0.0.90-0.0.91)
1. Host and joiner in a store. The **joiner** aims at the clerk: does the joiner's clerk raise her hands and offer
   the CASH prompt? What does the **host** see (the clerk there, in the same place, doing the same)?
2. Did either game close during or after the robbery?

## TF. Fixes in 0.0.83-0.0.85 (do these first)
1. One player sits in a car, another gets in as a passenger (walk up and press the enter key, or F8 trainer
   "into car"). Did anyone's game close? Are both in the same seats on both screens?
2. PvP on: aim at the other player. Is your gun raised (not lowered)? Do your shots hurt them on their screen?
3. When you're shot, or shoot someone: does anyone fall over (ragdoll) on only one screen?
4. Both players sit still in cars next to each other. Does either car spin its wheels, smoke or wiggle on the
   other screen?

## TL. Launcher 3.0 (new in 0.0.82, a few minutes before you play)
1. Open `ReVIved-Launcher.exe`. The host starts the server from **Host**. Do the others see it under **Servers**
   (with its name, players and ping) once they've joined it once, or right away when on the same home network?
2. Pick it, look at Quick stats (who's on, ping), press **JOIN**. Did the game start and join?
3. **Settings > Themes**: try a few. Anything hard to read?
4. **Info > Check for updates** (or Settings > Updates > Check now): what does it say for Mod and Launcher?
   Don't press Install unless a newer version is listed; if it is, press it and write down what happened.

## T0. Trainer and PvP (new in 0.0.79, do these first)
1. F8 -> Self: switch **god mode** on, jump off something high. Switch it off again. Did it work both ways?
2. Self -> **Never wanted** on, then punch a police officer. Do you get stars? Switch it off.
3. Mark a waypoint on the map, F8 -> Self -> **Teleport to waypoint**. Try it once on foot and once in a car.
4. Vehicles: F6 through the categories. Are the **names and categories right**? Spawn a car, a motorcycle and a
   boat (near water). Do you land in the driver's seat? Do the others see your spawned vehicle?
5. Model: pick another person, then **My own character**. Do the others see your new look, then your own again?
6. Players: while one player drives, another presses **F6** on that player: are you put in a seat of their car,
   on both screens?
7. PvP (server rule "on", the default): shoot at another player. Does their health go down **on their screen**?
   Then one of you goes **passive** (F8 -> PvP -> F11): do shots stop hurting both ways? Leave passive: after 30 s
   PvP is back on. Write down what the PvP page said at each step.
8. Trunk (new in 0.0.81): one player gets out of their car and opens the trunk. Do the others see it open?
9. Teleport around with the trainer near each other: does anyone see the same pedestrians twice (0.0.80 fix)?

## T1. Characters (repeat)
Everyone sees everyone else's own character and clothes, one body and one name tag each.

## T2. Guns (new)
1. One player draws a pistol, then a rifle, then a shotgun. Others: is it the **right gun** each time?
2. Aim at a wall, then up at the sky, then at the ground. Others: does the body **point the gun the same way**?
3. Fire 5 shots at one spot on a wall. Others: do the bullet marks land **on that spot**?
4. Known: the body does not play the firing animation yet.

## T3. Cars and players near them (changed, please look closely)
1. Player A parks a car and stays in it. Player B walks around it, bumps into it, climbs on the roof.
   Is B **pushed or thrown** at any point? Does A's car twitch?
2. B presses enter at A's **driver door** while A sits there. Expected: B is not allowed to pull A out; B goes
   to a free seat or nothing happens. What happened?
3. A gets out; B gets in and drives A's car away. What does A see?
4. A drives past B at speed. Does the car pass smoothly?

## T4. World sync (new; only when the host switched it on)
1. Stand together at a street. Pick one pedestrian and one moving car: does **everyone see the same one**
   (same model, same clothes, same place)? Count how many pedestrians each of you sees in front of you.
2. Find pedestrians **standing in a group, on a phone, sitting or leaning**. Do they do the same on every screen?
3. A **joiner** shoots a pedestrian. Does it die on the host's screen and on a third player's screen?
   Then the **host** shoots one. Does it die for the joiners?
4. Everyone drives to a busy road and stays 5 minutes. Any freeze, any player's game closing?
5. Time of day and weather: compare the in-game clocks and the sky. When the weather changes for the host,
   does it change for everyone within about 10 seconds?

## T4b. Splitting up and meeting again (new)
The world now has one host **per place**, not one for the whole session. Players who are together (within
about 100 m) see one player's traffic and pedestrians; a player who ends up more than about 160 m from that
player keeps the pedestrians and cars around him and runs them on his own PC from then on.
1. Stand together at a busy street. One player (A) notes 3 pedestrians and 2 parked cars near player B, then
   drives 300 m away. B: do the **same pedestrians and cars stay**, and do they keep walking and driving?
2. A comes back. Expected: A now sees **B's** pedestrians and cars (the ones that stayed). Do A's and B's
   screens match again after about 10 seconds?
3. Two players start in different parts of the map. Does each have a normal, full street? Then meet.
4. Cars: open a car door and leave it open, burst a tyre, break a window. Does the other player see it?
   Cars should **not** look wrecked on one screen and fine on the other (that was a bug in a test build).

## T4c. Cars' looks, police and guns (new in 0.0.63)
1. Stand together and compare 5 cars near you (parked and driving): **same model, same colour, same wheels and
   body parts** on every screen? (Each car's fitted parts are now sent from the player who hosts the area.)
2. One player drives a customised or unusual-looking car past the others. Does it look the same to them?
3. Count the pedestrians in front of you again (T4.1). Up to 60 are shown now instead of 40, and pedestrians
   are no longer lost when they share a number with a car.
4. A **joiner** points a gun at a pedestrian on the street. Does the pedestrian run, on every screen?
5. Police: one player gets a wanted level (the host first, then a joiner). What do the others see: police
   cars arriving, officers on foot, guns drawn, shooting? Do the officers go for the wanted **joiner**?
   See T4d for what changed in 0.0.64.

## T4d. Pedestrians' clothes, police fire (new in 0.0.64)
1. **Clothes.** Stand together and compare 10 pedestrians near you: same clothes, same hair, same body on
   every screen? In 0.0.63 a joiner saw pedestrians with clothes missing, with accessories and no body, or
   as a bare low-detail figure. Now each copy is dressed from the same outfit the game gave the original.
   Machine result: 36 of 36 compared pedestrians identical (every item). Report any bare or half-dressed one
   with a screenshot of both screens.
2. A pedestrian near a **joiner** but far from the player who hosts the area can change clothes once when the
   host comes closer (it wears an outfit of its kind until the host's game has dressed the original). Note
   how often you see that.
3. **Police.** One player gets a wanted level and fights the police (the player with the wanted level hosts
   the area while it lasts). The others: are the officers armed, aiming, and **do they fire** (flash, sound,
   bullets)? In 0.0.63 no officer's shot ever reached the other players. Machine result: 109 shots by the
   officers on the wanted player's screen, 109 played on the other screen; whether the officers' firing
   animation shows could not be judged from still pictures: say what you see.
4. A player who only **watches** the fight: do you get a wanted level yourself? You should not (in 0.0.63
   you got 2-3 stars and were arrested). Known limit: while the player you follow is wanted you cannot
   become wanted yourself.
5. The joiner gets the wanted level instead: do the police come for the joiner now?

## T4e. Area hand-over and the top bar (new in 0.0.65)
1. Look at the top bar: the last part says "Your area" (green disc) or "<name>'s area" (blue ring). Does it
   match on every PC (exactly one player per area has "Your area")?
2. Stand together. A **joiner** gets a wanted level: the joiner's bar must switch to "Your area" and the
   others' to "<joiner>'s area". Watch the pedestrians around you at that moment: do any vanish, pop, jump
   or change clothes? Machine result: 54 of 60 stayed or were replaced on their spot by an identical copy.
3. The wanted level ends, or that player drives away: the same again in the other direction.

## T4f. A joiner shoots pedestrians (new in 0.0.68)
1. The joiner shoots a pedestrian once in the body, the host watches that pedestrian: does it flinch, bleed,
   run or fall on the host's screen within half a second? (0.0.65: nothing happened there unless it died.)
2. Shoot one until it dies: about the same number of shots on both screens?
3. Do it with a pedestrian that is moving, and with one 30 m away.
4. Two joiners close together shoot different pedestrians: note if a pedestrian turns on the wrong player
   (the host is not told who fired and takes the nearest armed player).
Machine result: 4 of 4 and 6 of 6 reported hits were fired into the original; where its health could be
read it dropped (or it died) in 5 of 6 cases.

## T4g. Clothes on players, smash-and-grab (new in 0.0.69)
1. One player puts a mask on, pulls it up and down, takes it off; then a hat, glasses, body armor. The other
   watches: does each change show within about a second, without the character going bare in between?
   Machine result: mask on 1.7 s, off 0.6 s, body armor 0.8 s (by the game's item lists, not yet by eye).
2. In a jewellery store one player smashes a display case and takes what is in it. The other: is that case
   smashed and empty on your screen too, and can you still take from it? Machine result: 8 of 8 cases got
   the same "broken" and "emptied" state on the second game; whether the glass looks smashed and the jewels
   are gone has not been looked at by eye.
3. Not expected to work yet: the stash bag on the other player's back or on the floor after a death, the
   till, crouching, cover and peeking, the gun held behind the back, the grab and melee animations.

## T4h. Guns put away, people who stay down (new in 0.0.72)
1. Draw a pistol, put it away, draw it, aim, put it away. The other: is the gun gone from your character's
   hand each time, within about a second? Machine result: 3 of 3, 0.4 to 1.0 s.
2. The host shoots a guard or pedestrian down without killing, then kills one. The other: does the first
   stay on the ground, and is the second dead (not lying there and getting up 20 s later)? Machine result:
   wounded one stayed down 27 s (until it was removed); 5 of 5 killed ones dead on the second game.
3. One player smashes and empties a case while the other is still outside and far away; the other walks in:
   smashed and empty? Machine result: 3 of 3, a few seconds after the cases loaded.
4. Things to do once each, pressing F4 first (they are recorded, not fixed yet): crouch; take cover; peek;
   hold the gun behind the back; a melee hit; grab from a case; open the till and take bills; get the stash
   bag, die with it, come back and pick it up.

## T4i. Hold-ups, the bag, glass (new in 0.0.73)
1. One player points a gun at the guard and at a clerk in a jewellery store until they give in. The others:
   is the guard on his knees and the clerk giving in (or cowering) on your screen too, and do they stop when
   the gun is put away? Machine result: 3 of 3 copies followed (2 with the same pose task, 1 cowering).
2. One player takes something so the stash bag appears on them. The others: bag on the back and strap across
   the chest, the player otherwise dressed as before? Seen in one screenshot of the second game.
3. One player smashes a wall display and empties it; then a counter case. The others: is the wall display's
   glass broken? Can anything be taken twice (it should not)? Known: the counter case's glass top stays whole
   and the jewels of a wall display still lie there on the other screens.
4. Known and not fixed, say if it gets in the way: two clerks in one spot on a joiner's screen for up to half
   a minute; staff telling a player off behind the counter only on that player's screen.

## T5. Jumping and climbing (new)
Jump, climb a wall, stand on a car. Others: does the body go up and stay up (not sink into the car)?

## T6. Death, leave and rejoin (repeat)
1. One player dies: the body stays down, then one new body on respawn; nobody else is slowed down.
2. A joiner closes larp and rejoins with the same name: exactly one body, one tag.
3. The **host** (world host) leaves and rejoins: traffic and pedestrians switch to another player's and back.

## Report format (one per test)
```
Test: T3.2
PC: host | joiner      Name: <player name>
Result: pass | fail | partly
What I saw: <one or two sentences>
Time: <clock time>
F9 snapshot taken: yes | no
```
After the session, or after a crash (start the game again first if you want to keep playing): everyone
double-clicks `Send-Logs.cmd` and sends the ZIP it puts on the Desktop; the host's ZIP also holds the server logs. Screenshots are fine in Discord, but never commit screenshots, logs or game files to the repo.
