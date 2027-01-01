#!/usr/bin/env bash
# Unpack a server package and use it: the packaged server, settings and nginx.conf.
#   DATABASE_URL=postgres://… bash scripts/test-server-package.sh <package.tar.gz> [-- command…]
# The database must be empty. Needs Linux, nginx, curl and objdump. The command, if
# any, runs against the running site with its address in MICA_PACKAGE_URL.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib-local.sh

package=${1:?usage: test-server-package.sh <package.tar.gz> [-- command…]}
shift
[ "${1:-}" != -- ] || shift
: "${DATABASE_URL:?set DATABASE_URL to an empty database}"
name=$(basename "$package" -linux-x64.tar.gz)
version=${name#mica-server-}
api_port=${MICA_PACKAGE_API_PORT:-18080}
web_port=${MICA_PACKAGE_WEB_PORT:-18081}
url=http://127.0.0.1:$web_port

work=$(mktemp -d)
pids=()
cleanup() {
  local code=$?
  if [ "$code" != 0 ]; then tail -n 30 "$work"/*.log >&2 || true; fi
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
# nginx workers run as another user.
chmod 755 "$work"
tar -xzf "$package" -C "$work"
root=$work/$name

# What the README promises.
needs=$(objdump -T "$root/mica-server" | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -n 1)
[ "$(printf '%s\n' "$needs" "GLIBC_${MAX_GLIBC:-2.35}" | sort -V | tail -n 1)" = "GLIBC_${MAX_GLIBC:-2.35}" ] \
  || fail "mica-server needs $needs; the package's README says 2.35"
if command -v systemd-analyze >/dev/null; then
  sed "s#/opt/mica/#$root/#" "$root/mica-server.service" > "$work/mica-server.service"
  systemd-analyze verify "$work/mica-server.service" || fail "mica-server.service is not valid"
fi

(
  set -a
  database=$DATABASE_URL
  # shellcheck disable=SC1091
  . "$root/server.env.example"
  DATABASE_URL=$database HTTP_ADDR=127.0.0.1:$api_port MICA_APP_BASE_URL=$url
  exec "$root/mica-server"
) > "$work/server.log" 2>&1 &
pids+=($!)
sed -e "s#127.0.0.1:8080#127.0.0.1:$api_port#" -e "s#listen 80;#listen 127.0.0.1:$web_port;#" \
  -e "s#/opt/mica/web#$root/web#" "$root/nginx.conf" > "$work/nginx.conf"
nginx -p "$work" -c "$work/nginx.conf" -g "daemon off; pid $work/nginx.pid; error_log $work/nginx.log;" > "$work/nginx-out.log" 2>&1 &
pids+=($!)

for _ in $(seq 60); do
  curl -fsS -o /dev/null "$url/api/ready" 2>/dev/null && break
  kill -0 "${pids[0]}" && kill -0 "${pids[1]}" || fail "the server or nginx stopped"
  sleep 0.5
done
curl -fsS "$url/api/ready" > /dev/null
curl -fsS "$url/api/health" | grep -Fq "\"version\":\"$version\"" || fail "the server is not version $version"
curl -fsS "$url/" | grep -q 'mica-boot-auth' || fail "nginx does not serve the web app"
headers=$(curl -sS --fail-with-body -H 'Accept-Encoding: br' -o /dev/null -D - "$url/mica_rust_bg.wasm")
grep -qi '^content-type: application/wasm' <<<"$headers" && grep -qi '^content-encoding: br' <<<"$headers" \
  || fail "the app's code is not served compressed: $headers"
account='{"email":"package@mica.test","password":"correct horse 42 battery","display_name":"Package"}'
curl -sS --fail-with-body -H 'Content-Type: application/json' -d "$account" "$url/api/auth/register" >/dev/null
curl -sS --fail-with-body -H 'Content-Type: application/json' -d "$account" "$url/api/auth/login" | grep -q access_token \
  || fail "cannot sign in"
note "server package $version: serves the web app, signs up and signs in"

if [ "$#" -gt 0 ]; then MICA_PACKAGE_URL=$url "$@"; fi
