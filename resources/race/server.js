// Create a fresh race for each round. Only trusted server logic may call cross
// after verifying membership and a physical crossing. Never bind it to onNet.
function createRace(checkpointCount) {
    if (!Number.isSafeInteger(checkpointCount) || checkpointCount < 1) {
        throw new RangeError('Expected a positive checkpoint count');
    }

    const scores = new Map();
    return {
        // One point per checkpoint, numbered 1 through checkpointCount.
        cross(playerId, checkpoint) {
            if (!Number.isSafeInteger(playerId) || playerId < 1) return false;
            const score = scores.get(playerId) ?? 0;
            if (score === checkpointCount || checkpoint !== score + 1) return false;
            scores.set(playerId, checkpoint);
            return true;
        },

        progress(playerId) {
            const score = scores.get(playerId) ?? 0;
            return { score, finished: score === checkpointCount };
        },

        // Call before a disconnected player's server ID can be reused.
        remove(playerId) {
            scores.delete(playerId);
        }
    };
}

// Local geometry only. Callers must establish membership and sample freshness.
// Each checkpoint is a closed sphere { center: [x, y, z], radius }.
function createRouteRace(route) {
    function validPoint(p) {
        return Array.isArray(p) && p.length === 3 &&
            Number.isFinite(p[0]) && Number.isFinite(p[1]) && Number.isFinite(p[2]);
    }

    if (!Array.isArray(route) || route.length === 0) {
        throw new RangeError('Expected a nonempty route');
    }
    const checkpoints = Array.from(route, checkpoint => {
        if (!validPoint(checkpoint?.center) ||
            !Number.isFinite(checkpoint.radius) || checkpoint.radius <= 0) {
            throw new RangeError('Expected a finite XYZ center and positive radius');
        }
        const { center: [x, y, z], radius } = checkpoint;
        return p => Math.hypot(p[0] - x, p[1] - y, p[2] - z) <= radius;
    });
    const race = createRace(checkpoints.length);
    const previous = new Map();
    return {
        progress: race.progress,
        remove(playerId) {
            previous.delete(playerId);
            race.remove(playerId);
        },
        observe(playerId, point) {
            if (!Number.isSafeInteger(playerId) || playerId < 1) return false;
            if (!validPoint(point)) {
                previous.delete(playerId);
                return false;
            }
            const { score, finished } = race.progress(playerId);
            if (finished) return false;

            // Compare both samples against only the next checkpoint. Overlap
            // requires leaving and re-entering if already inside the next one.
            const inside = checkpoints[score];
            const last = previous.get(playerId);
            previous.set(playerId, [...point]);
            if (!last || inside(last) || !inside(point)) return false;
            return race.cross(playerId, score + 1);
        }
    };
}

// Synthetic fixture only. Admission controls round membership, never the
// authenticity or freshness of coordinates. Keep the handle per connection.
function createRaceRound(route, capacity) {
    if (!Number.isInteger(capacity) || capacity < 1 || capacity > 255) {
        throw new RangeError('Expected a capacity of 1 to 255 players');
    }

    const race = createRouteRace(route);
    const members = new Map();
    return {
        admit(playerId) {
            if (!Number.isInteger(playerId) || playerId < 1 || playerId > 255 ||
                members.has(playerId) || members.size >= capacity) return null;

            // A reused server ID must never revive a previous admission.
            const active = () => members.get(playerId) === entry;
            const entry = Object.freeze({
                observe(point) {
                    if (!active()) return false;
                    // Finish reading the input before confirming this admission again.
                    const sample = Array.isArray(point) && point.length === 3
                        ? [point[0], point[1], point[2]] : null;
                    return active() && race.observe(playerId, sample);
                },
                progress: () => active() ? race.progress(playerId) : null,
                disconnect() {
                    if (!active()) return false;
                    race.remove(playerId);
                    return members.delete(playerId);
                }
            });
            members.set(playerId, entry);
            return entry;
        },
        reset() {
            // Clear scores and sample history while keeping the validated route.
            for (const playerId of members.keys()) race.remove(playerId);
            members.clear();
        }
    };
}

