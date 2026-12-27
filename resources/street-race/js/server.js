// The race itself, the same rules as lua/server.lua. The server decides everything that counts: who races, who is
// where, checkpoints, laps, times and places. A player's game only shows it, and asks (join, leave, reset).
//
// Each race ("heat") runs in a routing bucket of its own, so any number of races can use the same streets.
// States: lobby (waiting for drivers), grid (everyone is put in a car), countdown, racing, results.

const COUNTDOWN_MS = 5000;
const SEAT_MS = 25000; // a teleport may take 20 s when a place loads slowly
const SEAT_TRIES = 2;
const GRID_MS = 60000; // the others don't wait longer than this
const OPENED_MS = 30000; // between two "opened a race" lines caused by one player
const DOWN_MS = 3000; // lying dead, before the driver is brought back
const RESET_MS = 4000; // between two resets a driver asks for
const RESULTS_MS = 10000;
const FOOT_MS = 1000;
const STANDINGS_MS = 500;
const MAX_STEP_M = 150; // a longer jump between two reports isn't driving
const HEIGHT_M = 15; // a bridge above a checkpoint isn't the checkpoint
const OWN_CAR_M = 20; // a car's own reports can be this far behind its driver's
const MARKER_M = 12;
const KEPT_RESULTS = 20;

const me = GetCurrentResourceName();
const heats = new Map(); // id -> heat, oldest first
const racing = new Map(); // player -> heat
const openedAt = new Map(); // player -> when it last told everyone
let nextHeat = 1;

const tell = (player, key, ...args) => emitNet('race:line', player, key, args);
const tellAll = (h, key, ...args) => { for (const src of h.racers.keys()) tell(src, key, ...args); };
const sendAll = (h, name, ...args) => { for (const src of h.racers.keys()) emitNet(name, src, ...args); };
const bucketOf = (player) => GetPlayerRoutingBucket(player);
const isDead = (ped) => GetEntityHealth(ped) <= 0;

// Where a driver is put: its grid place, or the last checkpoint facing the next one.
function spotOf(h, r) {
    const cps = h.route.checkpoints;
    if (r.passed === 0) return h.route.grid[r.slot - 1];
    const at = cps[(r.passed - 1) % cps.length];
    const to = cps[r.passed % cps.length];
    const len = flat(at, to);
    const [dx, dy] = len < 0.01 ? [0, 1] : [(to.x - at.x) / len, (to.y - at.y) / len];
    // Side by side, so two drivers brought back together don't land in each other.
    const side = (((r.slot - 1) % 3) - 1) * Math.min(4, at.radius / 3);
    const heading = (Math.atan2(-dx, dy) * 180) / Math.PI;
    return { x: at.x + dy * side, y: at.y - dx * side, z: at.z, heading: (heading + 360) % 360 };
}

function dropCar(r) {
    if (r.car && DoesEntityExist(r.car)) DeleteEntity(r.car);
    r.car = null;
}

// The driver leaves the race and goes back to where it was before.
function release(h, r) {
    h.racers.delete(r.src);
    if (r.time != null) h.done.push(r); // a result stays, also when its driver doesn't
    racing.delete(r.src);
    r.turn++; // ends a place() under way
    dropCar(r);
    if (!r.home || GetPlayerName(r.src) == null) return;
    emitNet('race:over', r.src);
    // Another script took the player elsewhere: it stays there.
    if (bucketOf(r.src) !== h.bucket) return;
    const ped = GetPlayerPed(r.src);
    if (isDead(ped)) SixM.RevivePlayer(r.src);
    else TaskLeaveVehicle(ped, 0, 16);
    SetPlayerRoutingBucket(r.src, r.home.bucket);
    SetEntityCoords(ped, r.home.x, r.home.y, r.home.z, false, false, false, false);
    SetEntityHeading(ped, r.home.heading);
}

function close(h, key) {
    if (!heats.has(h.id)) return;
    // Everyone left, some of them after they had finished.
    if (h.state === 'racing' && h.racers.size === 0 && h.done.length > 0) save(h, standings(h));
    for (const r of [...h.racers.values()]) {
        if (key) tell(r.src, key);
        if (!r.home) emitNet('race:over', r.src);
        release(h, r);
    }
    if (h.bucket) SetRoutingBucketPopulationEnabled(h.bucket, true);
    heats.delete(h.id);
}

