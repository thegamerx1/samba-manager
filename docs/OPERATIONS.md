# Operations

Everything here runs as root on the Samba server (`su -`).

## What gets installed

| Path | What |
| --- | --- |
| `/usr/bin/samba-manager` | the server (web UI included) |
| `/etc/samba-manager/config.toml` | configuration, `0600 root`. The service gets a copy through systemd credentials |
| `/var/lib/samba-manager/` | database and backups (owned by the service's dynamic user) |
| `/etc/samba/samba-manager-audit.conf` | `full_audit` settings, included from `[global]` in `smb.conf` |
| `/etc/rsyslog.d/40-samba-manager.conf` | writes audit messages to `/var/log/samba/audit.log` |
| `/etc/logrotate.d/samba-manager` | daily rotation of the audit log, 14 days kept |
| `/usr/lib/systemd/system/smbd.service.d/samba-manager.conf` | turns off journald rate limiting for smbd so bursts are not dropped |

`install.sh` also adds `include = /etc/samba/samba-manager-audit.conf` right after `[global]` in `/etc/samba/smb.conf` (a backup is kept as `smb.conf.bak-samba-manager`).

## Configuration

All options, with defaults and comments: `/usr/share/samba-manager/config.example.toml`.

After editing, validate and restart:

```sh
samba-manager --config /etc/samba-manager/config.toml check-config
systemctl restart samba-manager
```

### Change the admin password

```sh
samba-manager hash-password      # type the new password (12+ characters), press Enter
```

Put the printed hash in `auth.password_hash` and restart. Every existing session is logged out.

### Which operations are audited

`/etc/samba/samba-manager-audit.conf` lists them in `full_audit:success` and `full_audit:failure`. The default set covers connects, opens and creates, new folders, renames, deletes and permission changes, plus denied path lookups (`openat` failures). Names come from `man vfs_full_audit`. After a change: `testparm -s >/dev/null && systemctl reload smbd`.

Avoid `all`: it logs dozens of internal operations per file access.

`openat` failures with "No such file or directory" are not stored: Samba logs one for every file it creates (it checks the name is free first). They stay in `audit.log`.

## HTTPS

samba-manager only serves HTTP. For HTTPS, run a reverse proxy on the same server:

1. In `config.toml`: `listen = "127.0.0.1:8080"`, and under `[auth]` set `secure_cookie = true` and `trust_proxy = true`.
2. Proxy everything to `http://127.0.0.1:8080`. The live view uses Server-Sent Events on `/api/events/stream`, so turn off response buffering and allow long-lived responses.

Caddy:

```
audit.example.lan {
    reverse_proxy 127.0.0.1:8080 {
        flush_interval -1
    }
}
```

nginx:

```
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_buffering off;
    proxy_read_timeout 1h;
}
```

## Health

```sh
systemctl status samba-manager
journalctl -u samba-manager -n 100
curl -s http://127.0.0.1:8080/readyz
```

`/healthz` answers as long as the process runs. `/readyz` is 200 only when the database works and the log follower is reading the audit log. The UI shows a banner when it is not.

| `/readyz` ingest state | Meaning | What to do |
| --- | --- | --- |
| `following` | all good | |
| `waiting` | `/var/log/samba/audit.log` does not exist | `systemctl status rsyslog`; the installer creates the file |
| `error` | reading the log or writing the database fails; it retries with backoff | read the message in `/readyz` and the journal. Usually permissions (`ls -l /var/log/samba`: dir `root:adm 0750`, file `root:adm 0640`) or a full disk |

Lines that cannot be parsed are kept in the `rejected` table for 30 days and counted in the UI header data (`/api/status`). To look at them:

```sh
sqlite3 /var/lib/samba-manager/samba-manager.db 'SELECT src_offset, reason, raw FROM rejected ORDER BY id DESC LIMIT 20'
```

(`apt install sqlite3` if needed.)

### Nothing shows up

1. Is Samba logging? `tail -f /var/log/samba/audit.log` while you open a file on a share.
2. If not: `testparm -s | grep -A6 '\[global\]'` must show the include, and the share must not override `vfs objects` without `full_audit`.
3. If the file grows but the UI stays empty: check `/readyz` and the journal as above.

## Log rotation and downtime

The audit log is rotated daily with `create` and `delaycompress`, so yesterday's file stays readable as `audit.log.1`. If samba-manager was stopped during a rotation, it finishes `audit.log.1` before reading the new file. Events written to a file that was already compressed (two rotations while stopped) are not imported. Keep downtime under a day, or raise the rotation interval.

Do not switch to `copytruncate`: lines written during the copy can be lost.

## Retention

`retention_days` (default 365) deletes older events once a day. `0` keeps everything. Rough size: 1 KB per event including indexes.

## Backups

Once a day (checked at startup and every 24 hours), the database is copied with SQLite `VACUUM INTO` to `backup_dir` (default `/var/lib/samba-manager/backups`), keeping `backup_keep` copies. Copy that directory to another machine if the server itself can fail.

### Restore

```sh
systemctl stop samba-manager
cd /var/lib/samba-manager
cp backups/samba-manager-<date>.db samba-manager.db
rm -f samba-manager.db-wal samba-manager.db-shm
systemctl start samba-manager
```

The backup includes the follower's position in the log, so events written after the backup are read again from `audit.log` and `audit.log.1` if those still contain them.

## Upgrade and rollback

Build the new `.deb` and run `install.sh` with it again. The config and database are kept. Database migrations run at startup; a failed migration stops the service with the error in the journal.

To roll back: install the previous `.deb` with `apt install ./samba-manager_<old>.deb`. If the new version changed the database schema, also restore a backup taken before the upgrade.

## Uninstall

```sh
apt remove samba-manager        # keeps config and database
apt purge samba-manager         # also deletes config, database and backups
```

Remove the `include = /etc/samba/samba-manager-audit.conf` line from `smb.conf` and reload smbd to stop auditing.
