# Screenshots and crash reports

SixM v0.6. Moderators can ask a player's game for a screenshot, and players can choose to send crash reports to
the server they join. No protocol change: requests travel as SixM's own network events (names starting
`__sixm_internal:`, which scripts can't register, trigger or send) and pictures and reports as one HTTP upload each
to the server's [asset port](assets.md) (TCP, the game's port number).

Written from FiveM's public behaviour only: FiveM servers usually take screenshots with a resource
(screenshot-basic) and upload them wherever the resource says. SixM builds it in, keeps files on the server's own
disk, tells the player, and audits every step.

## Taking a screenshot

Any of these asks the player's game:

- the server console or an allowed player: `screenshot <server ID> [reason]` (ACE `command.screenshot`);
- the [dashboard](dashboard.md): Players > Screenshot (hosts and moderators, `command.screenshot`);
- the [in-game admin menu](admin-menu.md): a player > Screenshot (`adminmenu.screenshot`, moderators and up).

What happens:

1. The server issues a one-time upload ticket for that player's address, valid for 30 seconds, and sends the
   player's game the request with the reason.
2. The game shows the player a chat line and a feed notice at once: *A server moderator took a screenshot of
   your screen: <reason>*. The notice is shown even when the capture then fails.
3. The game copies its window from the screen (windowed and borderless; SixM's overlay is in it, as the player
   sees it), scales it to at most 1280 pixels wide and encodes a JPEG under the server's size limit. A capture that
   comes back black (exclusive full screen, a minimised game) isn't sent: the game says why instead.
4. The server checks the upload is a JPEG of the allowed size for that ticket and keeps it in `screenshots/` as
   `<time>-<id>.jpg`, with `<time>-<id>.txt` beside it: the player's name and `sixm:` identifier, who asked, the
   reason, the time and the size.
5. The dashboard's Screenshots page lists them; View opens one.

One request per player every 5 seconds. A request ends without a picture when the player's game can't capture,
the player leaves, the upload is refused (too big, not a JPEG, the wrong address) or 30 seconds pass; each is
logged and audited as failed.

### Retention

`server.toml`:

```toml
screenshot_keep = 200       # newest kept
screenshot_days = 30        # older ones are deleted (0 = no age limit)
screenshot_total_mib = 512  # the kept ones use at most this much disk
screenshot_max_kib = 2048   # largest picture a game may send (64 to 16384)
```

Retention runs each time a screenshot arrives, oldest first, and removes the `.txt` with its picture.

## Crash reports

When the game client panics, or a fault nobody handles happens in the game, SixM writes a report next to its DLL
in `sixm-crash-reports\` (the newest 10 are kept). A panic report has the message, its place in SixM's source, the
thread and a backtrace; a fault report has the exception code and the module and offset it happened in. Both end
with the recent actions that led up to the crash: the last 32 lines of SixM's log (joins, resource starts and
stops, script errors, uploads), each cut to 200 bytes.

Before a report is written it is redacted: file paths (only a file name is kept), IP addresses, memory addresses,
long hex values (identifiers, keys), values after words like `token=` or `password:`, long token-like strings and
e-mail addresses are removed. The server redacts what it receives again.

Nothing is sent unless the player agrees. `sixm.toml`:

```toml
crash_reports = "ask"   # ask (default), always or never; SIXM_CRASH_REPORTS overrides it
```

- `ask`: on joining a server, a player with unsent reports sees how many there are and types
  `/sixm_crash send` to share them with that server's admins, `/sixm_crash show` to read a summary first, or
  `/sixm_crash delete`.
- `always`: they're offered at once on joining.
- `never`: nothing is said or sent.

A server takes up to 3 reports per player per session, 32 KiB each, as plain text, and keeps them in
`crash-reports/clients/` (newest `client_crash_keep`, default 100). The dashboard's Crash reports page shows them
to hosts only. A sent report stays on the player's PC marked `.sent.txt` and isn't offered again.

## Audit

Every request, arrival, refusal and timeout is a server log line and an audit record (`sixm-audit.log`, the
dashboard's Audit page). Opening a screenshot or a crash report on the dashboard is audited too.

```
1766214000	kim (dashboard)	screenshot	ok	asked #3 "Sam" (sixm:<hex>): wall hack
1766214001	kim (dashboard)	screenshot	ok	#3 "Sam": 1766214001-3.jpg (184 KiB) kept in screenshots/
1766214060	kim	view screenshot	ok	1766214001-3.jpg
```

## Limits and safety

- Upload tickets are random 128-bit tokens, work once, only from the player's address, only for their type
  (`image/jpeg` or `text/plain`) and size, and end when the player leaves. A body without a length, too big or
  of another type uses the ticket up and is refused.
- Server scripts can't send SixM's own event names to players, and client scripts never see them.
- Files stay in the server's folder; nothing is sent anywhere else. Delete `screenshots/` to remove them all.
- The game client never reads game memory to capture; it copies its window from the screen with GDI.

## Tests

- `crates/sixm-assets/src/upload.rs`: one body per ticket, type and size limits, address binding, expiry,
  revocation, uploads beside downloads.
- `crates/sixm-crash`: redaction of paths, secrets, tokens and mail; report folders, pending and sent reports.
- `crates/sixm-lua-client/src/captures.rs`: scaling, JPEG size limits, black frames, consent parsing.
- `server/src/captures.rs`: retention by count, age and size; only SixM's file names are served.
- `server/src/dashboard/tests.rs`: moderators ask for and view screenshots, hosts only see crash reports, ACE deny.
- `server/tests/session/captures.rs`: a console screenshot reaching a mock game over the encoded wire, the notice,
  the JPEG over real TCP, its record and audit; a game that can't capture; a player who leaves; spacing; retention;
  crash reports with each consent setting, redacted on arrival.

Not verified in game: the GDI capture and the fault handler are checked only by a Windows cross-build.
