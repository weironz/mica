#!/usr/bin/env bash
# Prove prod really serves <version> (pure-Rust API + pure-Rust WebAssembly bundle).
set -euo pipefail
SITE="${SITE:-https://mica.cloudcele.com}"

version=$1
got=$(curl -fsS "$SITE"/api/ready)
echo "$got"
echo "$got" | grep -q "\"version\":\"$version\"" \
  || { echo "VERSION MISMATCH: $SITE is not serving $version"; exit 1; }
index_status=$(curl -sS -o /dev/null -w '%{http_code}' "$SITE"/)
echo "index:  $index_status"
[[ "$index_status" == 200 ]] || { echo "INDEX FAILED: $SITE/ returned $index_status"; exit 1; }
index_html=$(curl -fsS "$SITE"/)
[[ "$index_html" == *mica_rust_bg.wasm* ]] \
  || { echo "INDEX FAILED: $SITE/ did not serve the pure-Rust Web entry page"; exit 1; }
wasm_tmp=$(mktemp)
trap 'rm -f "$wasm_tmp"' EXIT
wasm_ok=0
for attempt in 1 2 3; do
  if curl -fsS -o "$wasm_tmp" "$SITE"/mica_rust_bg.wasm && [ -s "$wasm_tmp" ]; then
    wasm_ok=1
    break
  fi
  [ "$attempt" -lt 3 ] && sleep "${VERIFY_RETRY_DELAY:-2}"
done
if [ "$wasm_ok" != 1 ]; then
  echo "WASM FAILED: $SITE/mica_rust_bg.wasm could not be fetched after 3 attempts" >&2
  exit 1
fi
bundle_hash=$(md5sum < "$wasm_tmp" | cut -c1-12)
echo "bundle: ${bundle_hash}…"
