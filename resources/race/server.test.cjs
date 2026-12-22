// Run with node --test resources/race/server.test.cjs
const { test } = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { runInNewContext } = require('node:vm');

// Load the same classic script as the manifest, without Node globals.
const script = readFileSync(join(__dirname, 'server.js'), 'utf8');
const { createRace, createRouteRace, createRaceRound } = runInNewContext(
    script + '\n({ createRace, createRouteRace, createRaceRound })');

test('only consecutive crossings score and finish is final', () => {
    const race = createRace(2);
    for (const id of [0, -1, 1.5, '1', NaN]) {
        assert.equal(race.cross(id, 1), false);
    }
    for (const checkpoint of [0, -1, 1.5, '1', NaN, undefined, 2, 3]) {
        assert.equal(race.cross(1, checkpoint), false);
    }
    assert.equal(race.progress(1).score, 0);
    assert.equal(race.cross(1, 1), true);
    assert.equal(race.cross(1, 1), false);
    assert.equal(race.progress(1).finished, false);
    assert.equal(race.cross(1, 2), true);
    assert.equal(race.cross(1, 2), false);
    assert.equal(race.cross(1, 3), false);
    assert.deepEqual({ ...race.progress(1) }, { score: 2, finished: true });
});

test('players and overlapping races keep independent scores across removal', () => {
    const first = createRace(2);
    const second = createRace(1);
    assert.equal(first.cross(7, 1), true);
    assert.equal(first.cross(8, 2), false);
    assert.equal(second.cross(7, 1), true);
    assert.equal(first.cross(8, 1), true);
    first.remove(7);
    assert.equal(first.cross(7, 2), false);
    assert.equal(first.cross(7, 1), true);
    assert.equal(first.cross(8, 2), true);
    assert.equal(second.progress(7).finished, true);
    assert.equal(first.progress(7).finished, false);
    assert.equal(createRace(2).progress(7).score, 0);
});

test('rejects invalid course lengths', () => {
    for (const count of [0, -1, 1.5, '1', Infinity, Number.MAX_SAFE_INTEGER + 1]) {
        assert.throws(() => createRace(count), { name: 'RangeError' });
    }
});

const gate = (x = 0, radius = 1) => ({ center: [x, 0, 0], radius });

test('routes require finite XYZ centers and positive finite radii', () => {
    for (const route of [null, [], Array(1), [null], [{ center: [0, 0], radius: 1 }],
        [gate(NaN)], [gate(Infinity)], [gate(0, 0)], [gate(0, -1)],
        [gate(0, Infinity)], [gate(0, '1')]]) {
        assert.throws(() => createRouteRace(route), { name: 'RangeError' });
    }
});

test('only sampled entry counts, including the sphere boundary and elevation', () => {
    const race = createRouteRace([gate()]);
    for (const point of [[0, 0, 0], [0, 0, 0], [0, 0, 1], [0, 0, 2], [0, 0, -2]]) {
        assert.equal(race.observe(1, point), false);
    }
    assert.equal(race.observe(1, [0, 0, -1]), true);
    assert.equal(race.observe(1, [0, 0, 2]), false);
    assert.equal(race.observe(1, [0, 0, 0]), false);
    assert.deepEqual({ ...race.progress(1) }, { score: 1, finished: true });
});

test('invalid samples break continuity without erasing scores', () => {
    const race = createRouteRace([gate(), gate(5)]);
    assert.equal(race.observe(1, [5, 0, 0]), false);
    assert.equal(race.observe(1, [0, 0, 0]), true);
    for (const point of [null, [0, 0], Array(3), [0, NaN, 0], [0, 0, Infinity], ['0', 0, 0]]) {
        assert.equal(race.observe(1, [0, 0, 0]), false);
        assert.equal(race.observe(1, point), false);
        assert.equal(race.observe(1, [5, 0, 0]), false);
    }
    assert.equal(race.progress(1).score, 1);
});

test('overlapping checkpoints require a new entry in route order', () => {
    const race = createRouteRace([gate(), gate(1)]);
    assert.equal(race.observe(1, [3, 0, 0]), false);
    assert.equal(race.observe(1, [2, 0, 0]), false);
    assert.equal(race.observe(1, [1, 0, 0]), true);
    assert.equal(race.observe(1, [1, 0, 0]), false);
    assert.equal(race.observe(1, [0, 0, 0]), false);
    assert.equal(race.observe(1, [-1, 0, 0]), false);
    assert.equal(race.observe(1, [0, 0, 0]), true);
    assert.equal(race.progress(1).finished, true);
});

test('route and observation snapshots isolate players, races and reused IDs', () => {
    const route = [gate()];
    const a = createRouteRace(route);
    const b = createRouteRace(route);
    route[0].center[0] = 5;
    const point = [0, 2, 0];
    assert.equal(a.observe(1, point), false);
    point[1] = 0;
    assert.equal(a.observe(2, point), false);
    assert.equal(b.observe(1, point), false);
    assert.equal(a.observe(1, point), true);
    a.remove(1);
    assert.equal(a.progress(1).score, 0);
    assert.equal(a.observe(1, [0, 2, 0]), false);
    a.remove(1);
    assert.equal(a.observe(1, point), false);
    assert.equal(a.observe(2, [0, 2, 0]), false);
    assert.equal(a.observe(2, point), true);
    assert.equal(b.progress(1).score, 0);
});

