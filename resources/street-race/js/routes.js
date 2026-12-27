// Reads and checks race routes (JSON files named with `race_route` in a manifest). Fields: docs/sixm/race.md.

const Routes = new Map(); // id -> route, in the order they came

const finite = (v) => typeof v === 'number' && Math.abs(v) <= 100000;
const spot = (v) => (v && finite(v.x) && finite(v.y) && finite(v.z) ? { x: v.x, y: v.y, z: v.z } : null);
const whole = (v, normal, low, high) => {
    if (v == null) return normal;
    return Number.isInteger(v) && v >= low && v <= high ? v : null;
};
const flat = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);
const isList = (v, most) => Array.isArray(v) && v.length >= 1 && v.length <= most;

// A checked copy of a route. Throws what is wrong with it.
function checkRoute(raw) {
    const need = (ok, why) => { if (!ok) throw new Error(why); };
    need(raw && typeof raw === 'object' && !Array.isArray(raw), 'a route must be an object');
    need(typeof raw.id === 'string' && /^[A-Za-z0-9_-]{1,32}$/.test(raw.id) && !['leave', 'reset', 'help'].includes(raw.id),
        'id must be 1 to 32 letters, digits, _ or -, and not leave, reset or help');
    const r = {
        id: raw.id,
        label: [...String(raw.label ?? raw.id)].slice(0, 64).join('').replace(/\p{Surrogate}/gu, '\uFFFD'),
        laps: whole(raw.laps, 1, 1, 50),
        lobbySeconds: whole(raw.lobbySeconds, 30, 0, 600),
        minPlayers: whole(raw.minPlayers, 1, 1, 32),
        finishSeconds: whole(raw.finishSeconds, 60, 5, 600),
        maxMinutes: whole(raw.maxMinutes, 15, 1, 120),
        vehicle: ['number', 'string'].includes(typeof raw.vehicle) ? Number(raw.vehicle) : NaN,
    };
    need(r.laps !== null, 'laps must be 1 to 50');
    need(r.lobbySeconds !== null && r.minPlayers !== null && r.finishSeconds !== null && r.maxMinutes !== null,
        'lobbySeconds must be 0 to 600, minPlayers 1 to 32, finishSeconds 5 to 600 and maxMinutes 1 to 120');
    need(Number.isInteger(r.vehicle) && r.vehicle !== 0 && r.vehicle >= -0x80000000 && r.vehicle <= 0xffffffff,
        'vehicle must be a model hash such as "0xBC7992D1"');
    need(isList(raw.grid, 32), 'grid must list 1 to 32 places');
    need(r.minPlayers <= raw.grid.length, 'minPlayers is more than the grid holds');
    need(isList(raw.checkpoints, 128), 'checkpoints must list 1 to 128 places');
    r.grid = raw.grid.map((v, i) => {
        const s = spot(v);
        need(s && finite(v.heading ?? 0), `grid place ${i + 1} needs numbers x, y, z and heading`);
        return { ...s, heading: (((v.heading ?? 0) % 360) + 360) % 360 };
    });
    r.checkpoints = raw.checkpoints.map((v, i) => {
        const s = spot(v);
        const radius = v?.radius ?? 12;
        need(s && finite(radius) && radius >= 3 && radius <= 100, `checkpoint ${i + 1} needs numbers x, y, z and a radius of 3 to 100`);
        return { ...s, radius };
    });
    // A car must drive out of one checkpoint before it can drive into the next.
    const n = r.checkpoints.length;
    r.checkpoints.forEach((c, i) => {
        const after = r.checkpoints[i + 1] ?? (r.laps > 1 ? r.checkpoints[0] : null);
        need(!after || flat(c, after) > c.radius + after.radius, `checkpoints ${i + 1} and ${((i + 1) % n) + 1} overlap`);
    });
    r.grid.forEach((g, i) => {
        need(flat(g, r.checkpoints[0]) > r.checkpoints[0].radius, `grid place ${i + 1} is inside the first checkpoint`);
    });
    r.start = spot(raw.start) ?? spot(raw.grid[0]);
    return r;
}

// Adds or replaces a route, or says why not in the log.
function addRoute(raw, owner) {
    let r;
    try {
        r = checkRoute(raw);
    } catch (e) {
        console.log(`${owner}: skipped a route: ${e.message}`);
        return;
    }
    const old = Routes.get(r.id);
    if (old && old.owner !== owner) {
        console.log(`${owner}: route ${r.id} is already listed by ${old.owner}`);
        return;
    }
    r.owner = owner;
    Routes.set(r.id, r);
}

function readRoutes(resource) {
    for (let i = 0; i < GetNumResourceMetadata(resource, 'race_route'); i++) {
        const file = GetResourceMetadata(resource, 'race_route', i);
        let raw;
        try {
            raw = JSON.parse(LoadResourceFile(resource, file) ?? '');
        } catch (_) {
            console.log(`${resource}: can't read route file ${file}`);
            continue;
        }
        addRoute(raw, resource);
    }
}

// Forgets a stopped resource's routes. Returns whether there were any.
function dropRoutes(owner) {
    const before = Routes.size;
    for (const [id, r] of [...Routes]) if (r.owner === owner) Routes.delete(id);
    return Routes.size !== before;
}
