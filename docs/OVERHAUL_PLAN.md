# samba-manager overhaul plan

Status: validated 2026-12-05. Work happens on the `rewrite` branch.
Inputs: `docs/audits/AUDITORIA_PRODUCCION.txt` (71 findings: 22 P1), `docs/audits/INSTALACION_DEBIAN_10.10.10.31.txt` (I01-I14, of which 4 are blocking), and a full read of the current code.

## 1. Diagnosis

What the app is: it follows Samba `vfs_full_audit` logs written by rsyslog, stores them in SQLite, and shows them in a web UI with filters and a live feed. It does not manage Samba.

Why rewrite instead of patching:

- Neither build recipe works (I01: npm ERESOLVE; I02: the nightly can no longer build proc-macro2). Rocket 0.5-rc, Diesel 1, Svelte 3 and `kit@next` are all end-of-life.
- Almost every module has P1 defects: ingest (dedup drops events, a panic kills the follower silently, nothing recovered after rotation), auth (no session revocation, SSE stays open after logout), API (empty DB returns 500, unbounded `count`, search only looks at the latest 50) and UI (live events ignore the filters, stale responses win, memory grows without bound).
- The whole thing is about 1,100 lines. Rewriting the same idea on a maintained stack is cheaper and safer than fixing 71 findings one at a time.

We keep the idea, the rsyslog-file input, SQLite, a Rust backend, a SvelteKit frontend and the en/es/eu translations.

## 2. Target architecture

```
smbd (vfs_full_audit, success+failure)
  -> syslog LOCAL5 -> rsyslog -> /var/log/samba/audit.log  (+ audit.log.1 after rotation)
                                          |
                     samba-manager  (one Rust binary, UI embedded)
                     |-- ingest   : native file follower, checkpoint, rotation, supervisor
                     |-- parser   : per-operation grammar, raw line always kept
                     |-- store    : SQLite WAL, migrations, FTS5 search, retention, backups
                     |-- api      : axum JSON + SSE, server-side sessions
                     '-- web      : SvelteKit static build served from the binary
```

### 2.1 Backend stack
- Rust **stable**, pinned in `rust-toolchain.toml`. No nightly features.
- `axum` + `tokio`, `sqlx` (SQLite, embedded migrations), `argon2`, `tracing`, `rust-embed`, `serde`, `time`.
- Config: one TOML file (`/etc/samba-manager/config.toml`) with env overrides. Values are validated at startup, and the app refuses to start with missing or demo secrets. Paths are absolute, never relative to the working directory.

### 2.2 Ingest (fixes R001-R011, I06, I12, I14)
- Native follower instead of `tail`. It tracks `(dev, inode, offset)` and reads in chunks. Lines are capped at 64 KiB; longer lines and invalid UTF-8 are rejected with a reason and never crash the follower.
- **Event identity = (inode, byte offset)** with a `UNIQUE` constraint. Each batch is inserted in one transaction together with the checkpoint, so every event is stored exactly once, including on restart. Content-based dedup is removed.
- Rotation: when the inode changes, drain the old file descriptor to EOF and then switch. On startup, if the stored inode is no longer `audit.log`, look for it among the rotated files (`audit.log.1`, configurable) and finish it first. Truncation resets the offset and logs a warning. We document `logrotate create`, not `copytruncate`.
- The supervisor restarts the follower with backoff. Its state (running, last error, last event, bytes behind) is shown on `/readyz` and in a UI banner.
- Rejected lines go to a `rejected` table (raw line, reason, position) with bounded retention. Nothing is lost silently.

### 2.3 Parser (fixes R003-R006, I13)
- Split the `<rfc3339> [SMB AUDIT] ` prefix, then fields on `|`: user, ip, machine, share, op, result, args.
- `result` is `ok` or `fail (REASON)`, and failures are stored explicitly.
- A per-operation argument table (connect, disconnect, create_file, openat, read/pread, write/pwrite, renameat, unlinkat, mkdirat...). The last path argument takes the remainder, so `|` inside a path is safe. Unknown operations are stored generically, not rejected.
- Microsecond timestamps, access mask as `u32`, users like `DOMAIN\user` or `first.last` supported.
- Test corpus: `sandbox/test.log`, the real lines generated on the VM during validation, and synthetic edge cases.

### 2.4 Data model
- `events(id, src_inode, src_offset, ts_us, user, client_ip, client_name, share, op, success, fail_reason, access_mask, path, path2, extra_json, raw)` with `UNIQUE(src_inode, src_offset)` and indexes on `ts_us`, `share`, `user`, `client_ip`, `op`.
- `events_fts`: FTS5 trigram index on path/path2, so search covers the whole history (fixes R015, I08).
- `ingest_state`, `sessions`, `rejected`.
- Retention job (N days, configurable) and a nightly `VACUUM INTO` backup with K copies kept. Restore is documented and tested.

### 2.5 Auth and security (fixes R021-R034, I03, I09, I10, I11)
- One local admin account. The password is stored as an argon2 hash in the config (`samba-manager hash-password`). No plaintext passwords and no defaults.
- Server-side sessions: random token in an `HttpOnly; SameSite=Strict` cookie (`Secure` is a config flag, on when behind the HTTPS proxy), only a hash stored in the DB, idle and absolute expiry. Logout and password changes revoke the session.
- SSE re-checks the session every 30 s and closes immediately when it is revoked.
- Login rate limit per IP and globally. Logins are recorded in the app log, without passwords.
- `Cache-Control: no-store` on `/api`, strict CSP, `X-Frame-Options: DENY`, `nosniff`, `Referrer-Policy`.
- The unused `API_KEY` is removed.

