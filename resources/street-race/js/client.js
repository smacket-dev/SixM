// What a driver sees, the same as lua/client.lua: race markers, the next checkpoint, the HUD page. The server decides
// the race; nothing here counts for it.

const LANGUAGES = { 4: 'es', 11: 'es' }; // GetCurrentLanguage: 4 es-ES, 11 es-MX
const ORANGE = [255, 134, 88], GREEN = [111, 227, 193], GREY = [189, 193, 209];

let routes = [], routeBlips = [];
let race = null; // { checkpoints, laps, passed, blip }
let lobby = false;
let car = 0, held = false; // the network ID of the driver's car; whether it stands on the grid
let frozen = 0; // the vehicle FreezeEntityPosition holds here
let spawnWas = null; // spawnmanager's auto-spawn before the race
let page = {}; // the last message of each kind, for a page that loads late
let words = null, language = 'en'; // what this player reads, from the server

// A line with its values filled in.
function L(key, ...args) {
    let i = 0;
    return (words?.[key] ?? String(key)).replace(/%[sd]/g, () => String(args[i++] ?? ''));
}

function say(text) {
    BeginTextCommandThefeedPost('STRING');
    AddTextComponentSubstringPlayerName(text);
    EndTextCommandThefeedPostTicker(false, true);
}

// The player's own key for a command, as help text shows it.
const key = (command) => `~INPUT_${((GetHashKey(command) | 0x80000000) >>> 0).toString(16).toUpperCase()}~`;

function help(text, ms) {
    BeginTextCommandDisplayHelp('STRING');
    AddTextComponentSubstringPlayerName(text);
    EndTextCommandDisplayHelp(0, false, false, ms);
}

function show(type, message) {
    page[type] = { ...message, type };
    SendNUIMessage(page[type]);
}

function blipAt(p, sprite, colour, name) {
    const b = AddBlipForCoord(p.x, p.y, p.z);
    SetBlipSprite(b, sprite);
    SetBlipColour(b, colour);
    BeginTextCommandSetBlipName('STRING');
    AddTextComponentSubstringPlayerName(name);
    EndTextCommandSetBlipName(b);
    return b;
}

// spawnmanager would move a driver who died to a spawn point. Its setting comes back after the race. A host may run
// another spawnmanager, which can't say what the setting was (getAutoSpawn is SixM's own), or none.
function autoSpawn(off) {
    try {
        if (off && spawnWas === null) {
            let was = true;
            try { was = exports.spawnmanager.getAutoSpawn(); } catch (_) { /* on, as it starts */ }
            exports.spawnmanager.setAutoSpawn(false);
            spawnWas = was;
        } else if (!off && spawnWas !== null) {
            const was = spawnWas;
            spawnWas = null;
            exports.spawnmanager.setAutoSpawn(was);
        }
    } catch (_) { /* nothing to turn off */ }
}

function letGo() {
    if (frozen !== 0 && DoesEntityExist(frozen)) FreezeEntityPosition(frozen, false);
    frozen = 0;
}

// The checkpoint `ahead` of the last one passed, and whether it is the finish.
function target(ahead) {
    const all = race.checkpoints.length * race.laps;
    const n = race.passed + ahead;
    return n > all ? null : { at: race.checkpoints[(n - 1) % race.checkpoints.length], last: n === all };
}

function dropNext() {
    if (!race) return;
    if (race.blip) RemoveBlip(race.blip);
    race.blip = null;
    race.shown.forEach((cp) => DeleteCheckpoint(cp));
    race.shown = [];
}

function checkpoint(kind, p, to, height, rgb, alpha) {
    const cp = CreateCheckpoint(kind, p.x, p.y, p.z - 1, to.x, to.y, to.z - 1, p.radius * 2, rgb[0], rgb[1], rgb[2], alpha, 0);
    SetCheckpointCylinderHeight(cp, height, height, p.radius);
    SetCheckpointIconHeight(cp, 1.5);
    race.shown.push(cp);
}

// The next checkpoint points at the one after it, which already shows without an arrow. The finish has a flag.
function pointToNext() {
    dropNext();
    const next = target(1);
    if (!next) return;
    if (next.last) {
        checkpoint(4, next.at, next.at, 4, GREEN, 200);
    } else {
        const after = target(2).at;
        checkpoint(0, next.at, after, 4, ORANGE, 200);
        checkpoint(47, after, after, 2, GREY, 60);
    }
    race.blip = blipAt(next.at, 1, 5, L(next.last ? 'finishBlip' : 'checkpointBlip'));
    SetBlipFlashes(race.blip, true);
}

const progress = () => show('progress', { passed: race.passed, checkpoints: race.checkpoints.length, laps: race.laps });

async function over() {
    letGo();
    held = false;
    car = 0;
    lobby = false;
    dropNext();
    race = null;
    page = {};
    SendNUIMessage({ type: 'over' });
    // spawnmanager forgets a death only while its auto-spawn is off and the player is up again. On sooner, it would
    // take the player to a spawn point instead of back.
    for (let up = 0; up < 3;) {
        await Wait(300);
        up = IsEntityDead(PlayerPedId()) ? 0 : up + 1;
    }
    if (!race) autoSpawn(false);
}