function lobbyNews(h, only) {
    const news = {
        label: h.route.label,
        names: [...h.racers.values()].map((r) => r.name),
        ms: Math.max(0, h.startsAt - GetGameTimer()),
        grid: h.route.grid.length,
        need: h.route.minPlayers,
    };
    if (only) emitNet('race:lobby', only, news);
    else sendAll(h, 'race:lobby', news);
}

function remove(h, r, key) {
    release(h, r);
    if (key) tell(r.src, key);
    tellAll(h, 'left', r.name);
    if (h.racers.size === 0) close(h);
    else if (h.state === 'lobby') lobbyNews(h);
}

// Puts a driver in a new car at spotOf(). Runs beside the race; r.ready says when it sits at the wheel.
async function place(h, r) {
    const turn = ++r.turn;
    r.ready = false;
    r.prev = null;
    dropCar(r);
    const current = () => r.turn === turn && h.racers.get(r.src) === r;
    await Wait(0); // the caller finishes first
    if (!current()) return;
    try {
        for (let tries = 0; tries < SEAT_TRIES; tries++) {
            const at = spotOf(h, r);
            const ped = GetPlayerPed(r.src);
            TaskLeaveVehicle(ped, 0, 16);
            SetEntityCoords(ped, at.x, at.y, at.z, false, false, false, false);
            const car = CreateVehicle(h.route.vehicle, at.x, at.y, at.z, at.heading, true, true);
            r.car = car;
            SetEntityRoutingBucket(car, h.bucket);
            const giveUp = GetGameTimer() + SEAT_MS;
            while (current() && !DoesEntityExist(car) && GetGameTimer() < giveUp) await Wait(0);
            if (current() && DoesEntityExist(car)) {
                emitNet('race:car', r.src, NetworkGetNetworkIdFromEntity(car), h.state !== 'racing');
                TaskWarpPedIntoVehicle(ped, car, -1);
            }
            while (current() && GetVehiclePedIsIn(ped, false) !== car && GetGameTimer() < giveUp) await Wait(50);
            if (!current()) {
                if (DoesEntityExist(car)) DeleteEntity(car);
                return;
            }
            if (GetVehiclePedIsIn(ped, false) === car) {
                r.ready = true;
                r.prev = null;
                // Placed while the others were already let go: the event for that may have come before the car.
                if (h.state === 'racing') emitNet('race:go', r.src, GetGameTimer() - h.wentAt);
                return;
            }
            dropCar(r);
        }
        const model = (h.route.vehicle >>> 0).toString(16).toUpperCase();
        console.log(`${r.name} (${r.src}) never got into the car (model 0x${model}): is it in the game, and does the place have ground?`);
    } catch (e) {
        console.log(`${r.name} (${r.src}) couldn't be put in a car: ${e}`);
    }
    if (current()) remove(h, r, 'noCar');
}

function begin(h, r) {
    emitNet('race:begin', r.src, {
        label: h.route.label, laps: h.route.laps, checkpoints: h.route.checkpoints, passed: r.passed, drivers: h.racers.size,
    });
}

// Best first: finished by time, the others by how far they are.
function standings(h) {
    const cps = h.route.checkpoints;
    const left = (r) => (r.prev ? flat(r.prev, cps[r.passed % cps.length]) : 1e9);
    return [...h.racers.values(), ...h.done]
        .sort((a, b) => (a.time ?? Infinity) - (b.time ?? Infinity) || b.passed - a.passed || left(a) - left(b) || a.slot - b.slot)
        .map((r) => ({
            id: r.src, name: r.name, passed: r.passed, lap: Math.min(Math.floor(r.passed / cps.length) + 1, h.route.laps),
            time: r.time, best: r.best,
        }));
}

function stored(key) {
    try {
        const value = JSON.parse(GetResourceKvpString(key) ?? 'null');
        return value && typeof value === 'object' ? value : null;
    } catch (_) {
        return null;
    }
}

