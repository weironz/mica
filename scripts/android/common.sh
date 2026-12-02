#!/usr/bin/env bash
# Source from build, sign, or verify (Linux Android SDK Build Tools).
android_tools() {
  tools="${ANDROID_HOME:?请设置 ANDROID_HOME}/build-tools/36.0.0"
  [[ -x "$tools/aapt" && -x "$tools/apksigner" && -x "$tools/zipalign" ]] || {
    echo "Missing Android SDK build-tools;36.0.0" >&2; return 1;
  }
}

android_version_code() {
  # Older arm64 releases added 2000 to Mica's X*10000 + Y*100 + Z.
  # Keep the highest ABI's code now that all architectures share one APK.
  [[ $1 =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]?)\.(0|[1-9][0-9]?)$ ]] || {
    echo "Expected a release version with minor and patch between 0 and 99: $1" >&2; return 1;
  }
  local code=$((10#${BASH_REMATCH[1]} * 10000 + 10#${BASH_REMATCH[2]} * 100 + 10#${BASH_REMATCH[3]} + 2000))
  (( code > 3406 && code <= 2100000000 )) || { echo "Invalid Android upgrade versionCode: $code" >&2; return 1; }
  printf '%s\n' "$code"
}
