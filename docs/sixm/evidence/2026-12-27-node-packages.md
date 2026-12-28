# npm packages in server JavaScript, 2026-12-27

47 packages were installed from the npm registry with `npm install --ignore-scripts` into a scratch resource outside the repository. A release
build of the script runtime then started that resource once for each, with the server's normal limits (64 MiB, 2 s for a
file, 250 ms afterwards). Linux x64, no game and no players. The HTTP packages talked to a small local web server, with private addresses allowed for
the test. The packages aren't in the repository. "Start" is the time until the resource had started, with the package loaded.

| Package | Result | Start |
| --- | --- | --- |
| ajv 8.21.0 | Compile a schema and validate | 83 ms |
| async 3.2.6 | `mapLimit` | 11 ms |
| axios 1.23.0 | GET, POST of JSON, a 404, a redirect, a refused connection | 121 ms |
| bcryptjs 3.0.3 | Hash and compare, cost 4 | 11 ms |
| better-sqlite3 13.2.0 | No: native add-on | 16 ms |
| bluebird 3.7.2 | `map` | 29 ms |
| chalk 4.1.2 | Text without colors, as the log is no terminal | 8 ms |
| colors 1.4.0 | Text without colors | 16 ms |
| csv-parse 7.0.3 | Sync and callback | 15 ms |
| date-fns 4.4.0 | `format` | 114 ms |
| dayjs 1.11.23 | Parse, add, format | 11 ms |
| debug 4.4.3 | Logs | 13 ms |
| decimal.js 10.6.0 | Add | 10 ms |
| discord-webhook-node 1.1.8 | `send` | 54 ms |
| discord.js 14.29.0 | No: needs `diagnostics_channel` and WebSockets | 25 ms |
| dotenv 18.0.10 | Reads the resource's own `.env` | 12 ms |
| eventemitter3 5.0.4 | `on`, `emit` | 5 ms |
| express 5.3.0 | No: it doesn't load, and needs a port of its own | 14 ms |
| form-data 4.0.7 | A field and a file stream, submitted | 33 ms |
| fs-extra 11.4.1 | `outputJson`, `copySync`, `move`, `readJson`, `remove`, `emptyDirSync` | 35 ms |
| glob 7.2.3 | `sync` and callback | 22 ms |
| handlebars 4.7.10 | Compile and render | 40 ms |
| iconv-lite 0.7.3 | Encode windows-1252 | 18 ms |
| immer 11.2.26 | `produce` | 10 ms |
| ini 7.0.0 | Parse | 9 ms |
| joi 18.3.2 | Validate | 75 ms |
| js-yaml 5.6.1 | Load and dump | 13 ms |
| jsonwebtoken 9.0.3 | Sign and verify HS256 | 48 ms |
| lodash 4.18.1 | `chunk`, `camelCase`, `groupBy` | 31 ms |
| luxon 3.7.2 | No: `Intl is not defined` | 14 ms |
| marked 4.3.0 | Parse | 10 ms |
| moment 2.31.0 | Parse, add, format | 24 ms |
| ms 2.1.3 | Parse | 4 ms |
| mustache 4.2.0 | Render | 6 ms |
| mysql2 3.27.0 | Loads. Can't connect: no sockets | 82 ms |
| nanoid 3.3.20 | An id | 12 ms |
| node-fetch 2.7.0 | POST of JSON, a refused connection | 31 ms |
| qs 6.17.2 | `stringify` | 31 ms |
| rxjs 7.8.2 | `of`, `map`, `lastValueFrom` | 122 ms |
| semver 7.8.6 | `satisfies` | 26 ms |
| underscore 1.13.9 | `uniq` | 9 ms |
| uuid 9.0.1 | v1, v4, v5 | 24 ms |
| validator 13.15.35 | `isEmail` | 59 ms |
| winston 3.19.0 | Console and file transports | 76 ms |
| ws 8.23.4 | Loads. Can't connect: no sockets | 21 ms |
| xml2js 0.6.2 | Parse, with sax 1.8.1. With sax 2 it needs web streams and fails | 43 ms |
| zod 4.6.7 | `safeParse` | 82 ms |

41 of 47 work, 2 load without being able to connect, and 4 don't load or run. Not verified in game.