test('successive observations can enter distinct checkpoints in order', () => {
    const race = createRouteRace([gate(), gate(8, 2)]);
    assert.equal(race.observe('1', [-2, 0, 0]), false);
    assert.equal(race.observe(1, [0, 0, 0]), false);
    assert.equal(race.observe(1, [-2, 0, 0]), false);
    assert.equal(race.observe(1, [0, 0, 0]), true);
    assert.equal(race.observe(1, [6, 0, 0]), true);
    assert.deepEqual({ ...race.progress(1) }, { score: 2, finished: true });
});

test('round admission bounds the roster and refuses duplicate IDs', () => {
    const invalid = [0, -1, 1.5, 256, Infinity, NaN, '1', undefined];
    for (const capacity of invalid) {
        assert.throws(() => createRaceRound([gate()], capacity), { name: 'RangeError' });
    }
    const round = createRaceRound([gate()], 2);
    for (const id of invalid) assert.equal(round.admit(id), null);
    const first = round.admit(1);
    assert.equal(first.observe([2, 0, 0]), false);
    assert.equal(round.admit(1), null);
    assert.ok(round.admit(255));
    assert.equal(first.observe([0, 0, 0]), true);
    assert.equal(round.admit(3), null); // Finishing does not free a slot.
    assert.equal(first.disconnect(), true);
    assert.ok(round.admit(3));
});

test('a replacement connection inherits neither points nor pending entry', () => {
    const round = createRaceRound([gate(), gate(5)], 1);
    const old = round.admit(7);
    assert.equal(old.observe([2, 0, 0]), false);
    assert.equal(old.observe([0, 0, 0]), true);
    assert.equal(old.observe([2, 0, 0]), false);
    assert.equal(old.disconnect(), true);
    const current = round.admit(7);
    assert.equal(old.progress(), null);
    assert.equal(old.disconnect(), false);
    assert.equal(old.observe([2, 0, 0]), false);
    assert.equal(current.observe([0, 0, 0]), false);
    assert.equal(current.progress().score, 0);
    assert.equal(current.observe([2, 0, 0]), false);
    assert.equal(old.observe([0, 0, 0]), false);
    assert.equal(current.observe([0, 0, 0]), true);
    assert.equal(current.observe([5, 0, 0]), true);
    assert.equal(current.progress().finished, true);
});

test('reset revokes every admission and leaves concurrent rounds alone', () => {
    const round = createRaceRound([gate()], 2);
    const other = createRaceRound([gate()], 1).admit(1);
    const winner = round.admit(1);
    const pending = round.admit(2);
    for (const entry of [winner, pending, other]) {
        assert.equal(entry.observe([2, 0, 0]), false);
    }
    assert.equal(winner.observe([0, 0, 0]), true);
    round.reset();
    const a = round.admit(1);
    const b = round.admit(2);
    assert.equal(winner.progress(), null);
    assert.equal(pending.disconnect(), false);
    assert.equal(pending.observe([0, 0, 0]), false);
    assert.deepEqual({ ...a.progress() }, { score: 0, finished: false });
    assert.equal(b.observe([0, 0, 0]), false);
    assert.equal(b.observe([2, 0, 0]), false);
    assert.equal(b.observe([0, 0, 0]), true);
    assert.equal(other.observe([0, 0, 0]), true);
    assert.equal(a.progress().score, 0);
});

test('invalid round samples break continuity but preserve earned points', () => {
    const entry = createRaceRound([gate(), gate(5)], 1).admit(7);
    assert.equal(entry.observe([2, 0, 0]), false);
    assert.equal(entry.observe([0, 0, 0]), true);
    for (const invalid of [null, [5, 0], [5, 0, 0, 0], [5, NaN, 0]]) {
        assert.equal(entry.observe([2, 0, 0]), false);
        assert.equal(entry.observe(invalid), false);
        assert.equal(entry.observe([5, 0, 0]), false);
        assert.equal(entry.progress().score, 1);
    }
    assert.equal(entry.observe([2, 0, 0]), false);
    assert.equal(entry.observe([5, 0, 0]), true);
    assert.equal(entry.progress().finished, true);
});

test('observed round ignores repeat receipts and breaks the crossing edge after a receipt gap', () => {
    const obs = new Map([[1, { bucket: 4, epoch: 'a' }]]);
    const start = runInNewContext(script + '\nstartObservedBucketRound', {
        getPlayers: () => ['1'], GetPlayerPositionObservation: id => obs.get(id)
    });
    const round = start([gate()], 1, 4);
    const put = (receiptSeq, receivedAtUs, position, ageUs = 0, epoch = 'a') => {
        obs.set(1, { bucket: 4, epoch, position, ageUs, receiptSeq, receivedAtUs });
        round.tick();
    };
    const score = () => round.standings()[0].score;
    round.tick(); // No sample, not an origin sample.
    put(1, 1000, [3, 0, 0]);
    put(1, 1000, [0, 0, 0]); // Same receipt, cannot count across repeated polls.
    assert.equal(score(), 0);
    put(2, 400000, [0, 0, 0]); // Latest report is fresh but the receipt gap is too large.
    assert.equal(score(), 0);
    put(3, 400010, [3, 0, 0]);
    put(3, 400010, [3, 0, 0], 250001); // The same report can age out.
    put(4, 400020, [0, 0, 0]);
    assert.equal(score(), 0);
    put(5, 400030, [3, 0, 0]);
    put(8, 400030, [0, 0, 0]); // Skipped receipts break continuity, even within the time bound.
    assert.equal(score(), 0);
    put(9, 400030, [3, 0, 0]);
    put(10, 400030, [0, 0, 0]); // Distinct accepted reports may share a receipt timestamp.
    assert.equal(score(), 1);
    put(11, 400040, [0, 0, 0], 0, 'rejoined');
    assert.equal(round.standings().length, 0);
    round.reset();
    assert.equal(round.standings().length, 0);
});
