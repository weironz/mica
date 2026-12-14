#!/usr/bin/env bash
# On a booted, fresh AVD: bash scripts/android-smoke.sh VERSION SIGNED_RELEASE_APK
set -euo pipefail
[[ $# == 2 && -f $2 ]] || { echo "usage: $0 VERSION SIGNED_RELEASE_APK" >&2; exit 2; }
version=$1
candidate=$2
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
if ! command -v adb >/dev/null && [[ -n $sdk ]]; then
  export PATH="$sdk/platform-tools:$PATH"
fi
command -v adb >/dev/null || { echo "Android SDK platform-tools/adb missing" >&2; exit 1; }
# Optional pinned baseline release already signed with the official release certificate
# (leave empty until the first post-rotation release is published, at which point we pin it).
old_tag=${MICA_ANDROID_BASELINE_TAG:-}
old_name=${MICA_ANDROID_BASELINE_ASSET:-}
old_sha=${MICA_ANDROID_BASELINE_SHA256:-}
evidence=out/android-smoke
mkdir -p "$evidence"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
signer="$sdk/build-tools/36.0.0/apksigner"
[[ -x "$signer" ]] || { echo "Android SDK apksigner missing" >&2; exit 1; }
cert() {
  "$signer" verify --verbose --print-certs "$1" > "$2" || return $?
  sed -nE 's/^Signer #[0-9]+ certificate SHA-256 digest: ([0-9a-fA-F]{64})$/\1/p' "$2"
}
expected=02ab70b2956738a03a4e730e6470c656d4d86ce315fafa039eb2e3a4555e7f8a
new_cert=$(cert "$candidate" "$evidence/candidate-signer.txt")
[[ $new_cert == "$expected" ]] || {
  printf 'APK signer mismatch: candidate=%s expected=%s\n' "$new_cert" "$expected" >&2
  exit 1
}
old_arg=clean
if [[ -n $old_tag && -n $old_name ]]; then
  curl --fail --location --silent --show-error --retry 3 --output "$tmp/$old_name" \
    "https://github.com/weironz/mica/releases/download/$old_tag/$old_name"
  if [[ -n $old_sha ]]; then
    printf '%s  %s\n' "$old_sha" "$tmp/$old_name" | sha256sum --check
  fi
  old_cert=$(cert "$tmp/$old_name" "$evidence/public-signer.txt")
  [[ $old_cert == "$expected" ]] || {
    printf 'Baseline APK signer mismatch: public=%s expected=%s\n' "$old_cert" "$expected" >&2
    exit 1
  }
  old_arg="$tmp/$old_name"
fi
printf 'Release signer SHA-256: %s (baseline=%s)\n' "$new_cert" "$old_arg"
sha256sum "$candidate" | tee "$evidence/candidate.sha256"
python3 "$(dirname "$0")/android-smoke-ui.py" "$version" "$old_arg" "$candidate" "$evidence"