// Call after world sync to freeze the starting grid. Late arrivals wait.
// The server receives client-reported positions and missing samples can read
// as the origin. This grid has no trusted crossing input and no live scoring.
function startBucketRound(route, capacity, bucket) {
    if (!Number.isInteger(bucket) || bucket < 0 || bucket > 255) {
        throw new RangeError('Expected a routing bucket from 0 to 255');
    }
    const round = createRaceRound(route, capacity);
    const grid = new Map();
    for (const id of getPlayers().map(Number).sort((a, b) => a - b)) {
        if (GetPlayerRoutingBucket(id) !== bucket) continue;
        const ped = GetPlayerPed(id);
        if (!ped) continue;
        const entry = round.admit(id);
        if (entry) grid.set(id, { ped, entry });
        if (grid.size === capacity) break;
    }

    // Each read polls current mirrors and removes rows with a different ped handle or bucket.
    // It misses same-handle transport restarts and bucket exits followed by returns between reads.
    return {
        standings() {
            const rows = [];
            for (const [id, { ped, entry }] of grid) {
                if (GetPlayerPed(id) !== ped || GetPlayerRoutingBucket(id) !== bucket) {
                    entry.disconnect();
                    grid.delete(id);
                    continue;
                }
                rows.push({ id, ...entry.progress() });
            }
            return rows;
        }
    };
}

// One canonical anonymous summary per bucket, in this resource's own store.
function observedJsRaceResultKey(bucket) {
    return 'race-js:last:v1:' + String(bucket).padStart(3, '0');
}

function observedJsRaceLabelOk(label) {
    return typeof label === 'string' && label.length >= 1 && label.length <= 48 &&
        !/[^a-z0-9_-]/.test(label);
}

function encodeObservedJsRaceResult(bucket, label, checkpoints, entrants, finishers) {
    return `1|${bucket}|${label}|${checkpoints}|${entrants}|${finishers}`;
}

function getObservedJsRaceResult(bucket) {
    const refused = reason => ({ result: null, reason });
    if (!Number.isInteger(bucket) || bucket < 0 || bucket > 255) return refused('invalid_bucket');
    try {
        const key = observedJsRaceResultKey(bucket);
        const raw = GetResourceKvpString(key);
        if (raw == null) {
            // A non-string key and an absent key both read null. An exact key
            // sorts before any longer key with this prefix, so read just once.
            const handle = StartFindKvp(key);
            if (handle < 0) return refused('storage_unavailable');
            try {
                return refused(FindKvp(handle) === key ? 'invalid_record' : 'not_found');
            } finally {
                EndFindKvp(handle);
            }
        }
        if (typeof raw !== 'string' || raw.length > 96) return refused('invalid_record');
        const fields = raw.split('|');
        if (fields.length !== 6) return refused('invalid_record');
        const [schema, code, routeLabel, cp, start, end] = fields;
        const checkpoints = Number(cp), entrants = Number(start), finishers = Number(end);
        if (schema !== '1' || code !== String(bucket) || !observedJsRaceLabelOk(routeLabel) ||
            !Number.isInteger(checkpoints) || checkpoints < 1 || checkpoints > 128 ||
            !Number.isInteger(entrants) || entrants < 1 || entrants > 255 || finishers !== entrants ||
            raw !== encodeObservedJsRaceResult(bucket, routeLabel, checkpoints, entrants, finishers)) {
            return refused('invalid_record');
        }
        return { result: { schema: 1, bucket, routeLabel, checkpoints, entrants, finishers }, reason: null };
    } catch (_) {
        return refused('storage_unavailable');
    }
}

