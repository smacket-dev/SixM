# HTTP for server scripts

SixM v0.4. Server scripts, in Lua and JavaScript, can call web services with `PerformHttpRequest`
and serve requests with `SetHttpHandler`, as FiveM's public documentation describes them
([PerformHttpRequest](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/functions/PerformHttpRequest/),
and `SetHttpHandler` in the [server function list](https://docs.fivem.net/docs/scripting-reference/runtimes/lua/server-functions/)). This was written from those pages only.
The code is in [`crates/sixm-http`](../../crates/sixm-http) (requests and the address guard),
[`crates/sixm-lua/src/http.rs`](../../crates/sixm-lua/src/http.rs) (the natives) and
[`server/src/health.rs`](../../server/src/health.rs) (the listener). No game protocol change.

## Outgoing requests

```lua
PerformHttpRequest('https://discord.com/api/webhooks/<id>/<token>', function(status, body, headers, err)
    if status == 0 then print('not sent: ' .. err) return end
    print('Discord answered', status)
end, 'POST', '{"content":"Server started"}', { ['Content-Type'] = 'application/json' })

-- In a thread: status, body, headers, err = PerformHttpRequestAwait(url, method, data, headers, options)
```

```js
PerformHttpRequest(url, (status, body, headers, err) => { /* ... */ }, 'POST', { a: 1 }, { 'Content-Type': 'application/json' });
const [status, body] = await PerformHttpRequestAwait(url);
```

- The request runs on a worker thread. The callback runs on a later server tick, so a slow or dead
  host never holds up the server.
- `status` is the HTTP status. A 4xx or 5xx answer has no `body`; its body (or `HTTP <status>`) is
  `err` instead. `status == 0` means there was no answer, and `err` says why: refused by the
  allowlist or the address guard, timed out, unreachable, or a body over the size limit.
- `headers` holds the response headers with lowercase names; repeated ones are joined with `, `.
- `options.followLocation` (default true) follows up to 5 redirects. SixM adds `options.timeout` in
  milliseconds (default 15000, at most 30000).
- A JavaScript object as `data` is sent as JSON.
- `http://` and `https://` only, through rustls with the Mozilla root certificates. URLs with a user
  name or password are refused (send an `Authorization` header). The `Host`, `Content-Length` and
  `Transfer-Encoding` headers come from the URL and body.
- Limits: 2 MiB request bodies, 64 headers, 4 MiB response bodies (`sixm_httpMaxResponseBytes`),
  16 requests at once (`sixm_httpMaxConcurrent`) with up to 256 more queued; past that a request
  fails at once.
- When a resource stops, its waiting requests are dropped and no callback runs.

### What scripts may reach

The operator decides, with convars in `server.cfg`:

| Convar | Default | Meaning |
| --- | --- | --- |
| `sixm_httpAllowedHosts` | `*` | Host names requests may go to, separated by commas or spaces: `api.example.com` (that name), `*.discord.com` (its subdomains), `*` (any). Empty: none. |
| `sixm_httpAllowPrivate` | `false` | `true` lets scripts reach loopback, private, link-local and other non-public addresses. |
| `sixm_httpMaxConcurrent` | `16` | Requests running at once (1 to 256). |
| `sixm_httpMaxResponseBytes` | `4194304` | The largest response body (up to 64 MiB). |

```
set sixm_httpAllowedHosts "discord.com, *.discord.com, api.example.com"
```

By default SixM refuses every address that isn't on the public internet: `127.0.0.0/8`, `10/8`,
`172.16/12`, `192.168/16`, `169.254/16` (where cloud servers keep instance credentials),
`100.64/10`, `0/8`, multicast and reserved ranges, and their IPv6 counterparts (`::1`, `fc00::/7`,
`fe80::/10`, ...), including IPv4 addresses hidden inside IPv6 ones (mapped, NAT64, 6to4, Teredo).
The guard checks every address a name resolves to and then connects only to those addresses, so a
name that resolves differently a second time or a redirect to an internal address is refused too.
SixM's Lua has no `json` library yet, so these examples write JSON by hand; JavaScript has `JSON`.

Odd spellings of addresses (`2130706433`, `0x7f.1`) are resolved first and refused like the address
they mean.

Scripts can't change these convars: `ExecuteCommand('set sixm_http...')` is refused. As in FiveM,
resources are code the operator chose to run; the allowlist limits mistakes and limits where a
compromised resource can send data, not what a resource can do on the server itself.

## Serving requests

```lua
SetHttpHandler(function(req, res)
    if req.path == '/players' then
        res.writeHead(200, { ['Content-Type'] = 'application/json' })
        res.send('{"players":' .. #GetPlayers() .. '}')
        return
    end
    res.writeHead(404)
    res.send('not found')
end)
```

Requests to `http://127.0.0.1:<health_port>/<resource>/...` reach that resource's handler, with
`req.path` the part after `/<resource>` (with the query string). This is off by default. Turn it on
in `sixm-server.toml`:

```toml
health_port = 30121
http_handlers = true
```

- The listener is the [health endpoint's](monitoring.md#health-endpoint): it answers this machine
  only, and refuses requests whose `Host` isn't `127.0.0.1`, `localhost` or `[::1]` (so a web page
  can't reach it through DNS rebinding). To publish an endpoint, put a
  [reverse proxy](#behind-a-reverse-proxy) in front.
- `req`: `method`, `path`, `headers`, `address`, `body` and `setDataHandler(cb)` (calls `cb` with the
  body on the next tick, as FiveM does). `res`: `writeHead(status, headers)`, `setHeader`,
  `setStatus`, `write(data)`, `send(data)` (also `end`). Nothing is sent until `send`.
- Request bodies need a `Content-Length` (chunked uploads get 411) and may be up to 1 MiB (413).
  Answers may be up to 8 MiB.
- A handler has 30 seconds to answer, then the listener answers 504. A resource without a handler
  gets 404. Stopping a resource answers its waiting requests 503 and removes its handler.
- Up to 32 connections are served at once; a slow handler never delays `/health`.
- `SetHttpHandler(nil)` closes the route for new requests (404). Requests already
  handed to the handler can still finish normally. Registering a new function
  reopens the route and calls that function once per incoming request.

### Behind a reverse proxy

This is about scripts' own endpoints. For players' downloads and the game port, see [proxies and download mirrors](proxies.md).

A proxy such as [Caddy](https://caddyserver.com/docs/) or nginx on the server's machine gives an endpoint a public
name and HTTPS. It has to send `Host: localhost`, or the listener refuses the request with 403. Pass on only the
resources you mean to publish: the same port serves `/health` and `/metrics`.

```caddyfile
# Caddyfile. Caddy gets the certificate for the name by itself.
hooks.example.com {
	handle /shop/* {
		reverse_proxy 127.0.0.1:30121 {
			header_up Host localhost
		}
	}
	handle {
		respond "not found" 404
	}
}
```

```nginx
location /shop/ {
    proxy_pass http://127.0.0.1:30121;
    proxy_set_header Host localhost;
    proxy_set_header X-Forwarded-For $remote_addr;
}
```

- `req.address` is the proxy's address. The caller's is in `req.headers['X-Forwarded-For']`. Trust it only because your
  proxy is the only way in.
- Anyone can call a public endpoint. Check a secret the sender knows, such as a header, before acting on a request.
- While the server restarts, the proxy answers 502. Webhook senders usually try again; your own callers should too.

## Testing

`cargo test -p sixm-http` (address guard, allowlist, redirects, timeouts, oversized bodies,
concurrency cap), `cargo test -p sixm-lua --test http` (Lua and JavaScript, handlers, cleanup on
stop, scripts faking the runtime's events), `cargo test -p revived-server health` (listener) and
`cargo test -p revived-server --test session http` (the whole path through a live server).
Outgoing requests are tested against local servers, not the internet.


### Optional synthetic race result smoke

```sh
cargo test --locked --offline -p revived-server --test session http::completed_synthetic_race_posts_one_local_http_result -- --exact
```

This test starts two temporary resources and an ephemeral `127.0.0.1` listener. A synthetic
participant completes two checkpoints through the stock server race scorer. A test-only script
posts only the checkpoint count and completion flag to that listener, with redirects disabled.
The fixture uses the existing loopback HTTP opt-in only in its own temporary runtime; don't
copy that opt-in to a production configuration. It checks zero attempts or receipts before
completion, one valid POST and a 201 response, and no duplicates over bounded repeat polls.
This is one local delivery in a synthetic run, not an exactly-once guarantee or game acceptance.

### Optional loopback reverse-proxy smoke

With Python 3, a local Caddy executable, and the project's built server:

```sh
cargo build --locked -p revived-server
python3 tools/sixm/Test-HttpReverseProxy.py --server target/debug/revived-server --caddy /path/to/caddy
```

The fixture starts only its own Caddy and SixM server in scratch. Both TCP listeners use
`127.0.0.1`; Caddy's admin API and automatic HTTPS are disabled, and the test routes only the
two synthetic resource paths. It verifies a Lua GET, an echoed POST (201, custom response header,
unchanged query and body), a 404 from a running resource that did not register a handler, removal
of the handler on resource stop, and a 404 after a clean restart with `http_handlers = false`.
Each server instance must exit cleanly after `quit`. The fixture does not download or install tools.

Verified on Linux with the scoped server built from `ed74693157cf2422e5b863a2c5644c23e9093a7c` and Caddy 2.10.2.
This is loopback HTTP only. It does not verify a public deployment, HTTPS, a Discord webhook,
an outgoing third-party service, or any Windows/game behavior.