function store(key, value) {
    try {
        SetResourceKvp(key, JSON.stringify(value));
    } catch (e) {
        console.log(`results weren't saved: ${e}`);
    }
}

// Saves the result and posts it to `race_results_url` if the operator set one. Returns the lap record.
function save(h, rows) {
    const id = h.route.id;
    const result = {
        route: id, laps: h.route.laps, endedAt: Math.floor(Date.now() / 1000),
        drivers: rows.map((row, i) => ({ place: row.time != null ? i + 1 : undefined, name: row.name, time: row.time, best: row.best })),
    };
    const before = stored(`best:${id}`);
    let best = before;
    for (const row of rows) if (row.best != null && (!best || row.best < best.time)) best = { time: row.best, name: row.name };
    if (rows[0]?.time != null) {
        const kept = stored(`results:${id}`);
        store(`results:${id}`, [result, ...(Array.isArray(kept) ? kept : [])].slice(0, KEPT_RESULTS));
    }
    if (best !== before) store(`best:${id}`, best);
    const url = GetConvar('race_results_url', '');
    if (url !== '') {
        PerformHttpRequest(url, (status, _body, _headers, err) => {
            if (status < 200 || status > 299) console.log(`race_results_url answered ${status} ${err ?? ''}`);
        }, 'POST', JSON.stringify(result), { 'Content-Type': 'application/json' });
    }
    emit('race:ended', result);
    return best;
}

function finish(h, now) {
    const rows = standings(h);
    h.state = 'results';
    h.until = now + RESULTS_MS;
    const record = save(h, rows);
    for (const src of h.racers.keys()) emitNet('race:results', src, { label: h.route.label, rows, you: src, record, ms: RESULTS_MS });
}

// Where on the way from `a` to `b` a car drives into `gate` from outside: 0 to 1, or null.
function entry(a, b, gate, from) {
    if (Math.abs(b.z - gate.z) > HEIGHT_M) return null;
    const ax = a.x - gate.x, ay = a.y - gate.y;
    const dx = b.x - a.x, dy = b.y - a.y;
    const outside = ax * ax + ay * ay - gate.radius * gate.radius;
    const len = dx * dx + dy * dy;
    if (outside <= 0 || len === 0) return null;
    const half = ax * dx + ay * dy;
    const d = half * half - len * outside;
    if (d < 0) return null;
    const t = (-half - Math.sqrt(d)) / len;
    return t >= from && t <= 1 ? t : null;
}

// Counts every checkpoint between a driver's last place and this one, in order. The time is worked out along the way,
// so two cars in the same server tick still finish in the right order.
function advance(h, r, at, now) {
    const cps = h.route.checkpoints;
    let from = 0;
    while (r.prev && r.time == null && flat(r.prev, at) <= MAX_STEP_M) {
        const t = entry(r.prev, at, cps[r.passed % cps.length], from);
        if (t === null) break;
        from = t;
        const when = r.prevAt + t * (now - r.prevAt);
        r.passed++;
        let lap;
        if (r.passed % cps.length === 0) {
            lap = Math.round(when - r.lapAt);
            r.lapAt = when;
            r.best = Math.min(r.best ?? lap, lap);
        }
        if (r.passed === cps.length * h.route.laps) r.time = Math.round(when - h.wentAt);
        emitNet('race:passed', r.src, { passed: r.passed, lap, best: r.best, time: r.time });
    }
    r.prev = at;
    r.prevAt = now;
}

function reset(h, r, now) {
    r.resetAt = now;
    const ped = GetPlayerPed(r.src);
    SetEntityHealth(ped, GetEntityMaxHealth(ped));
    place(h, r);
}

