# Running a dedicated server

From a downloaded release to players joining, on Windows or Linux. You need no source code, no game and no
developer tools on the server, only the release archive. To host from your own PC with buttons instead, use the
launcher's **Host** page.

A server needs about 50 MB of memory for a small session and little CPU ([capacity](CAPACITY.md)). Upload matters
most: about 4 Mbit/s for 16 players in one place and 16 Mbit/s for 48 ([table](CAPACITY.md#what-uplink-each-size-needs)).

## 1. Download and unpack

Get the newest archive from the [releases page](https://github.com/smacket-dev/SixM/releases):

- **Windows**: `SixM-<version>.zip`. The server is in its `server` folder. The rest is for players.
- **Linux** (x86-64, glibc 2.36 or newer: Debian 12, Ubuntu 24.04 and later): `SixM-<version>-linux-x86_64.zip`.

Compare the file's SHA-256 with the one in the release notes (`Get-FileHash <file>` in PowerShell, `sha256sum <file>`
on Linux). Everyone who joins needs the same SixM version as the server.

Keep the program and your server's own files apart, so that a new version never touches your files:

```powershell
# Windows, in PowerShell as administrator
Expand-Archive .\SixM-<version>.zip C:\SixM
Rename-Item C:\SixM\SixM-<version> program
mkdir C:\SixM\data
cd C:\SixM\data
```

```sh
# Linux
sudo useradd --system --create-home --home-dir /srv/sixm --shell /usr/sbin/nologin sixm
unzip SixM-<version>-linux-x86_64.zip
sudo mv SixM-<version>-linux-x86_64/server /opt/sixm
sudo chmod 755 /opt/sixm/sixm-*
```

The folder you start the server in (`C:\SixM\data`, `/srv/sixm`) gets its settings, resources, bans and
[server key](server-identity.md). Back it up.

## 2. Set it up

**In a browser.** Start the server once with `--setup`:

```powershell
..\program\server\sixm-server.exe --supervise --setup
```

```sh
sudo -u sixm sh -c 'cd /srv/sixm && /opt/sixm/sixm-server --supervise --setup'
```

It prints an address and a PIN. Open the address on the same machine, type the PIN and follow the
[Setup page](dashboard.md#setup): name, password, player limit, stock resources and a starting point. On a rented
server without a screen, forward the page to your PC first: `ssh -L 40120:127.0.0.1:40120 you@your-server`.
Press **Restart now** at the end.

**Or by hand.** Write `sixm-server.toml` in the data folder:

```toml
bind = "0.0.0.0"        # every address of this machine; "127.0.0.1" lets only this machine join
port = 7777
name = "My server"
password = "change me"  # "" lets anyone in
max_players = 16
```

and check it before you start:

```powershell
..\program\server\sixm-server.exe --check-config sixm-server.toml
```

```sh
sudo -u sixm sh -c 'cd /srv/sixm && /opt/sixm/sixm-server --check-config sixm-server.toml'
```

`server/sixm-server.example.toml` lists more settings. The hand-written way has no resources until you add a
`resources` folder and a [server.cfg](console.md#servercfg). The Setup page writes both, with the stock resources
that are built into the server.

## 3. Open the port

Players reach the server on **UDP 7777**. If your resources have files for players (HUDs, loading screens, add-ons),
open **TCP 7777** too.

```powershell
New-NetFirewallRule -DisplayName 'SixM server' -Direction Inbound -Protocol UDP -LocalPort 7777 -Action Allow
New-NetFirewallRule -DisplayName 'SixM files' -Direction Inbound -Protocol TCP -LocalPort 7777 -Action Allow
```

```sh
sudo ufw allow 7777/udp
sudo ufw allow 7777/tcp
```

A rented server often has a second firewall in the provider's control panel. At home, the router has to forward the
port: see [hosting behind a home router](hosting.md). Don't open the dashboard's or the health endpoint's port. They
answer on this machine only.

## 4. Keep it running

`--supervise` starts the server again after a crash or a planned restart ([monitoring](monitoring.md#supervisor)).
To start it with the machine as well, first stop the server you set up with: type `quit` in its window. Two can't share a
port.

**Linux**, as `/etc/systemd/system/sixm.service`:

```ini
[Unit]
Description=SixM server
After=network-online.target
Wants=network-online.target

[Service]
User=sixm
WorkingDirectory=/srv/sixm
ExecStart=/opt/sixm/sixm-server --supervise
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/srv/sixm

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl enable --now sixm     # start now and with the machine
journalctl -u sixm -f                # its log
sudo systemctl stop sixm             # players get a goodbye
```

**Windows**, as a task that runs without anyone signed in:

```powershell
$run = New-ScheduledTaskAction -Execute C:\SixM\program\server\sixm-server.exe -Argument '--supervise' -WorkingDirectory C:\SixM\data
$keep = New-ScheduledTaskSettingsSet -ExecutionTimeLimit 0 -AllowStartIfOnBatteries
Register-ScheduledTask 'SixM server' -Action $run -Settings $keep -Trigger (New-ScheduledTaskTrigger -AtStartup) -User 'NT AUTHORITY\LOCAL SERVICE'
icacls C:\SixM\data /grant '*S-1-5-19:(OI)(CI)F'        # the task's account may write here: new files
icacls C:\SixM\data /grant '*S-1-5-19:F' /T             # and those from the setup, the server key too
Start-ScheduledTask 'SixM server'
```

A server started this way has no console window. Read its log and type commands on the [dashboard](dashboard.md)'s Console
page. A hand-written `sixm-server.toml` needs `dashboard_port = 40120` for that; the Setup page adds it.
Stop it there with **Restart now** first if players are on, then with `Stop-ScheduledTask 'SixM server'`, which ends it
without a goodbye.

## 5. Check that players can join

The log should have a line like this, with your player limit and `password on`:

```
sixm-server 0.0.92 listening on udp 0.0.0.0:7777 (proto 34, max 16 players, password on, build check off)
```

Give players your public address, the port and the password, and the server key from the log if you want them to be able to
[compare it](server-identity.md#for-hosts). Joining from the same machine proves nothing about the firewall, so test from
another network, such as a phone hotspot.

## When it doesn't work

| The server says | Do this |
| --- | --- |
| `sixm-server.toml line 3: unknown key "prot"` | Fix the spelling on that line. |
| `line 3: port: 99999 is not a whole number from 0 to 65535` | Use a value in that range. |
| `line 3: name: expected a "quoted string"` | Put text in double quotes, both ends. |
| `can't listen on udp ...: ... another program ... uses port 7777` | Stop the other server, or change `port`. |
| `can't listen on udp ...: ... this computer doesn't have that address` | Set `bind = "0.0.0.0"`. Your public address usually belongs to the router. |
| `sixm-server.key: Access is denied` | The server runs as another account than the one that set it up. Repeat the second `icacls` line of step 4. |
| `can't read server.cfg` | `server_cfg` names a file that isn't in the data folder. |
| `resources: error: resources folder ... does not exist` | Create it, or correct `resources`. The server runs without resources until then. |
| `directory: this server is not listed ...` | `lobby = "public"` also needs a [directory](directory.md). |

| Players see | Do this |
| --- | --- |
| No answer | The port isn't open somewhere on the way (step 3), or `bind` is `127.0.0.1`. |
| Wrong password | They need the one in `sixm-server.toml` or from the Setup page. |
| Another version | Everyone needs the server's SixM version. |
| The server's key changed | You moved without `sixm-server.key`. Restore it from your backup. |

## Updating and moving

Unpack the new version beside the old program folder, stop the server, swap the folders and start it again. The data
folder stays as it is. [Server updates](updates.md) can do this for you. To move to another machine, copy the data
folder, or restore a [backup](backups.md) on the new one. Bring `sixm-server.key` and `sixm-server.identity`, so
that players notice nothing.

To let web pages or other services reach your scripts over HTTPS, see [the reverse proxy](http.md#behind-a-reverse-proxy).
To serve players' downloads from a cache or another machine, or to hide the server's address, see [proxies and download mirrors](proxies.md).
