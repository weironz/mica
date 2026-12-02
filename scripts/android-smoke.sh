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
signer=$(command -v apksigner || find "$sdk/build-tools" -name apksigner -type f | sort -V | tail -1)
[[ -x "$signer" ]] || { echo "Android SDK apksigner missing" >&2; exit 1; }
cert() {
  "$signer" verify --print-certs "$1" | sed -n 's/^Signer #[0-9]* certificate SHA-256 digest: //p' | sort
}
old_cert=$(cert "$tmp/$old_name")
new_cert=$(cert "$candidate")
[[ -n $old_cert && $old_cert == "$new_cert" ]] || { echo "APK signing certificate differs from public v0.14.6" >&2; exit 1; }
printf 'Release signer SHA-256: %s\n' "$new_cert"
sha256sum "$candidate" | tee "$evidence/candidate.sha256"
python3 "$(dirname "$0")/android-smoke-ui.py" "$version" "$tmp/$old_name" "$candidate" "$evidence"