// One driver, one tick: dead or without a car it is brought back, else its way is counted.
function watch(h, r, now) {
    const ped = GetPlayerPed(r.src);
    if (bucketOf(r.src) !== h.bucket) {
        release(h, r);
        tellAll(h, 'left', r.name);
        return;
    }
    if (isDead(ped)) {
        if (r.downAt == null) {
            r.downAt = now;
            r.revived = false;
            r.turn++;
            r.ready = false;
            r.prev = null;
        } else if (!r.revived && now - r.downAt >= DOWN_MS) {
            r.revived = true;
            SixM.RevivePlayer(r.src);
        }
        return;
    }
    if (r.downAt != null) {
        r.downAt = null;
        if (r.time == null) reset(h, r, now);
        return;
    }
    if (r.time != null || !r.ready) return;
    if (!DoesEntityExist(r.car)) {
        reset(h, r, now); // the wreck is gone
        return;
    }
    if (h.state !== 'racing') return;
    const p = GetEntityCoords(ped);
    if (GetVehiclePedIsIn(ped, false) === 0 || flat(GetEntityCoords(r.car), p) > OWN_CAR_M) {
        // On foot, or in someone else's car: nothing counts. A fast car's own reports can be a moment behind its
        // driver's, so it takes a second to believe.
        r.footAt ??= now;
        if (now - r.footAt >= FOOT_MS) {
            r.prev = null;
            if (!r.onFoot) {
                r.onFoot = true;
                emitNet('race:onFoot', r.src, true);
            }
            return;
        }
    } else {
        r.footAt = null;
        if (r.onFoot) {
            r.onFoot = false;
            emitNet('race:onFoot', r.src, false);
        }
    }
    advance(h, r, { x: p.x, y: p.y, z: p.z }, now);
}

// Once everyone's way is counted, so that two who finish in one tick get the right places.
function announce(h, now) {
    const drivers = [...h.racers.values()];
    if (!drivers.some((r) => r.time != null && !r.announced)) return;
    const going = drivers.some((r) => r.time == null);
    standings(h).forEach((row, i) => {
        const r = h.racers.get(row.id);
        if (row.time == null || !r || r.time !== row.time || r.announced) return;
        r.announced = true;
        tellAll(h, 'finishedAs', r.name, i + 1);
        if (!h.lastCall && going) {
            h.lastCall = now + h.route.finishSeconds * 1000;
            tellAll(h, 'lastCall', h.route.finishSeconds);
        }
    });
}

function freeBucket() {
    const used = new Set([...[...heats.values()].map((h) => h.bucket), ...getPlayers().map(bucketOf)]);
    const first = Math.max(1, Math.min(255, GetConvarInt('race_first_bucket', 100)));
    for (let b = first; b <= Math.min(255, first + 63); b++) if (!used.has(b)) return b;
    return null;
}

function toGrid(h, now) {
    for (const r of [...h.racers.values()]) {
        if (isDead(GetPlayerPed(r.src))) {
            emitNet('race:over', r.src);
            remove(h, r, 'dead');
        }
    }
    if (!heats.has(h.id)) return;
    if (h.racers.size < h.route.minPlayers) {
        h.startsAt = now + h.route.lobbySeconds * 1000;
        tellAll(h, 'needMore', h.route.minPlayers);
        lobbyNews(h);
        return;
    }
    const bucket = freeBucket();
    if (bucket === null) {
        h.startsAt = now + 5000;
        return;
    }
    h.bucket = bucket;
    h.state = 'grid';
    h.gridUntil = now + GRID_MS;
    SetRoutingBucketPopulationEnabled(bucket, false); // no traffic on the course
    let slot = 0;
    for (const r of h.racers.values()) {
        r.slot = ++slot;
        const ped = GetPlayerPed(r.src);
        const p = GetEntityCoords(ped);
        r.home = { x: p.x, y: p.y, z: p.z, heading: GetEntityHeading(ped), bucket: bucketOf(r.src) };
        SetPlayerRoutingBucket(r.src, bucket);
        begin(h, r);
        place(h, r);
    }
}