// Explicit polling for a trusted server resource. An accepted report is not
// verified physical movement. Nothing is registered on the network.
function startObservedBucketRound(route, capacity, bucket) {
    const maxAgeUs = 250000;
    if (!Array.isArray(route) || route.length > 128) throw new RangeError('Expected at most 128 checkpoints');
    if (!Number.isInteger(bucket) || bucket < 0 || bucket > 255) throw new RangeError('Invalid routing bucket');
    const round = createRaceRound(route, capacity);
    const grid = new Map();
    for (const id of getPlayers().map(Number).sort((a, b) => a - b)) {
        const observation = GetPlayerPositionObservation(id);
        if (observation?.bucket !== bucket || typeof observation.epoch !== 'string') continue;
        const entry = round.admit(id);
        if (entry) grid.set(id, { entry, epoch: observation.epoch, receipt: 0, receivedAt: 0 });
        if (grid.size === capacity) break;
    }

    const entrants = grid.size;
    const checkpoints = route.length;
    let saved = false;
    return {
        tick() {
            for (const [id, member] of grid) {
                const { entry, epoch } = member;
                const o = GetPlayerPositionObservation(id);
                if (!o || o.epoch !== epoch || o.bucket !== bucket) {
                    entry.disconnect();
                    grid.delete(id);
                    continue;
                }
                const { position, ageUs, receiptSeq, receivedAtUs } = o;
                if (!Number.isSafeInteger(ageUs) || ageUs < 0 || ageUs > maxAgeUs ||
                    !Number.isSafeInteger(receiptSeq) || receiptSeq < 1 ||
                    !Number.isSafeInteger(receivedAtUs) || receivedAtUs < member.receivedAt) {
                    entry.observe(null);
                    continue;
                }
                if (receiptSeq <= member.receipt) continue;
                if (member.receipt && (receiptSeq !== member.receipt + 1 ||
                    receivedAtUs - member.receivedAt > maxAgeUs)) entry.observe(null);
                member.receipt = receiptSeq;
                member.receivedAt = receivedAtUs;
                entry.observe(position);
            }
        },
        standings: () => Array.from(grid, ([id, { entry }]) => ({ id, ...entry.progress() })),
        saveResult(label) {
            const refused = reason => ({ saved: false, reason });
            if (!observedJsRaceLabelOk(label)) return refused('invalid_label');
            if (saved) return refused('already_saved');
            if (entrants === 0 || grid.size !== entrants) return refused('not_complete');
            for (const [id, member] of grid) {
                const current = GetPlayerPositionObservation(id);
                if (current?.bucket !== bucket || current.epoch !== member.epoch) return refused('invalidated');
                if (!member.entry.progress()?.finished) return refused('not_complete');
            }
            const previous = getObservedJsRaceResult(bucket);
            if (previous.reason && previous.reason !== 'not_found') return refused(previous.reason);
            const value = encodeObservedJsRaceResult(bucket, label, checkpoints, entrants, entrants);
            if (previous.result && encodeObservedJsRaceResult(bucket, previous.result.routeLabel,
                previous.result.checkpoints, previous.result.entrants, previous.result.finishers) === value) {
                return refused('already_recorded');
            }
            try {
                SetResourceKvp(observedJsRaceResultKey(bucket), value);
                if (GetResourceKvpString(observedJsRaceResultKey(bucket)) !== value) {
                    return refused('storage_unavailable');
                }
            } catch (_) {
                return refused('storage_unavailable');
            }
            saved = true;
            return { saved: true, reason: null };
        },
        reset() {
            round.reset();
            grid.clear();
        }
    };
}

// Start explicitly from the selector's current deployed map. The observed round
// owns its copied route: later refresh/selection/descriptor-stop cannot change it.
function startSelectedObservedJsRound(bucket, capacity) {
    const refused = reason => ({ round: null, reason });
    if (!Number.isInteger(bucket) || bucket < 0 || bucket > 255 ||
        !Number.isInteger(capacity) || capacity < 1 || capacity > 255) return refused('invalid_round');
    if (GetResourceState('map-selection') !== 'started') return refused('selection_unavailable');

    let selected;
    try {
        selected = exports['map-selection'].getSelection(bucket);
    } catch (_) {
        return refused('selection_unavailable');
    }
    if (selected == null) return refused('no_selection');
    if (selected.gameType !== 'race' || selected.gameResource !== GetCurrentResourceName() ||
        typeof selected.mapResource !== 'string') return refused('incompatible_selection');
    const map = selected.mapResource;
    if (GetResourceState(map) !== 'started') return refused('no_selection');
    const key = 'sixm_race_checkpoint';
    const count = GetNumResourceMetadata(map, key);
    if (!Number.isInteger(count) || count < 1 || count > 128) return refused('invalid_checkpoints');
    const route = [];
    for (let i = 0; i < count; i++) {
        const raw = GetResourceMetadata(map, key, i);
        // JSON numeric rows and their whitespace are ASCII, so this also bounds actual bytes.
        if (typeof raw !== 'string' || raw.length > 128 || !/^[\t\n\r\x20-\x7e]*$/.test(raw)) {
            return refused('invalid_checkpoints');
        }
        let row;
        try {
            row = JSON.parse(raw);
        } catch (_) {
            return refused('invalid_checkpoints');
        }
        if (!Array.isArray(row) || row.length !== 4 || !row.every(Number.isFinite)) return refused('invalid_checkpoints');
        const [x, y, z, radius] = row;
        if (radius < 0.1 || radius > 10000 ||
            Math.abs(x) > 100000 || Math.abs(y) > 100000 || Math.abs(z) > 100000) {
            return refused('invalid_checkpoints');
        }
        route.push({ center: [x, y, z], radius });
    }
    return { round: startObservedBucketRound(route, capacity, bucket), reason: null };
}
