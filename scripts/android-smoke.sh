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
old_name=Mica-0.14.6-android-arm64.apk
old_sha=765d84d044102bc15baa3f739af7abc49e54b22d7146487729e8261338284648
evidence=out/android-smoke
mkdir -p "$evidence"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
curl --fail --location --silent --show-error --retry 3 --output "$tmp/$old_name" \
  "https://github.com/weironz/mica/releases/download/v0.14.6/$old_name"
printf '%s  %s\n' "$old_sha" "$tmp/$old_name" | sha256sum --check
signer="$sdk/build-tools/36.0.0/apksigner"
[[ -x "$signer" ]] || { echo "Android SDK apksigner missing" >&2; exit 1; }
cert() {
  "$signer" verify --verbose --print-certs "$1" > "$2" || return $?
  sed -nE 's/^Signer #[0-9]+ certificate SHA-256 digest: ([0-9a-fA-F]{64})$/\1/p' "$2"
}
old_cert=$(cert "$tmp/$old_name" "$evidence/public-signer.txt")
new_cert=$(cert "$candidate" "$evidence/candidate-signer.txt")
expected=d161850d4659a0fcaa638aa6f1f4f09ee11d4870e65c7daecb6bf1493e9346f7
[[ $old_cert == "$expected" && $new_cert == "$expected" ]] || {
  printf 'APK signer mismatch: public=%s candidate=%s expected=%s\n' "$old_cert" "$new_cert" "$expected" >&2
  exit 1
}
printf 'Release signer SHA-256: %s\n' "$new_cert"
sha256sum "$candidate" | tee "$evidence/candidate.sha256"
python3 "$(dirname "$0")/android-smoke-ui.py" "$version" "$tmp/$old_name" "$candidate" "$evidence"