### 2.6 HTTP API
| Method | Path | Notes |
|---|---|---|
| POST | `/api/auth/login`, `/api/auth/logout` | JSON body, rate-limited |
| GET | `/api/auth/me` | 200 or 401, nothing else |
| GET | `/api/events` | filters: share, user, client_ip, client_name, op, success, from, to, q. `limit` 1..500. Keyset cursor `before_id`. Returns `{items, next_cursor}` |
| GET | `/api/facets` | distinct values per dimension, capped. Works on an empty DB |
| GET | `/api/events/stream` | SSE using the same filters, applied server-side. `id:` = event id. Honors `Last-Event-ID` to backfill. On lag it sends `event: reset` |
| GET | `/api/status` | ingest status for the UI banner |
| GET | `/healthz`, `/readyz` | liveness vs real readiness (DB + ingest) |

### 2.7 Frontend (fixes R035-R051)
- SvelteKit 2 + Svelte 5, adapter-static, strict TypeScript, Tailwind 4, Node 22 LTS, pnpm pinned through `packageManager`.
- Removed dependencies: sse-z (native EventSource), the second i18n library, js-cookie, date-fns (use `Intl` instead), the spinner library and the unused `form.ts`.
- Table view: time, user, client, share, operation, result, path -> path2. A detail drawer shows the raw line.
- "Load older" with a cursor. The live buffer is capped (about 1,000 rows) and live updates can be paused. Live events go through the server-side filter, and rows are merged and deduplicated by id.
- Filters are stored by value in the URL, so views are shareable. Search is debounced. AbortController drops stale responses.
- A disconnect shows a banner but keeps the data visible. Clear empty and error states with targeted retry.
- en/es/eu, `<html lang>` kept in sync, labelled controls, responsive login.

## 3. Deployment
Rule: a freshly installed Debian 13 VM plus `deploy/install.sh` must give a working system. No hand-made steps.

- **Native systemd service on the Samba host**, packaged as a `.deb` with `cargo-deb`. The unit runs as its own user with `SupplementaryGroups=adm`, `ReadOnlyPaths=/var/log/samba`, `StateDirectory=samba-manager`, `ProtectSystem=strict`, `NoNewPrivileges` and the usual hardening. Docker is dropped: on the Samba host it only adds mounts and GID mapping.
- `deploy/install.sh` (run as root) installs samba, rsyslog and the `.deb`, and drops in tested configs: smb.conf snippet (success and failure ops), rsyslog template, logrotate, permissions for Debian (`root:adm 0640`, not `syslog:adm`). It generates the admin password, prints it once, and is safe to re-run.
- The app serves **plain HTTP only**. The docs recommend putting it behind a reverse proxy for HTTPS and show how to turn on secure cookies and the trusted-proxy setting.

## 4. Quality gates
- Rust: `fmt`, `clippy -D warnings`, unit tests (parser corpus), integration tests with temp files and DB (rotation during downtime, truncation, invalid UTF-8, huge lines, restart mid-batch, empty DB, limits, cursor uniqueness, full-history search, cookie revoked after logout, SSE closed after logout).
- Web: `svelte-check`, eslint, vitest for stores and merge logic.
- CI on GitHub Actions, running the same gates as `make check` locally.
- Acceptance: the 11 tests in audit section 7, run on 10.10.10.31, with results written to `docs/VALIDATION.md`.

## 5. Repo hygiene
- Remove `backend/.env` from git and add `config.example.toml`. Tighten `.dockerignore` and `.gitignore`.
- Move the two audit `.txt` reports to `docs/audits/`.
- Rewrite the README (readme-md skill) and add `docs/OPERATIONS.md` (install, upgrade and rollback, backup and restore, runbook).
- LICENSE: your choice.

## 6. Execution phases
Each phase ends with something verifiable, and I report back after each one.

0. **VM prep**: qemu-guest-agent, hypervisor snapshot (you), copy the real audit lines for the test corpus.
1. **Skeleton**: new layout, pinned toolchains, both builds pass from a clean checkout, CI.
2. **Parser** with the corpus tests.
3. **Store + ingest** with the rotation, recovery and resilience tests.
4. **Auth + API + SSE** with the integration tests.
5. **Frontend** rewrite.
6. **Packaging + deploy** on 10.10.10.31 with `install.sh`, on a clean system (wipe the old validation install, or reinstall the VM). Instrument a real share.
7. **Acceptance run** and `docs/VALIDATION.md`.

## 7. Out of scope unless you ask
Decided: audit only. Managing Samba is permanently out of scope. Also out: multiple users, LDAP, built-in TLS, Docker, Postgres, a metrics stack, and migrating the 74 validation rows (we start with a fresh DB).

## 8. Changes made during the work

- The package is built with a short `dpkg-deb` script (`deploy/build-deb.sh`) instead of `cargo-deb`: one less tool to install.
- ESLint and Prettier are dropped from the frontend; `svelte-check` (strict TypeScript) and vitest cover the checks.
- SvelteKit 3 replaced `$lib` with `#lib` subpath imports and moved the config into the Vite plugin.
- Denied access shows up in Samba 4.22 as an `openat` failure, so `openat` is audited on failure. Its "No such file or directory" failures (one per created file) are skipped at ingest.
- Backups run once a day, not on every start.
- CI runs on GitHub Actions (`.github/workflows/ci.yml`): the same gates as `make check`, then builds the `.deb` as an artifact.
