#!/usr/bin/env bash
# Verify the delivered APK itself, including the public certificate of both 0.14.6 APKs.
set -euo pipefail
version=${1:?usage: verify.sh VERSION APK}
apk=${2:?usage: verify.sh VERSION APK}
here=$(cd "$(dirname "$0")" && pwd)
source "$here/common.sh"
android_tools
code=$(android_version_code "$version")
signature=$("$tools/apksigner" verify --verbose --print-certs "$apk")
grep -Fxq 'Verified using v2 scheme (APK Signature Scheme v2): true' <<< "$signature" || {
  echo "APK lacks a verified v2 signature" >&2; exit 1;
}
expected=d161850d4659a0fcaa638aa6f1f4f09ee11d4870e65c7daecb6bf1493e9346f7
actual=$(sed -nE 's/^Signer #[0-9]+ certificate SHA-256 digest: (.*)$/\1/p' <<< "$signature")
[[ $actual == "$expected" ]] || { echo "APK certificate differs from historical Mica releases" >&2; exit 1; }
"$tools/zipalign" -c -P 16 4 "$apk"
badging=$("$tools/aapt" dump badging "$apk")
for field in "package: name='io.github.weironz.mica' versionCode='$code' versionName='$version'" \
  "sdkVersion:'26'" "targetSdkVersion:'36'" "launchable-activity: name='com.longbridge.nsh.AppActivity'"; do
  grep -Fq "$field" <<< "$badging" || { echo "APK manifest does not contain: $field" >&2; exit 1; }
done
if grep -Fxq 'application-debuggable' <<< "$badging"; then echo "APK is debuggable" >&2; exit 1; fi
python3 "$here/verify-native.py" "$apk"
printf 'Verified Android %s (%s), io.github.weironz.mica, signing SHA-256 %s\n' "$version" "$code" "$actual"
