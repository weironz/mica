#!/usr/bin/env bash
# The browser suite of the release gate, on this machine (`just ci web`). Builds the web
# bundle and the API, then runs e2e/suite.mjs against both on a database of its own.
#
#   bash scripts/web-e2e.sh                     # what CI's container job runs
#   bash scripts/web-e2e.sh --only bad_timing   # one script, or several with commas
#   MICA_E2E_SKIP_BUILD=1 bash scripts/web-e2e.sh ...   # bundle and API are up to date
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib-local.sh

DATABASE_URL=$(resolve_database_url)
[ -n "$DATABASE_URL" ] || fail "no reachable Postgres. Start one with 'just dev' or export DATABASE_URL."
export DATABASE_URL

bindings=target/extension_registry_browser_bindings
if [ "${MICA_E2E_SKIP_BUILD:-0}" != 1 ]; then
  note "web e2e: build the web bundle, the extension registry bindings and the API"
  bash scripts/build-web-rust.sh
  cargo build --locked -p mica-client --target wasm32-unknown-unknown --example extension_registry_browser
  wasm-bindgen --target web --out-name registry --out-dir "$bindings" \
    target/wasm32-unknown-unknown/debug/examples/extension_registry_browser.wasm
  cargo build -p mica-api-server
fi
[ -d e2e/node_modules ] || (cd e2e && npm ci --no-audit --no-fund)
if [ -z "${CHROME_EXECUTABLE:-}" ]; then
  # Does nothing when the pinned browser is installed; the suite refuses any other one.
  (cd e2e && npx playwright install chromium) || true
fi

api=target/debug/mica-api-server
[ "$(host_os)" = windows ] && api=$api.exe
note "web e2e: run"
node e2e/local_stack.mjs --api "$api" --web deploy/web --database "$(fresh_database mica_web_e2e)" \
  -- --registry "$bindings" "$@"
