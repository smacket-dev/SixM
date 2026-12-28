# Backups and restoring

SixM v0.6 backs up a dedicated server into one zip and puts it back, from the [dashboard](dashboard.md)'s Backups page
and on a schedule. Nothing leaves the machine.

> **A backup holds the server's key and its passwords.** Anyone who has the file can pretend to be your server
> ([server-identity.md](server-identity.md)). Copy it only to places that you alone can read. Never post it or send it
> with a bug report.

## What is in one

| Part | Files |
| --- | --- |
| Settings | The config (`sixm-server.toml`), the `.cfg` files in the server's folder, [archived convars](console.md#archived-convars) among them, and the one `server_cfg` names |
| Resources | The whole resources folder |
| Bans and allowlist | `sixm-bans.txt`, `sixm-allowlist.txt`, `sixm-allowlist-requests.txt` |
| Stored data | What resources saved with KVP, [saved entities](saved-entities.md) and [player records](player-records.md) (`sixm-kvp/`) |
| Server key | `sixm-server.key` and `sixm-server.identity` |

Left out on purpose: dashboard accounts (an old backup must not bring back an operator you removed), logs, screenshots,
crash reports and [installed updates](updates.md). Links, and a resources folder or `server_cfg` outside the server's
folder, are left out too. The backup says what it left out.

The address and password of a [database](database.md) are left out as well: in every `.cfg` file `mysql_connection_string` reads
`<not kept in backups>`. A restore puts in the one the server has at that moment, and on a new computer it tells you to set it.
The database itself needs its own backup.

## Making them

Press **Back up now**, or set a schedule in `sixm-server.toml`:

```toml
backup_hours = 24      # one by itself every 24 hours (0, the default: none)
backup_keep = 10       # keep the newest 10 of each kind
backup_max_mib = 2048  # refuse to make or restore a backup that unpacks to more than this
```

The schedule works without the dashboard. It counts from the last scheduled backup, so a restart doesn't start it
again, and after a failure it tries again in an hour. The server goes on while a backup is made.

They are in `sixm-backups/` in the server's folder, named by UTC time and kind:
`sixm-backup-20261223-114501Z-scheduled.zip`. The limit counts each kind (made by hand, scheduled, before a restore) on
its own, so the schedule never pushes out one you made. A zip with another name is never deleted. On Linux only the
server's account can read them. On Windows the server limits the file to your account.

A disk that fails takes the backups on it along: copy one to another disk now and then.

## Restoring

1. Press **Restore** on a backup and choose the parts. The server key is not chosen at first: you need it on a new
   computer, or when the key was lost.
2. The server unpacks the backup beside its own files and checks it. Nothing live changes. **Check** does only this step.
3. Restart the server. Before it reads anything, it saves the current state as a `before-restore` backup, then swaps the
   files. The Backups page and the audit log say how it went.

To go back, restore the `before-restore` backup. Until the restart, **Cancel the restore** drops it.

A restored part replaces the whole part: resources and bans added since the backup go. If the safety backup is not
complete (a link in the resources folder, a file it couldn't read), the replaced files are also kept in
`sixm-backups/replaced-<time>/`.

**On a new computer:** start the server once with `--setup`, make the host account, put the zip in `sixm-backups/`,
reload the Backups page and restore every part, with the server key.

### If it is interrupted

Files and folders are swapped by renaming. If the power goes or the server is killed half way, the next start finishes the
restore before it does anything else. If a file can't be moved, everything is moved back and the server starts as it was.
If moving back fails too, the server doesn't start on mixed files: it says which file is in the way and goes on once you
start it again.

A server started in the same folder with another config leaves the restore waiting.

## What is checked

An archive may be damaged, or made by somebody else. The server refuses the whole archive, and changes nothing, when

- a path could leave its folder or isn't part of a backup (`..`, absolute paths, backslashes, drive letters, device names);
- it holds a link, a file twice, a file that isn't on its list, or misses one that is;
- a file's size or SHA-256 doesn't match, or it unpacks to more than `backup_max_mib` or 100,000 files;
- its config has a mistake, the ban list, stores or key you chose can't be read, its config sends resources outside the
  folder, or the server could not start afterwards (its startup file would be missing).

The checksums find damage. They don't prove who made the archive. **Resources are programs**: restore only backups that
you made.

## Roles and the audit log

Only hosts can see or use the Backups page (`dashboard.backups`). Making, checking, restoring, cancelling and deleting
are in the [audit log](dashboard.md#audit-log), and scheduled ones too, as operator `schedule`.

## Offline commands

`--snapshot-config` and `--restore-resource-kvp` ([monitoring.md](monitoring.md)) still copy a single config or store
of a stopped server by hand.

Not verified in game.
