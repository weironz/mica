#!/usr/bin/env bash
# Keep signing material confined to this step. Only verified APKs replace the public output.
set +x
set -euo pipefail
umask 077
version=${1:?usage: sign.sh VERSION OUT_DIR}
out=$(cd "${2:?usage: sign.sh VERSION OUT_DIR}" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
source "$here/common.sh"
android_tools
android_version_code "$version" >/dev/null
name="Mica-$version-android.apk"
work=$(mktemp -d "$out/.android-sign.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
store=${MICA_ANDROID_KEYSTORE_PATH:-}
if [[ -z $store ]]; then
  : "${MICA_ANDROID_KEYSTORE_BASE64:?missing release keystore}"
  store="$work/store"
  printf '%s' "$MICA_ANDROID_KEYSTORE_BASE64" | base64 --decode > "$store"
fi
unset MICA_ANDROID_KEYSTORE_BASE64
: "${MICA_ANDROID_KEY_ALIAS:?missing release alias}" "${MICA_ANDROID_STORE_PASSWORD:?missing keystore password}" "${MICA_ANDROID_KEY_PASSWORD:?missing key password}"
"$tools/apksigner" sign --ks "$store" --ks-type "${MICA_ANDROID_STORE_TYPE:-PKCS12}" \
  --ks-key-alias "$MICA_ANDROID_KEY_ALIAS" --ks-pass env:MICA_ANDROID_STORE_PASSWORD \
  --key-pass env:MICA_ANDROID_KEY_PASSWORD --v2-signing-enabled true --v3-signing-enabled true --v4-signing-enabled false \
  --out "$work/$name" "$out/Mica-$version-android-unsigned.apk"
unset MICA_ANDROID_KEY_ALIAS MICA_ANDROID_STORE_PASSWORD MICA_ANDROID_KEY_PASSWORD
bash "$here/verify.sh" "$version" "$work/$name"
(cd "$work" && sha256sum "$name" >sha256-android.txt)
mv "$work/$name" "$work/sha256-android.txt" "$out/"
