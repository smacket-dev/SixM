// SixM's `assert`, from nodejs.org/api/assert.html.
const { inspect, equal: same } = require('util');

class AssertionError extends Error {
    constructor({ message, actual, expected, operator, stackStartFn } = {}) {
        super(message !== undefined ? String(message) : `${inspect(actual)} ${operator} ${inspect(expected)}`);
        this.name = 'AssertionError';
        this.code = 'ERR_ASSERTION';
        this.generatedMessage = message === undefined;
        this.actual = actual;
        this.expected = expected;
        this.operator = operator;
        if (stackStartFn && Error.captureStackTrace) Error.captureStackTrace(this, stackStartFn);
    }
}
const fail = (message, actual, expected, operator, from) => {
    if (message instanceof Error) throw message;
    throw new AssertionError({ message, actual, expected, operator, stackStartFn: from });
};
const assert = (...args) => ok(...args);
function ok(value, message) {
    if (!value) fail(arguments.length === 0 ? 'No value argument passed to `assert.ok()`' : message === undefined ? 'The expression evaluated to a falsy value' : message, value, true, '==', ok);
}
const compare = (test, operator, text) => function check(a, b, message) {
    if (!test(a, b)) fail(message === undefined ? `${text}:\n\n${inspect(a)}\n\n${inspect(b)}\n` : message, a, b, operator, check);
};
const looseEqual = (a, b) => a == b || (a !== a && b !== b); // eslint-disable-line eqeqeq

// Whether a thrown value is what `throws` was told to expect.
const expected = (error, want, message, from) => {
    if (want === undefined) return;
    if (typeof want === 'function') {
        if (want.prototype !== undefined && error instanceof want) return;
        if (Error.isPrototypeOf(want)) throw error;
        if (want.call({}, error) !== true) fail(message === undefined ? 'The validation function is expected to return "true"' : message, error, want, 'throws', from);
        return;
    }
    if (want instanceof RegExp) {
        if (!want.test(String(error))) fail(message === undefined ? `The input did not match the regular expression ${want}. Input:\n\n${inspect(String(error))}\n` : message, error, want, 'throws', from);
        return;
    }
    const keys = Object.keys(want);
    if (want instanceof Error) keys.push('name', 'message');
    for (const k of keys) {
        if (want[k] instanceof RegExp && typeof error[k] === 'string' ? want[k].test(error[k]) : same(error[k], want[k], true)) continue;
        fail(message === undefined ? `Expected values to be strictly equal in ${k}:\n\n${inspect(error[k])}\n\n${inspect(want[k])}\n` : message, error, want, 'throws', from);
    }
};
const split = (want, message) => (typeof want === 'string' ? [undefined, want] : [want, message]);
const attempt = (fn) => {
    if (typeof fn !== 'function') throw H.error(TypeError, 'ERR_INVALID_ARG_TYPE', 'The "fn" argument must be of type function');
    try {
        fn();
    } catch (error) {
        return { error };
    }
    return null;
};
const waited = async (p) => {
    try {
        await (typeof p === 'function' ? p() : p);
    } catch (error) {
        return { error };
    }
    return null;
};
const missing = (what, want, message, from) => fail(`Missing expected ${what}${want && want.name ? ` (${want.name})` : ''}${message ? `: ${message}` : '.'}`, undefined, want, 'throws', from);
const unwanted = (what, e, message, from) => fail(`Got unwanted ${what}${message ? `: ${message}` : '.'}\nActual message: "${e.error && e.error.message}"`, e.error, undefined, 'doesNotThrow', from);

Object.assign(assert, {
    ok, AssertionError,
    fail: (message = 'Failed') => fail(message, undefined, undefined, 'fail', assert.fail),
    equal: compare(looseEqual, '==', 'Expected values to be loosely equal'),
    notEqual: compare((a, b) => !looseEqual(a, b), '!=', 'Expected "actual" to be loosely unequal to'),
    strictEqual: compare(Object.is, 'strictEqual', 'Expected values to be strictly equal'),
    notStrictEqual: compare((a, b) => !Object.is(a, b), 'notStrictEqual', 'Expected "actual" to be strictly unequal to'),
    deepEqual: compare((a, b) => same(a, b, false), 'deepEqual', 'Expected values to be loosely deep-equal'),
    notDeepEqual: compare((a, b) => !same(a, b, false), 'notDeepEqual', 'Expected "actual" not to be loosely deep-equal to'),
    deepStrictEqual: compare((a, b) => same(a, b, true), 'deepStrictEqual', 'Expected values to be strictly deep-equal'),
    notDeepStrictEqual: compare((a, b) => !same(a, b, true), 'notDeepStrictEqual', 'Expected "actual" not to be strictly deep-equal to'),
    match(text, re, message) {
        if (typeof text !== 'string' || !re.test(text)) fail(message === undefined ? `The input did not match the regular expression ${re}. Input:\n\n${inspect(text)}\n` : message, text, re, 'match', assert.match);
    },
    doesNotMatch(text, re, message) {
        if (typeof text === 'string' && re.test(text)) fail(message === undefined ? `The input was expected to not match the regular expression ${re}. Input:\n\n${inspect(text)}\n` : message, text, re, 'doesNotMatch', assert.doesNotMatch);
    },
    throws(fn, want, message) {
        [want, message] = split(want, message);
        const e = attempt(fn);
        if (!e) missing('exception', want, message, assert.throws);
        expected(e.error, want, message, assert.throws);
    },
    doesNotThrow(fn, want, message) {
        const e = attempt(fn);
        if (e) unwanted('exception', e, split(want, message)[1], assert.doesNotThrow);
    },
    async rejects(p, want, message) {
        [want, message] = split(want, message);
        const e = await waited(p);
        if (!e) missing('rejection', want, message, assert.rejects);
        expected(e.error, want, message, assert.rejects);
    },
    async doesNotReject(p, want, message) {
        const e = await waited(p);
        if (e) unwanted('rejection', e, split(want, message)[1], assert.doesNotReject);
    },
    ifError(value) {
        if (value !== null && value !== undefined) fail(`ifError got unwanted exception: ${value && value.message ? value.message : inspect(value)}`, value, null, 'ifError', assert.ifError);
    },
});
assert.strict = Object.assign((...args) => ok(...args), assert, {
    equal: assert.strictEqual, notEqual: assert.notStrictEqual, deepEqual: assert.deepStrictEqual, notDeepEqual: assert.notDeepStrictEqual,
});
assert.strict.strict = assert.strict;
module.exports = assert;
