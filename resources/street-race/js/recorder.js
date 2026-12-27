// /racerecord makes a route by driving it. Restricted: it needs the ACE command.racerecord.
//   /racerecord start my-route 2      a new route with 2 laps, whose join marker is where you stand
//   /racerecord grid                  a grid place here, facing the way you face
//   /racerecord point 15              a checkpoint here with a radius of 15 m
//   /racerecord undo                  takes the last checkpoint back
//   /racerecord save                  writes routes/my-route.json and makes it playable

const drafts = new Map(); // player -> route
const round = (v) => Math.round(v * 100) / 100;

RegisterCommand('racerecord', (src, args) => {
    if (src === 0) {
        console.log('racerecord works in the game, from the chat');
        return;
    }
    const say = (text) => emitNet('race:text', src, text);
    const [what, value, laps] = args;
    const ped = GetPlayerPed(src);
    const p = GetEntityCoords(ped);
    const here = { x: round(p.x), y: round(p.y), z: round(p.z) };
    if (what === 'start') {
        const car = GetVehiclePedIsIn(ped, false);
        const model = car !== 0 ? GetEntityModel(car) : [...Routes.values()][0]?.vehicle ?? 0xbc7992d1;
        drafts.set(src, {
            id: value, label: value, laps: Number.isInteger(Number(laps)) && laps ? Number(laps) : 1,
            vehicle: `0x${(model >>> 0).toString(16).toUpperCase()}`, start: here, grid: [], checkpoints: [],
        });
        say(`Recording ${value}. Next: /racerecord grid for each car, then /racerecord point along the way.`);
        return;
    }
    const d = drafts.get(src);
    if (!d) {
        say('First: /racerecord start <name> [laps]');
    } else if (what === 'grid') {
        d.grid.push({ ...here, heading: round(GetEntityHeading(ped)) });
        say(`Grid place ${d.grid.length}`);
    } else if (what === 'point') {
        d.checkpoints.push({ ...here, radius: Number(value) || 12 });
        say(`Checkpoint ${d.checkpoints.length}`);
    } else if (what === 'undo') {
        d.checkpoints.pop();
        say(`${d.checkpoints.length} checkpoints left`);
    } else if (what === 'save') {
        const owner = GetCurrentResourceName();
        try {
            checkRoute(d);
        } catch (e) {
            say(`Not saved: ${e.message}`);
            return;
        }
        if (Routes.has(d.id) && Routes.get(d.id).owner !== owner) {
            say('Not saved: another resource has a route of that name');
            return;
        }
        const file = `routes/${d.id}.json`;
        if (!SaveResourceFile(owner, file, JSON.stringify(d), -1)) {
            say('Not saved: the server log says why');
            return;
        }
        addRoute(d, owner);
        drafts.delete(src);
        emit('race:routesChanged');
        say(`Saved. It works now. To keep it after a restart, add this line to fxmanifest.lua: race_route '${file}'`);
    } else {
        say('/racerecord start <name> [laps], grid, point [radius], undo, save');
    }
}, true);

on('playerDropped', () => { drafts.delete(Number(source)); });
