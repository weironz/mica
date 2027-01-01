#!/usr/bin/env bash
# Build the server package and the mica-api / mica-web / mica-cli images for vX.Y.Z and push them to ACR + Docker Hub.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib-local.sh

version=${1:-}
check_version_arg "$version"
require_tagged_tree "$version"
bash scripts/check-migration-tracking.sh
docker info >/dev/null 2>&1 || fail "Docker is not running"

acr=registry.cn-shenzhen.aliyuncs.com/willspace
hub=willdockerhub
out=$(dist_dir "$version")
sha=$(git rev-parse HEAD)
mkdir -p "$out"

all_local_images_present() {
  for img in api web cli; do
    docker image inspect "$acr/mica-$img:v$version" >/dev/null 2>&1 || return 1
    docker image inspect "$hub/mica-$img:v$version" >/dev/null 2>&1 || return 1
  done
}

push_with_retry() {
  local ref=$1
  local max_attempts=${PUSH_MAX_ATTEMPTS:-4}
  local delay=${PUSH_RETRY_DELAY:-5}
  local attempt
  for ((attempt = 1; attempt <= max_attempts; attempt++)); do
    if docker push "$ref"; then
      return 0
    fi
    if [ "$attempt" -lt "$max_attempts" ]; then
      note "push $ref failed (attempt $attempt/$max_attempts), retrying in ${delay}s..."
      sleep "$delay"
      delay=$((delay * 2))
    fi
  done
  fail "docker push $ref failed after $max_attempts attempts"
}

if [ "${REBUILD:-}" != 1 ] \
   && [ "$(cat "$out/.images-built" 2>/dev/null)" = "$sha" ] \
   && all_local_images_present; then
  note "reusing already-built v$version images from ${sha:0:12} (REBUILD=1 to rebuild)"
else
  note "pure-Rust WebAssembly bundle (clients/mica_rust -> deploy/web)"
  MICA_PREVIEW_CACHE_DIR="${MICA_PREVIEW_CACHE_DIR:-${HOME:+$HOME/.cache/mica-preview}}" \
    bash scripts/build-web-rust.sh

  for img in api web cli; do
    note "build mica-$img:v$version"
    docker build --provenance=false --sbom=false -f "deploy/docker/Dockerfile.$img" \
      -t "$acr/mica-$img:v$version" -t "$hub/mica-$img:v$version" .
  done
  printf '%s\n' "$sha" > "$out/.images-built"
fi

# The same server and web app, for machines without Docker.
parts=$(mktemp -d)
trap 'rm -rf "$parts"' EXIT
for part in api:/usr/local/bin/mica-server web:/usr/share/nginx/html; do
  container=$(docker create "$acr/mica-${part%%:*}:v$version")
  MSYS_NO_PATHCONV=1 docker cp "$container:${part#*:}" - | tar -xf - -C "$parts"
  docker rm "$container" >/dev/null
done
bash scripts/package-server.sh "$version" "$parts/mica-server" "$parts/html" "$out"

if [ "${PUSH:-1}" = 1 ]; then
  for img in api web cli; do
    note "push mica-$img:v$version"
    push_with_retry "$acr/mica-$img:v$version"
    push_with_retry "$hub/mica-$img:v$version"
  done
  printf '%s\n' "$sha" > "$out/.images-pushed"
else
  note "PUSH=0: built and tagged, not pushed"
fi