// Comes first, in answer to `race:hello`.
onNet('race:texts', (lines, lang) => {
    words = lines;
    language = lang;
    RegisterKeyMapping('racejoin', L('keyJoin'), 'keyboard', 'E');
    RegisterKeyMapping('racereset', L('keyReset'), 'keyboard', 'HOME');
    SendNUIMessage({ type: 'words', words, language });
});
onNet('race:line', (name, args) => { if (words) say(L(name, ...(args ?? []))); });
onNet('race:text', (text) => say(String(text)));

onNet('race:routes', (list) => {
    if (!words) return; // they come again with the words
    routeBlips.forEach((b) => RemoveBlip(b));
    routes = list;
    routeBlips = list.map((r) => {
        const b = blipAt(r, 38, 5, L('blip', r.label));
        SetBlipAsShortRange(b, true);
        return b;
    });
});

onNet('race:lobby', (l) => {
    lobby = true;
    show('lobby', l);
});

onNet('race:begin', (r) => {
    dropNext();
    lobby = false;
    page = {};
    race = { checkpoints: r.checkpoints, laps: r.laps, passed: r.passed, blip: null, shown: [] };
    autoSpawn(true);
    show('begin', { label: r.label, drivers: r.drivers, me: GetPlayerServerId(PlayerId()) });
    progress();
    pointToNext();
});

onNet('race:car', (net, hold) => {
    letGo();
    car = net;
    held = hold;
});

onNet('race:countdown', (ms) => show('countdown', { ms }));

onNet('race:go', (ms) => {
    held = false;
    letGo();
    delete page.countdown;
    show('go', { ms });
});

onNet('race:passed', (p) => {
    if (!race) return;
    race.passed = p.passed;
    pointToNext();
    progress();
    if (p.lap != null || p.time != null) show('lap', { lap: p.lap, best: p.best, time: p.time });
});

onNet('race:standings', (s) => { if (race) show('standings', { ms: s.ms, rows: s.rows }); });

onNet('race:onFoot', (on) => { if (race && on) help(L('getIn', key('racereset')), 6000); });

onNet('race:results', (r) => {
    dropNext();
    show('results', { label: r.label, rows: r.rows, record: r.record, ms: r.ms });
});

onNet('race:over', over);

// The page says when it is ready, and gets its words and what it missed.
RegisterNUICallback('ready', (_data, cb) => {
    const kinds = ['lobby', 'begin', 'progress', 'countdown', 'go', 'lap', 'standings', 'results'];
    cb({ words, language, missed: kinds.filter((k) => page[k]).map((k) => page[k]) });
});

function nearestRoute() {
    const ped = PlayerPedId();
    if (race || lobby || ped === 0) return null;
    const p = GetEntityCoords(ped);
    for (const r of routes) {
        const d = Math.hypot(p.x - r.x, p.y - r.y, p.z - r.z);
        if (d < 60) return { r, d };
    }
    return null;
}

RegisterCommand('racejoin', () => {
    const near = nearestRoute();
    if (near && near.d < 5) emitNet('race:join', near.r.id);
}, false);

RegisterCommand('racereset', () => { if (race) emitNet('race:reset'); }, false);

// Where a race starts: a marker, every frame while the player is near.
let helped = false;
setTick(async () => {
    const near = nearestRoute();
    if (near) {
        const { x, y, z } = near.r;
        DrawMarker(1, x, y, z - 1, 0, 0, 0, 0, 0, 0, 4, 4, 1, ...ORANGE, 180, false, false, 2, false, null, null, false);
    }
    const close = near !== null && near.d < 5;
    if (close && !helped) help(L('joinHelp', key('racejoin'), near.r.label), 5000);
    helped = close;
    if (!near) await Wait(500);
});

// On the grid the car stands still until the start.
setTick(async () => {
    if (held && frozen === 0) {
        const v = NetworkGetEntityFromNetworkId(car);
        if (v !== 0 && GetVehiclePedIsIn(PlayerPedId(), false) === v) {
            FreezeEntityPosition(v, true);
            frozen = v;
        }
    }
    if (!held) await Wait(250);
});

// A car that burned out is swapped for a new one, as if the driver had pressed the key.
let burnedAt = null;
setInterval(() => {
    const v = race && !held && car !== 0 ? NetworkGetEntityFromNetworkId(car) : 0;
    if (v === 0 || !IsEntityDead(v) || IsEntityDead(PlayerPedId())) {
        burnedAt = null;
        return;
    }
    burnedAt ??= GetGameTimer();
    if (GetGameTimer() - burnedAt > 3000) {
        burnedAt = GetGameTimer() + 5000;
        emitNet('race:reset');
    }
}, 500);

(async () => {
    while (PlayerPedId() === 0) await Wait(250);
    emitNet('race:hello', LANGUAGES[GetCurrentLanguage()] ?? 'en');
})();

on('onClientResourceStop', (name) => {
    if (name !== GetCurrentResourceName()) return;
    letGo();
    autoSpawn(false);
});
