# Node.js modules for server scripts

Server JavaScript has `require`, for a resource's own files, JSON, packages in its `node_modules`, and SixM's own versions of the Node.js
modules that resources use most. The engine is still [QuickJS-ng](scripting.md#javascript), not Node.js, with the same limits on time and
memory. Written from Node.js's public [documentation](https://nodejs.org/api/); no code of Node.js is used. Client scripts have no
`require`. Not verified in game.

```js
const fs = require('fs/promises');
const { randomUUID } = require('crypto');
const dayjs = require('dayjs');           // resources/shop/node_modules/dayjs
const prices = require('./data/prices.json');

RegisterCommand('receipt', async () => {
    await fs.writeFile(`data/${randomUUID()}.txt`, dayjs().format());
}, true);
```

## Packages

Install them yourself, in the resource's folder, before the server starts: `npm install --ignore-scripts dayjs`. SixM never downloads packages
and never runs their install scripts. A package can do whatever the resource can, so look at what you add.

- **Finding modules.** `./file`, `../file` and full paths inside the resource; `name` and `@scope/name` in the `node_modules` of the
  module's folder and those above it, up to the resource's own. `package.json`'s `main`, `exports` (with `node`, `require` and
  `default`), `imports`, `index.js`, `.js` and `.json` work as in Node.js.
- **In a script of the manifest**, paths start at the resource's folder. While the script starts, its own folder is tried next.
- **CommonJS only.** An ES module gives `ERR_REQUIRE_ESM`, and `import` doesn't load files. Most packages come in both forms. Bundle the others,
  for example with `esbuild --bundle --format=cjs --platform=node`.
- **No native add-ons** (`.node` files): `ERR_DLOPEN_FAILED`.
- A module is loaded once. Restarting the resource loads it again. Loading counts against the 2 seconds a script file has to start.
- Another resource's modules can't be required. Offer them with `exports`.

## Built-in modules

With or without `node:` in front.

| Module | What works |
| --- | --- |
| `assert`, `buffer`, `events`, `path`, `querystring`, `string_decoder`, `timers`, `url`, `util`, `punycode` | The documented functions, with small gaps. `util.inspect` can't show a promise's state, and `buffer` has no `Blob` |
| `fs`, `fs/promises` | [Files](#files) |
| `crypto` | Hashes (`md5`, `sha1`, `sha224`, `sha256`, `sha384`, `sha512`, `sha512-256`), HMAC, `randomBytes`, `randomInt`, `randomUUID`, `randomFill`, `timingSafeEqual`, secret keys. No ciphers, signatures or password hashing: they say so when called |
| `http`, `https` | [Requests](#http) |
| `stream` | Readable, Writable, Duplex, Transform, PassThrough, `pipeline`, `finished`. No web streams |
| `process` | `cwd` (the resource's folder), `nextTick`, `hrtime`, `platform`, `stdout` and `stderr` (the server's log). `version` is `v16.0.0`, the oldest version FiveM's servers run. `env` is empty, and `exit` and `chdir` are refused |
| `os` | Answers without telling about the machine |
| `module`, `perf_hooks`, `tty` | `createRequire` and `builtinModules`, `performance`, `isatty` |
| `net`, `tls`, `dns`, `dgram`, `http2`, `zlib` | Load, since many packages ask for them without need. Their functions throw `ERR_SIXM_UNSUPPORTED`, apart from `net.isIP` |
| `child_process`, `cluster`, `worker_threads` | Refused with `ERR_SIXM_UNSUPPORTED_MODULE`: a script can't start programs. FiveM's `add_unsafe_child_process_permission` and `add_unsafe_worker_permission` change nothing |

The globals `Buffer`, `process`, `URL`, `URLSearchParams`, `TextEncoder`, `TextDecoder`, `atob`, `btoa` and `crypto` (random values) are there too.
`setTimeout` gives a number to a manifest's script, as before, and an object with `unref` to a module. `Intl` and `fetch` are missing.

A Buffer (or any `Uint8Array`) passed to an export, an event or a native arrives as a string of bytes.

## Files

`fs` follows the [rules for files](files.md): this resource's folder, others only with the owner's permission, and limits on speed and size.
Relative paths start at the resource's folder. The functions that end in `Sync`, those with a callback, the promises, file handles and streams are
there. The work itself is done at once on the server's thread in all of them, and the answer comes after the code that asked.
`watch`, links and `chown` throw `ERR_SIXM_UNSUPPORTED`; `chmod` and `utimes` change nothing.

## HTTP

`http.request`, `http.get` and the same in `https` send requests the way [`PerformHttpRequest`](http.md) does. The owner's
`sixm_httpAllowedHosts`, the refusal of private addresses, the number of requests at once and the limits on size and time hold for packages too.
Redirects aren't followed, as in Node.js. The body is sent and received as a whole. Servers are asked for uncompressed answers.

`http.createServer` throws: a script can't open a port of its own. Use [`SetHttpHandler`](http.md).

## Packages that were tried

On 2026-12-27, on Linux, each in a server resource with the normal limits, with a short piece of code that uses its main functions
([versions and results](evidence/2026-12-27-node-packages.md)).

- **Work:** ajv, async, axios, bcryptjs, bluebird, chalk 4, colors, csv-parse, date-fns, dayjs, debug, decimal.js, discord-webhook-node,
  dotenv, eventemitter3, form-data, fs-extra, glob 7, handlebars, iconv-lite, immer, ini, joi, js-yaml, jsonwebtoken (HS256), lodash,
  marked 4, moment, ms, mustache, nanoid 3, node-fetch 2, qs, rxjs, semver, underscore, uuid 9, validator, winston, xml2js (with sax 1),
  zod.
- **Load, but can't connect:** mysql2 (use [oxmysql](database.md)) and ws.
- **Don't work:** better-sqlite3 (native add-on), discord.js (WebSockets and undici), express (a server of its own), luxon (`Intl`).

## Typings

[`node.d.ts`](../../crates/sixm-js/types/node.d.ts) declares what is here. Name it beside `server.d.ts` in `tsconfig.json`, or
use `@types/node` instead, which also declares what SixM doesn't have.

Code: [`node.rs`](../../crates/sixm-js/src/node.rs) and [`node/`](../../crates/sixm-js/src/node). Tests: `cargo test -p sixm-lua --test node`.
