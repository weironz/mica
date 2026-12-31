#!/usr/bin/env bash
# Local CI workflow (100% pure-Rust fullstack: server/core workspace + clients/mica_rust).
#
#   just ci                # everything below
#   just ci rust           # root workspace (L1+L2+server+CLI+MCP)
#   just ci client         # pure-Rust L3 client (clients/mica_rust)
#   just ci web            # the browser suite of the release gate (scripts/web-e2e.sh)
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib-local.sh
source scripts/lib-receipt.sh

export CARGO_PROFILE_DEV_DEBUG=${CARGO_PROFILE_DEV_DEBUG:-0}
export CARGO_PROFILE_TEST_DEBUG=${CARGO_PROFILE_TEST_DEBUG:-0}

part=${1:-all}
case "$part" in all | rust | client | web) ;; *) fail "unknown part '$part' (all | rust | client | web)" ;; esac

note "Rust dependency vulnerabilities and warnings"
bash scripts/check-rust-audit.sh

note "source files hidden by .gitignore"
bash scripts/check-ignored-sources.sh

note "SQL migrations: tracking and exact line endings"
bash scripts/check-migration-tracking.sh
bash scripts/test-migration-tracking.sh

note "structure: per-unit size gate"
bash scripts/check-structure-ci.sh
note "CI, release and deploy script regressions (same list as ci.yml structure)"
bash scripts/test-release-workflow.sh
for t in ci-paths structure-gate rust-audit release-version release-canary \
         release-site-canary ship smoke-installer verify-prod; do
  bash "scripts/test-$t.sh"
done
python3 scripts/test-compose-api-env.py
python3 scripts/test-release-cli-matrix.py
bash scripts/nginx-limit-check.sh
bash scripts/check-helm-chart.sh

if [ "$part" = all ] || [ "$part" = rust ]; then
  note "rust: fmt (--check, as CI)"
  cargo fmt --all --check
  cargo fmt --manifest-path clients/mica_rust/Cargo.toml --check

  db=$(resolve_database_url)
  [ -n "$db" ] || fail "no reachable Postgres, so the DB-backed tests would SKIP. Start one with 'just dev' or export DATABASE_URL."
  export DATABASE_URL=$db
  export MICA_REQUIRE_DB=1
  note "DB-backed tests: ON (reachable test database)"

  note "rust: build"
  cargo build --workspace
  note "rust: clippy (-D warnings, as CI)"
  cargo clippy --workspace --all-targets -- -D warnings
  note "rust: migrations"
  cargo run -q -p mica-infra --example apply_migrations
  note "rust: tests"
  cargo_receipt 1500 cargo test --workspace
  cargo_receipt 85 cargo test -p mica-editor
  cargo_receipt 110 cargo test -p mica-client
  note "plugin protocol: native and Wasm fixture replay"
  node scripts/test-plugin-protocol.mjs
  note "plugin catalog and public plugin examples"
  node scripts/test-plugin-catalog.mjs
  rm -rf target/plugin-examples
  node scripts/test-plugin-examples.mjs target/plugin-examples
  rm -rf target/plugin-examples
  note "MCP server: page edits against a real API"
  DATABASE_URL=$(fresh_database mica_mcp_ci) python3 scripts/test-mcp-edits.py \
    --cli target/debug/mica-cli --api target/debug/mica-api-server
  note "rust: mica-core gated SQLite store"
  cargo_receipt 1 cargo test -p mica-core --features store
  note "rust: mica-md shipped examples"
  for e in parse_and_serialize render_html table_cells inline; do
    cargo run -q -p mica-md --example "$e" >/dev/null
  done
fi

if [ "$part" = all ] || [ "$part" = client ]; then
  note "client: clients/mica_rust clippy (-D warnings)"
  cargo clippy --manifest-path clients/mica_rust/Cargo.toml --all-targets -- -D warnings
  note "client: clients/mica_rust unit + storage/sync + headless E2E tests"
  cargo_receipt 360 cargo test --manifest-path clients/mica_rust/Cargo.toml
  note "client: clients/mica_rust native binary build"
  cargo build --manifest-path clients/mica_rust/Cargo.toml --bin mica-rust
fi

if [ "$part" = all ] || [ "$part" = web ]; then
  bash scripts/web-e2e.sh
fi

cat <<'EOF'

  ALL GREEN (100% Fullstack Rust). Optional host/stack checks:
    - SDK readiness (mica-md + npm) ....... just sdk-check
    - container stack boot ................ just docker-build <tag>
EOF
