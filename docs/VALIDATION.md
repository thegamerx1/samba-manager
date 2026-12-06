# Validation on 10.10.10.31

Date: 2026-12-06. Debian 13.8 (trixie), Samba 4.22, rsyslog 8.2504, systemd 257. The VM was wiped first (old Docker validation install, Docker, Samba, rsyslog removed), then installed with `deploy/install.sh` only. The last run was again from a clean system.

References are to the findings in `docs/audits/`.

| # | Check | Result |
|---|---|---|
| 1 | Clean install with `install.sh`, no manual steps | OK, twice from a clean system; re-running it as an upgrade keeps config, password and data |
| 2 | Empty database (I05, R012) | `/api/facets` and `/api/events` return 200 with empty lists; UI shows the empty state |
| 3 | Real Samba activity | 17 log lines, 17 events, 0 rejected. Renames keep both paths, accented names, failures stored with reason |
| 3b | Denied access | recorded as `openat` failure "Permission denied" |
| 4 | Event identity (I06, R001, R002) | integration test: same-time and identical events all kept; restart adds no duplicates |
| 5a | `kill -9` | systemd restarts the service; no loss, no duplicates |
| 5b | Log unreadable (permissions removed) | `/readyz` 503 with the error, recovers alone when permissions return (I12 was "healthy" while dead) |
| 5c | Invalid UTF-8, garbage line | UTF-8 line stored with replacement character, garbage in `rejected`, ingest continues |
| 6 | Session revocation (I09, I10) | copied cookie 401 after logout; open live stream gets `logout` and closes, nothing leaks after |
| 6b | Login rate limit (R025) | 5 failures then 429 |
| 7 | Live view honours filters (R037) | integration test with server-side filtering |
| 8 | Resume after disconnect (R035) | integration test with `Last-Event-ID` |
| 9a | Rotation while running (`logrotate -f`) | no loss |
| 9b | Rotation while stopped (I14) | event written before rotation is imported |
| 9c | Totals across 3 rotations | 6093 log lines = 6092 events + 1 rejected; every (file, offset) stored once |
| 10 | Burst: 3000 files in one SMB session | 6009 lines, all stored, 0 journald drops |
| 11 | Restore from backup (docs procedure) | backup 6100 events, live 6108; after restore 6108 (newer lines replayed from the log) |
| 12 | Browser (headless Chromium) | dashboard, filters from URL, detail dialog, live update without reload, Spanish login; no CSP or console errors |
| 12b | Timeline chart (2026-12-06, upgrade install) | real smbclient traffic from 3 users on 2 shares: bars match `/api/histogram`, live events raise the counts without reload (200 to 326), drag and keyboard (End, Enter) zoom set From/Until, "Show all time" clears them, Spanish labels and dates; no page errors |
| 12c | Time filters (`from`, `to`) | were rejected with 400 before; now parsed, with an integration test |
| 13 | Hardening | `systemd-analyze security`: 1.3 OK; runs as dynamic user with group `adm`; config 0600 root |

Automated: 46 Rust tests (parser on 893 real lines, follower, API, SSE, maintenance), 13 vitest tests, `svelte-check` 0 errors 0 warnings, clippy `-D warnings` clean.

Not covered: timeline bars across a daylight-saving change (day bars are 24 h, so they shift by an hour after the change), HTTPS through a real reverse proxy, Windows clients (only smbclient), load beyond 6000 events, disk-full behaviour.