function step(h, now) {
    if (h.state === 'lobby') {
        if (now >= h.startsAt) toGrid(h, now);
        return;
    }
    if (h.state === 'results') {
        if (now >= h.until) close(h);
        return;
    }
    for (const r of [...h.racers.values()]) watch(h, r, now);
    if (h.racers.size === 0) {
        close(h);
        return;
    }
    const drivers = () => [...h.racers.values()];
    if (h.state === 'grid') {
        if (now >= h.gridUntil) {
            for (const r of drivers()) if (!r.ready) remove(h, r, 'noCar');
            if (!heats.has(h.id)) return;
        }
        if (!drivers().every((r) => r.ready)) return;
        h.state = 'countdown';
        h.goAt = now + COUNTDOWN_MS;
        sendAll(h, 'race:countdown', COUNTDOWN_MS);
    } else if (h.state === 'countdown' && now >= h.goAt) {
        h.state = 'racing';
        h.wentAt = now;
        for (const r of drivers()) {
            r.lapAt = now;
            r.prev = null;
            const slot = h.route.grid[r.slot - 1];
            const ped = GetPlayerPed(r.src);
            if (r.ready && flat(GetEntityCoords(ped), slot) > 8) { // a false start
                SetEntityCoords(ped, slot.x, slot.y, slot.z, false, false, false, false);
            }
            emitNet('race:go', r.src, 0);
        }
    } else if (h.state === 'racing') {
        announce(h, now);
        const going = drivers().some((r) => r.time == null);
        if (!going || (h.lastCall && now >= h.lastCall) || now - h.wentAt >= h.route.maxMinutes * 60000) {
            finish(h, now);
        } else if (now >= (h.newsAt ?? 0)) {
            h.newsAt = now + STANDINGS_MS;
            const rows = standings(h);
            for (const r of drivers()) emitNet('race:standings', r.src, { ms: now - h.wentAt, rows, you: r.src });
        }
    }
}

setTick(() => {
    const now = GetGameTimer();
    for (const h of [...heats.values()]) {
        // A fault in one race ends that race, not the others.
        try {
            step(h, now);
        } catch (e) {
            console.log(`race ${h.id} on ${h.route.id} was stopped: ${e}`);
            close(h, 'stopped');
        }
    }
});

// Returns whether the player is in a race now.
function join(src, id, atMarker) {
    const no = (key, ...args) => {
        tell(src, key, ...args);
        return false;
    };
    if (racing.has(src)) return no('already');
    const route = id == null ? [...Routes.values()][0] : Routes.get(id);
    if (!route) return no('noRoute', String(id ?? ''), [...Routes.keys()].join(', '));
    const ped = GetPlayerPed(src);
    if (isDead(ped)) return no('dead');
    if (atMarker || !GetConvarBool('race_join_anywhere', true)) {
        const p = GetEntityCoords(ped);
        if (flat(p, route.start) > MARKER_M || Math.abs(p.z - route.start.z) > HEIGHT_M) return no('tooFar');
    }
    const now = GetGameTimer();
    let h = [...heats.values()].find((o) => o.state === 'lobby' && o.route.id === route.id && o.racers.size < o.route.grid.length);
    const opened = !h;
    if (!h) {
        if (heats.size >= Math.max(1, GetConvarInt('race_max_races', 4))) return no('busy');
        h = { id: nextHeat++, route, state: 'lobby', racers: new Map(), done: [], startsAt: now + route.lobbySeconds * 1000 };
        heats.set(h.id, h);
    }
    h.racers.set(src, { src, name: GetPlayerName(src) ?? `#${src}`, slot: 0, passed: 0, turn: 0, ready: false });
    racing.set(src, h);
    if (h.racers.size === route.grid.length) h.startsAt = Math.min(h.startsAt, now + 3000);
    tell(src, 'joined', route.label, Math.ceil(Math.max(0, h.startsAt - now) / 1000));
    lobbyNews(h);
    if (opened && now - (openedAt.get(src) ?? -OPENED_MS) >= OPENED_MS) {
        openedAt.set(src, now);
        for (const other of getPlayers().map(Number)) {
            if (!racing.has(other) && bucketOf(other) === bucketOf(src)) {
                tell(other, 'opened', GetPlayerName(src) ?? '?', route.label, route.id);
            }
        }
    }
    return true;
}

function leave(src) {
    const h = racing.get(src);
    if (!h) {
        tell(src, 'notRacing');
        return false;
    }
    const r = h.racers.get(src);
    if (!r.home) emitNet('race:over', src);
    remove(h, r);
    return true;
}

