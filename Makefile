.PHONY: build web backend check test deb clean

build: web backend

web:
	cd frontend && pnpm install --frozen-lockfile && pnpm build

# Embeds frontend/build, so build the web UI first.
backend:
	cd backend && cargo build --release --locked

check:
	cd backend && cargo fmt --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked
	cd frontend && pnpm install --frozen-lockfile && pnpm check && pnpm test

deb: build
	./deploy/build-deb.sh

clean:
	rm -rf dist frontend/build frontend/.svelte-kit backend/target
