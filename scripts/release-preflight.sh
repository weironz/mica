#!/usr/bin/env bash
# Everything the local release train will need, checked BEFORE anything is
# bumped, tagged or built — and reported all at once, not one per attempt.
#
#   just release-preflight 0.14.9
#   IMAGES=0 just release-preflight 0.14.9     # not pushing images from here
#
# 0.14.8's local train took three hours, most of it re-runs: Inno Setup turned
# out to be missing only after the Flutter build, `gh` passed `auth status` but
# could not reach the API from a background shell, and so on — each found one
# at a time, deep into the run. This answers all of them in seconds. `just ship`
# runs it first; a resume (the tag already exists) skips the checks that only
# matter before tagging.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/lib-local.sh

version=${1:-}
check_version_arg "$version"
tag="v$version"
os=$(host_os)
problems=()
problem() { problems+=("$*"); }
ok() { note "ok: $*"; }

resume=0
git rev-parse -q --verify "refs/tags/$tag" >/dev/null && resume=1

# GitHub: the real API, not the cached login (see require_gh_api).
if (require_gh_api) >/dev/null 2>&1; then ok "gh reaches the GitHub API"; else
  problem "gh cannot call the GitHub API from this shell — 'gh api repos/$GH_REPO' must work (gh auth login; in a background session, check the keyring)"
fi

if [ "$resume" = 0 ]; then
  if git diff --quiet && git diff --cached --quiet; then ok "working tree clean"; else
    problem "working tree is dirty — commit or stash first (just release refuses too, but only after you waited for it)"
  fi
  if git fetch -q origin main 2>/dev/null; then
    if git merge-base --is-ancestor origin/main HEAD; then ok "HEAD contains origin/main"; else
      problem "HEAD does not contain origin/main — the push of main would be rejected after the gate ran. Pull first."
    fi
  else
    problem "cannot fetch origin/main"
  fi
  if git ls-remote --exit-code --tags origin "$tag" >/dev/null 2>&1; then
    problem "$tag already exists on origin — pick the next version"
  else
    ok "$tag is free on origin"
  fi
  if [ -n "$(resolve_database_url)" ]; then ok "test Postgres reachable"; else
    problem "no reachable Postgres for the DB-backed tests — 'just dev' (or export DATABASE_URL); release-check refuses without it"
  fi
  if command -v clang >/dev/null 2>&1; then ok "clang found"; else
    problem "clang not found — required to compile clients/mica_rust for wasm32-unknown-unknown (zstd-sys)"
  fi
  if command -v rustup >/dev/null 2>&1; then
    if rustup target list --installed | grep -qx 'wasm32-unknown-unknown'; then
      ok "rustup target: wasm32-unknown-unknown"
    else
      problem "rustup target wasm32-unknown-unknown not installed — run 'rustup target add wasm32-unknown-unknown'"
    fi
  fi
  if [ -f scripts/check-md-wasm-toolchain.sh ] && [ -f Cargo.lock ]; then
    if bash scripts/check-md-wasm-toolchain.sh >/dev/null 2>&1; then
      ok "wasm-bindgen matches Cargo.lock"
    else
      problem "wasm-bindgen-cli missing or version mismatch with Cargo.lock (run 'bash scripts/check-md-wasm-toolchain.sh' for details)"
    fi
  fi
else
  ok "$tag exists locally — resuming, pre-tag checks skipped"
fi

if [ "${IMAGES:-1}" = 1 ]; then
  if command -v wasm-opt >/dev/null 2>&1; then
    wasm_opt_ver=$(wasm-opt --version 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i ~ /^[0-9]+$/){print $i; exit}}')
    if [ -n "${wasm_opt_ver:-}" ] && [ "$wasm_opt_ver" -ge 118 ]; then
      ok "wasm-opt $wasm_opt_ver (>= 118)"
    else
      problem "wasm-opt version '${wasm_opt_ver:-unknown}' is too old — binaryen >= 118 is required for Web builds"
    fi
  else
    problem "wasm-opt (binaryen >= 118) not found on PATH — required by scripts/build-web-rust.sh for mica-web image"
  fi
  if command -v brotli >/dev/null 2>&1; then ok "brotli found"; else
    problem "brotli CLI not found on PATH — required for the Web Brotli-11 size gate"
  fi
  if [ "$resume" = 1 ] && [ -f scripts/check-md-wasm-toolchain.sh ] && [ -f Cargo.lock ]; then
    if bash scripts/check-md-wasm-toolchain.sh >/dev/null 2>&1; then
      ok "wasm-bindgen matches Cargo.lock"
    else
      problem "wasm-bindgen-cli missing or version mismatch with Cargo.lock (run 'bash scripts/check-md-wasm-toolchain.sh' for details)"
    fi
  fi