// A driver who is stuck, upside down or in a wreck asks for a new car. It costs the way since the last checkpoint.
function askReset(src) {
    const h = racing.get(src);
    const r = h?.racers.get(src);
    if (!r || h.state !== 'racing' || r.time != null) {
        tell(src, 'notRacing');
        return;
    }
    if (r.downAt != null || !r.ready) return;
    const now = GetGameTimer();
    if (r.resetAt != null && now - r.resetAt < RESET_MS) {
        tell(src, 'resetWait');
        return;
    }
    reset(h, r, now);
    tell(src, 'reset');
}

// What players read, by language (locales.json). A player gets its own language, with English for what isn't translated.
const texts = JSON.parse(LoadResourceFile(me, 'locales.json') ?? '{}');

function routeNews(player) {
    emitNet('race:routes', player, [...Routes.values()].map((r) => ({ id: r.id, label: r.label, ...r.start })));
}

onNet('race:hello', (language) => {
    const src = Number(source);
    language = typeof language === 'string' && Object.hasOwn(texts, language) ? language : 'en';
    emitNet('race:texts', src, { ...texts.en, ...texts[language] }, language);
    routeNews(src);
    // A game that restarted in the middle of a race goes on from the last checkpoint.
    const h = racing.get(src);
    const r = h?.racers.get(src);
    if (!r) return;
    if (h.state === 'lobby') {
        lobbyNews(h, src);
        return;
    }
    begin(h, r);
    const now = GetGameTimer();
    if (h.state === 'results' || r.time != null || (r.resetAt != null && now - r.resetAt < RESET_MS)) return;
    r.resetAt = now;
    place(h, r);
});
on('race:routesChanged', () => routeNews(-1));
onNet('race:join', (id) => { if (typeof id === 'string') join(Number(source), id, true); });
onNet('race:reset', () => askReset(Number(source)));

RegisterCommand('race', (src, [what]) => {
    if (src === 0) {
        for (const h of heats.values()) {
            console.log(`race ${h.id}: ${h.route.id}, ${h.state}, bucket ${h.bucket ?? '-'}, ${h.racers.size} drivers`);
        }
        console.log(`routes: ${[...Routes.keys()].join(', ')}`);
    } else if (what === 'leave') leave(src);
    else if (what === 'reset') askReset(src);
    else if (what === 'help') tell(src, 'usage');
    else join(src, what, false);
}, false);

on('playerDropped', () => {
    const src = Number(source);
    openedAt.delete(src);
    const h = racing.get(src);
    if (h) remove(h, h.racers.get(src));
});

// Routes of this resource and of others that start after it.
on('onResourceStart', (name) => {
    if (name === me) {
        readRoutes(me);
        // After a restart the others are there already.
        for (let i = 0; i < GetNumResources(); i++) {
            const other = GetResourceByFindIndex(i);
            if (other && other !== me && GetResourceState(other) === 'started') readRoutes(other);
        }
    } else if (GetNumResourceMetadata(name, 'race_route') > 0) {
        readRoutes(name);
    } else {
        return;
    }
    routeNews(-1);
});

on('onResourceStop', (name) => {
    if (name === me) {
        // Nobody is left behind on the course, not even when the resource restarts in the middle of a race.
        for (const h of [...heats.values()]) close(h, 'stopped');
    } else if (dropRoutes(name)) {
        // A race that already runs keeps its own copy of the route.
        for (const h of [...heats.values()]) if (h.state === 'lobby' && !Routes.has(h.route.id)) close(h, 'stopped');
        routeNews(-1);
    }
});

exports('getRoutes', () => [...Routes.values()].map((r) => ({ id: r.id, label: r.label, laps: r.laps, grid: r.grid.length })));
exports('getRaces', () => [...heats.values()].map((h) => ({
    id: h.id, route: h.route.id, state: h.state, bucket: h.bucket, standings: standings(h),
})));
// The last 20 results of a route, newest first, and its lap record.
exports('getResults', (id) => stored(`results:${id}`) ?? []);
exports('getRecord', (id) => stored(`best:${id}`));
exports('joinRace', (player, id) => join(Number(player), id, false));
exports('leaveRace', (player) => leave(Number(player)));
