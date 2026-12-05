# Development

Requirements: Rust (the version in `backend/rust-toolchain.toml` is installed automatically by rustup), Node 22.17+ and pnpm.

## Layout

- `backend/`: the Rust server. `parser.rs` reads full_audit lines, `ingest.rs` follows the log file, `store.rs` is SQLite, `api.rs` and `auth.rs` are the HTTP side. The built web UI is embedded at compile time.
- `frontend/`: SvelteKit single-page app, built to `frontend/build`.
- `deploy/`: package build, installer and the system config files it installs.
- `backend/tests/corpus/`: real Samba 4.22 full_audit output used by the parser tests.

## Run locally

Make a config pointing at a scratch directory:

```sh
mkdir -p /tmp/sm && cp backend/tests/corpus/samba-4.22-full.log /tmp/sm/audit.log
cat > /tmp/sm/config.toml <<EOF
listen = "127.0.0.1:8080"
database = "/tmp/sm/db.sqlite"
log_file = "/tmp/sm/audit.log"
[auth]
password_hash = '$(echo 'local dev password' | cargo run -q --manifest-path backend/Cargo.toml -- hash-password)'
EOF
```

Then, in two terminals:

```sh
cd backend && cargo run -- --config /tmp/sm/config.toml
cd frontend && pnpm install && pnpm dev       # http://localhost:5173, proxies /api to :8080
```

Append lines to `/tmp/sm/audit.log` to see them arrive live.

## Checks

```sh
make check     # rustfmt, clippy, Rust tests, svelte-check, vitest
make deb       # release build + dist/samba-manager_<version>_amd64.deb
```

The Rust integration tests in `backend/tests/` drive the real log follower against temp files (rotation, truncation, restart, bad input) and the HTTP API (sessions, pagination, search, live stream).

GitHub Actions (`.github/workflows/ci.yml`) runs the same checks on every push and pull request, then builds the `.deb` and attaches it to the run as the `samba-manager-deb` artifact.
