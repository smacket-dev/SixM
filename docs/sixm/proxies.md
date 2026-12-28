# Proxies and download mirrors

Three things, each useful on its own, for owners who want their server's address hidden or its downloads fast:

| You want | Use |
| --- | --- |
| Players' files from a cache or another machine | [A download mirror](#download-mirrors) |
| Files over HTTPS under your own name | [A web proxy](#a-web-proxy) |
| Nobody to learn the server's address | A web proxy and [the forwarder](#the-game-port), both |

It answers to the names of FiveM's [proxy setup](https://docs.fivem.net/docs/server-manual/proxy-setup/) and
[server commands](https://docs.fivem.net/docs/server-manual/server-commands/), and was written from those public pages. To be reachable from
behind a home router, see [hosting](hosting.md) instead. For scripts' own web pages, see
[HTTP handlers](http.md#behind-a-reverse-proxy).

Checked with real programs on Linux ([results](evidence/2026-12-28-proxies.md)). Not verified in game.

## Download mirrors

In `server.cfg`, or typed into the console at any time:

```cfg
# Every resource's files:
fileserver_add ".*" "https://files.example.com/sixm"
# Or some resources', from another place:
fileserver_add "cars|maps-.*" "https://cars.example.com"
```

| Command | What it does |
| --- | --- |
| `fileserver_add <resources> <address>` | Adds a mirror for the resources whose whole name fits the regular expression. Several may fit: they are asked in the order they were added. At most 16. |
| `fileserver_remove <resources> [address]` | Removes those added with exactly this expression. |
| `fileserver_list` | Shows them. |

Only the console, `server.cfg` and the dashboard's console may use them.

**A mirror isn't trusted.** The server tells players each file's size and SHA-256 in a list it signs. A file from a mirror is either exactly
that file or thrown away. Whatever a mirror doesn't have, sends wrong or sends too slowly comes from the server:

- One that sent a wrong file isn't asked again until the player joins anew.
- One that doesn't answer, breaks off, lacks 8 files, stays under 16 KiB a second for 10 seconds or takes over 2 seconds for each of 3 small
  files isn't asked for 5 minutes.
- The player's log names the mirror and the reason (`assets: the mirror ... isn't used ...`).

A mirror sees the player's address and which file they ask for, by its SHA-256. It gets no name, password, key or list. Mirrors on `localhost`
or a private network work only for players who reach the server itself on such an address.

### What to put there

A file is at `<address>/<sha256>`. Either:

- **A cache in front of the server** needs no copying. Its address is `https://<your proxy>/sixm/assets/v1/blob`, and the
  [nginx example](#nginx) keeps the files. It fills itself with each file's first download.
- **A folder** on any web server or file host, with every file under its SHA-256 as its name. The folder `blobs` in a player's
  `sixm-cache\assets` has that form: join once, copy it up. After a change copy the new files too. Until then players get them from
  the server.

Scripts' own code always comes over the game's encrypted connection, never from a mirror.

## A web proxy

A proxy such as Caddy or nginx passes on the server's TCP port, for files, players' screenshots and the
[public pages](server-info.md). Tell players where it is in `sixm-server.toml`:

```toml
files_address = "https://files.example.com"
```

The server says so in its first, signed answer to every game, so nobody else can send players elsewhere. Games connect to that address for all
files. Empty means the game's own address and port. (FiveM's `sv_endpoints` and connect proxies do this; SixM's console says so
when you set them.)

Tell the server who its proxies are in `server.cfg`:

| Setting | Default | What it does |
| --- | --- | --- |
| `sv_proxyIPRanges` | `127.0.0.0/8 ::1` | Addresses and ranges, separated by spaces, whose `X-Real-IP` and `X-Forwarded-For` are believed, and whose [forwarded game packets](#the-game-port) are taken (only once you set it) |
| `sv_httpFileServerProxyOnly` | `false` | `true`: files only through those proxies. Anyone else gets 403 |

FiveM trusts every private network by default. SixM trusts this machine only, so that nobody on the same home or hosting network can pass for
another player. **Name only machines you run**, as narrowly as you can: whoever is in the list can claim any address.
Does a plain TCP tunnel such as `ssh -R` end on the server's machine? Then players' requests come from this machine with headers they
wrote themselves. Set `sv_proxyIPRanges ""` to believe nobody.

With that, limits and `sv_requestParanoia` go by players' own addresses. A request from someone else keeps the address it came from,
whatever it claims. When a trusted proxy's two headers name different addresses the request is refused and the server's log says so: the proxy
then passes on a header the caller wrote. Both examples set them right.

### Caddy

```caddyfile
# Caddyfile. Caddy gets the certificate for the name by itself.
files.example.com {
	reverse_proxy 10.77.0.2:7777 {
		header_up X-Real-IP {remote_host}
	}
}
```

### nginx

With a cache, so it is a [mirror](#download-mirrors) too. `10.77.0.2` is the game server.

```nginx
proxy_cache_path /var/cache/nginx/sixm keys_zone=sixm:10m max_size=20g inactive=30d use_temp_path=off;

server {
    listen 443 ssl;
    server_name files.example.com;
    ssl_certificate /etc/ssl/files.example.com.pem;
    ssl_certificate_key /etc/ssl/files.example.com.key;
    client_max_body_size 16m;                         # players' screenshots

    location / {
        proxy_pass http://10.77.0.2:7777;
        proxy_set_header Host $host;
        proxy_set_header X-Real-IP $remote_addr;
        proxy_set_header X-Forwarded-For $remote_addr;
    }

    # Files never change under their name, so they can stay for good.
    location /sixm/assets/v1/blob/ {
        proxy_pass http://10.77.0.2:7777;
        proxy_cache sixm;
        proxy_cache_key $uri;
        proxy_cache_valid 200 30d;
        proxy_cache_lock on;                          # many players at once fetch a file once
        proxy_ignore_headers Cache-Control;
        proxy_set_header Range "";                    # keep whole files only
        proxy_set_header X-Real-IP "";                # the cache asks for itself
        proxy_set_header X-Forwarded-For "";
    }
}
```

With `files_address` set to this proxy, players use the cache already. Add it with `fileserver_add` only when it is not at `files_address`.

Another proxy in front of yours (a CDN) hides players from yours. Set yours to take the player's address from what the CDN sends, and
only from the CDN's ranges.

## The game port

The game speaks UDP, which a web proxy doesn't pass on. `sixm-relay`, which comes with the server, has a second job for that. On the
machine players connect to:

```sh
sixm-relay forward --listen 0.0.0.0:7777 --to 10.77.0.2:7777
```

It prints the address the server will see. Put that in `server.cfg` on the server:

```cfg
set sv_proxyIPRanges "10.77.0.1"
```

Players join the forwarder's address. It puts a short header with the player's address before each packet, so `status`, `ip:` bans and join limits
work as without it. The server takes such packets only from the addresses in `sv_proxyIPRanges`, and from nobody until you set it. What a
player sends to the forwarder can't pass for one. The
forwarder can't read or change what it carries: the connection stays [encrypted](server-identity.md) between player and server.

**Don't use a plain UDP proxy** such as nginx's `stream` or `socat`. Every player would have the proxy's address: one ban would hold them
all, the limits for one address would throttle them together, and on the same machine they would count as local, also to the
[remote console](console.md#remote-console).

The header has the layout of Cloudflare's Simple Proxy Protocol, but only `sixm-relay` was tried with it. Whether Cloudflare Spectrum works is untested.

## Hiding the server's address

1. Run the web proxy and the forwarder on another machine. Set `files_address` and `sv_proxyIPRanges` as above.
2. Close the server's own port, UDP and TCP, to everyone but that machine. Better still, connect the two with a private network
   and set `bind` to the server's address in it.
3. Set `sv_httpFileServerProxyOnly true`, in case the firewall is ever opened.
4. Leave `directory` empty. The [directory](directory.md) lists the address the server calls from. Leave `relay` and `upnp` off too.
5. A server whose address was public before can still be found under it. Move it to a new one.

Scripts that make HTTP requests show the server's address to whoever answers, and so do webhooks.

## Trying it on one machine

```sh
cargo build -p revived-server -p revived-bot -p sixm-relay
sudo python3 tools/sixm/Test-ReverseProxy.py --server target/debug/revived-server --bot target/debug/revived-bot --relay target/debug/sixm-relay
```

It needs Linux, root, Caddy and nginx. It builds a small network inside the computer with the two configurations above, a server that players can't reach,
and mirrors that lie, crawl, break off and don't exist.

For a certificate of your own making, set `SIXM_TLS_CA` to a PEM file with its authority where the game or the bot runs. It adds to the usual
ones.

## To check in game

- Files, add-ons through the launcher, and a moderation screenshot with `files_address` set.
- Joining through the forwarder on another PC, and the address in `status`.
- The download progress on the loading screen while a mirror fails.
