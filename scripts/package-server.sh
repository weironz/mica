#!/usr/bin/env bash
# Package the server for machines without Docker:
#   bash scripts/package-server.sh <version> <mica-server-binary> <web-dir> <out-dir>
# writes mica-server-X.Y.Z-linux-x64.tar.gz and its checksum manifest.
# scripts/test-server-package.sh runs the result.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib-local.sh

version=${1:-}
check_version_arg "$version"
binary=${2:?mica-server binary}
web=${3:?web bundle directory}
out=${4:?output directory}
[ -s "$binary" ] || fail "no server binary at $binary"
[ -s "$web/index.html" ] || fail "no web bundle in $web"

name=mica-server-$version
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name/web" "$out"
cp "$binary" "$stage/$name/mica-server"
cp -R "$web/." "$stage/$name/web/"
cp deploy/server-package/* "$stage/$name/"
# The web image's own rules, for this machine instead of the Compose network.
sed -e 's#http://api:8080#http://127.0.0.1:8080#' -e 's#root /usr/share/nginx/html;#root /opt/mica/web;#' \
  deploy/nginx.conf > "$stage/$name/nginx.conf"
grep -q 'root /opt/mica/web;' "$stage/$name/nginx.conf" && ! grep -Eq '//api:|/usr/share' "$stage/$name/nginx.conf" \
  || fail "deploy/nginx.conf changed: teach this script its new paths"

asset=$name-linux-x64.tar.gz
# Modes are set here because Windows does not keep them.
tar -C "$stage" --owner=0 --group=0 --mode=u=rwX,go=rX --exclude="$name/mica-server" -cf "$stage/p.tar" "$name"
tar -C "$stage" --owner=0 --group=0 --mode=0755 -rf "$stage/p.tar" "$name/mica-server"
gzip -9 -c "$stage/p.tar" > "$out/$asset"
manifest=$(manifest_for_asset "$asset")
(cd "$out" && sha256sum "$asset" > "$manifest")
note "$out/$asset"