fi

# Disk: the gate's Rust builds plus three images need room.
min_gb=${MICA_MIN_FREE_GB:-20}
free_kb=$(df -Pk . | awk 'NR == 2 { print $4 }')
if [ -n "$free_kb" ] && [ "$free_kb" -ge $((min_gb * 1024 * 1024)) ]; then
  ok "$((free_kb / 1024 / 1024)) GB free"
else
  problem "only $(( ${free_kb:-0} / 1024 / 1024 )) GB free here; a release needs about ${min_gb} GB (MICA_MIN_FREE_GB)"
fi

case "$os" in
  windows)
    if find_iscc >/dev/null; then ok "Inno Setup found"; else
      problem "Inno Setup 6 (ISCC.exe) not found — install it or set ISCC; the installer build needs it"
    fi
    ;;
  linux)
    command -v musl-gcc >/dev/null 2>&1 || docker info >/dev/null 2>&1 \
      || problem "neither musl-tools nor Docker is available for the static Linux CLI"
    ;;
esac

docker_needed=0
[ "${IMAGES:-1}" = 1 ] && docker_needed=1
[ "$os" = windows ] && docker_needed=1 # the Linux CLI is cross-built in Docker
if [ "$docker_needed" = 1 ]; then
  if docker info >/dev/null 2>&1; then
    ok "Docker is up"
    if [ "${IMAGES:-1}" = 1 ]; then
      config="${DOCKER_CONFIG:-$HOME/.docker}/config.json"
      for registry in registry.cn-shenzhen.aliyuncs.com index.docker.io; do
        if [ -f "$config" ] && grep -q "$registry" "$config"; then ok "docker login: $registry"; else
          problem "no docker login for $registry — 'docker login ${registry/index.docker.io/}' (images push to both)"
        fi
      done
    fi
  else
    problem "Docker is not running — needed for the images and (on Windows) the Linux CLI. Start it, or IMAGES=0 and build images elsewhere."
  fi
fi

if [ "${MICA_BUILD_ANDROID:-}" = 1 ]; then
  [ "$(uname -sm)" = "Linux x86_64" ] || problem "The Android NDK packaging script requires an x86_64 Linux build host"
  for tool in javac jar adb; do
    command -v "$tool" >/dev/null || problem "Android build or smoke test needs $tool"
  done
  [ -x "${ANDROID_HOME:-}/build-tools/36.0.0/apksigner" ] || problem "Install Android SDK build-tools 36.0.0 and set ANDROID_HOME"
  [ -f "${ANDROID_HOME:-}/platforms/android-36/android.jar" ] || problem "Install Android SDK platform 36"
  [ -x "${ANDROID_NDK_HOME:-${ANDROID_HOME:-}/ndk/28.2.13676358}/toolchains/llvm/prebuilt/linux-x86_64/bin/llvm-strip" ] || problem "Install Android NDK r28c"
  if [ -z "${MICA_ANDROID_KEYSTORE_BASE64:-}" ] && [ ! -f "${MICA_ANDROID_KEYSTORE_PATH:-}" ]; then
    problem "The original Android release keystore is required"
  fi
  [ -n "${MICA_ANDROID_KEY_ALIAS:-}" ] && [ -n "${MICA_ANDROID_STORE_PASSWORD:-}" ] && [ -n "${MICA_ANDROID_KEY_PASSWORD:-}" ] || problem "Supply the Android signing alias and passwords"
fi

if [ ${#problems[@]} -gt 0 ]; then
  printf '\n  REFUSED: %d preflight problem(s):\n' "${#problems[@]}" >&2
  for p in "${problems[@]}"; do printf '    - %s\n' "$p" >&2; done
  exit 1
fi
printf '\n  release preflight passed for %s\n' "$version"
