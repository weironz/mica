#!/usr/bin/env bash
# Fast, offline regression checks for the production smoke gate (pure-Rust Web).
set -euo pipefail
cd "$(dirname "$0")/.."

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cat > "$tmp/curl" <<'CURL'
#!/usr/bin/env bash
out=""
args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [[ "${args[$i]}" == "-o" ]] && (( i + 1 < ${#args[@]} )); then
    out="${args[$((i + 1))]}"
  fi
done
url=${!#}
case "$url" in
  */api/ready) printf '{"version":"%s"}\n' "${FIXTURE_VERSION:-1.2.3}" ;;
  */mica_rust_bg.wasm)
    if [[ "${FIXTURE_WASM_FAIL:-0}" == 1 ]]; then
      echo 'curl: (22) The requested URL returned error: 522' >&2
      exit 22
    fi
    if [[ -n "$out" ]]; then
      printf '%s' "${FIXTURE_WASM_BYTES-wasm bytes}" > "$out"
    else
      printf '%s' "${FIXTURE_WASM_BYTES-wasm bytes}"
    fi
    ;;
  */mcp) echo 'verify-prod must not probe the SPA fallback /mcp' >&2; exit 99 ;;
  */)
    if [[ " $* " == *' -w '* ]]; then
      printf '%s' "${FIXTURE_INDEX_STATUS:-200}"
    else
      printf '%s' "${FIXTURE_INDEX_HTML:-<script type=\"module\">wasm: \"./mica_rust_bg.wasm\"</script>}"
    fi
    ;;
  *) echo "unexpected URL: $url" >&2; exit 98 ;;
esac
CURL
chmod +x "$tmp/curl"
export PATH="$tmp:$PATH" SITE=https://example.test VERIFY_RETRY_DELAY=0

expect_result() {
  local expected=$1 label=$2
  shift 2
  if env "$@" bash scripts/verify-prod.sh 1.2.3 >"$tmp/output" 2>&1; then
    result=pass
  else
    result=fail
  fi
  if [[ "$result" != "$expected" ]]; then
    echo "$label: expected $expected, got $result" >&2
    cat "$tmp/output" >&2
    exit 1
  fi
  echo "$label: $result"
}

expect_result pass healthy
expect_result fail homepage-500 FIXTURE_INDEX_STATUS=500
expect_result fail homepage-redirect FIXTURE_INDEX_STATUS=302
expect_result fail wrong-entry-page FIXTURE_INDEX_HTML='<html>upstream error</html>'
expect_result fail wrong-version FIXTURE_VERSION=9.9.9
expect_result fail wasm-522 FIXTURE_WASM_FAIL=1
expect_result fail wasm-empty FIXTURE_WASM_BYTES=''
