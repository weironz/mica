#!/usr/bin/env bash
# Native Linux Android build. The released app and Java runtime come from one locked Cargo graph.
set -euo pipefail
# Local release operators may already have these exported in their shell.
unset MICA_ANDROID_KEYSTORE_BASE64 MICA_ANDROID_KEYSTORE_PATH MICA_ANDROID_KEY_ALIAS \
  MICA_ANDROID_STORE_PASSWORD MICA_ANDROID_KEY_PASSWORD MICA_ANDROID_STORE_TYPE
version=${1:?usage: build.sh VERSION OUT_DIR}
mkdir -p "${2:?usage: build.sh VERSION OUT_DIR}"
out=$(cd "$2" && pwd)
cd "$(dirname "$0")/../.."
source scripts/android/common.sh
android_tools
code=$(android_version_code "$version")
[[ "$(bash scripts/manifest-version.sh)" == "$version" ]] || { echo "Candidate version mismatch" >&2; exit 1; }

sdk_jar="$ANDROID_HOME/platforms/android-36/android.jar"
ndk=${ANDROID_NDK_HOME:-"$ANDROID_HOME/ndk/28.2.13676358"}
llvm="$ndk/toolchains/llvm/prebuilt/linux-x86_64"
[[ -f "$sdk_jar" && -x "$llvm/bin/llvm-strip" ]] || { echo "Missing Android API 36 or Linux NDK" >&2; exit 1; }
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
manifest=clients/mica_rust/Cargo.toml
cargo metadata --format-version 1 --locked --manifest-path "$manifest" --filter-platform aarch64-linux-android >"$work/metadata.json"
nsh=$(python3 -c '
import json, pathlib, sys
[host] = [p for p in json.load(open(sys.argv[1]))["packages"] if p["name"] == "nsh-platform-android"]
print(pathlib.Path(host["manifest_path"]).parent / "java")
' "$work/metadata.json")
target_dir=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["target_directory"])' "$work/metadata.json")

mkdir -p "$work/classes" "$work/res/drawable-nodpi" "$work/dex"
# The tracked multi-resolution icon already contains the 256px brand PNG.
python3 - clients/mica_rust/assets/app_icon.ico "$work/res/drawable-nodpi/mica.png" <<'PY'
import pathlib, struct, sys
ico = pathlib.Path(sys.argv[1]).read_bytes()
count = struct.unpack_from("<H", ico, 4)[0]
entries = struct.iter_unpack("<BBBBHHII", ico[6:6+16*count])
size, offset = next((size, off) for w, h, _, _, _, _, size, off in entries if w == h == 0)
image = ico[offset:offset+size]
if not image.startswith(b"\x89PNG\r\n\x1a\n"):
    raise ValueError("Expected PNG icon")
pathlib.Path(sys.argv[2]).write_bytes(image)
PY
mapfile -d '' java_sources < <(find "$nsh" -name '*.java' -print0)
javac --release 17 -encoding UTF-8 -classpath "$sdk_jar" -d "$work/classes" \
  "${java_sources[@]}" packaging/android/MicaApplication.java
jar cf "$work/classes.jar" -C "$work/classes" .
"$tools/d8" --min-api 26 --lib "$sdk_jar" --output "$work/dex" "$work/classes.jar"
"$tools/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tools/aapt2" link -I "$sdk_jar" --manifest packaging/android/AndroidManifest.xml \
  --min-sdk-version 26 --target-sdk-version 36 --version-code "$code" --version-name "$version" \
  -o "$work/base.apk" "$work/res.zip"

build_abi() {
  local abi=$1 triple=$2 clang_target=$3 sysroot_target=$4
  local env_target=${triple//-/_} clang="$llvm/bin/${clang_target}26-clang"
  local includes library libdir="$work/lib/$abi"
  printf '\nBuilding Android %s\n' "$abi"
  if [[ ${GITHUB_ACTIONS:-} == true ]]; then
    printf 'Runner CPUs: %s\n' "$(nproc)"
    df -h "$work" .
  fi
  includes=$("$clang" -print-resource-dir)/include
  env "CARGO_TARGET_${env_target^^}_LINKER=$clang" \
    "CARGO_TARGET_${env_target^^}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-Wl,-z,common-page-size=16384" \
    "CC_${env_target}=$clang" "CXX_${env_target}=${clang}++" "AR_${env_target}=$llvm/bin/llvm-ar" \
    "BINDGEN_EXTRA_CLANG_ARGS_${env_target}=--target=${clang_target}26 --sysroot=\"$llvm/sysroot\" -idirafter \"$includes\"" \
    cargo build --manifest-path "$manifest" --locked --release --lib --target "$triple"
  mkdir -p "$libdir"
  library="$libdir/libnsh.so"
  "$llvm/bin/llvm-strip" --strip-unneeded "$target_dir/$triple/release/libmica_rust.so" -o "$library"
  "$llvm/bin/llvm-nm" -D --defined-only "$library" > "$work/exports"
  grep -Eq ' [TW] JNI_OnLoad$' "$work/exports"
  grep -Eq ' [TW] Java_com_longbridge_nsh_Native_runRust$' "$work/exports"
  "$llvm/bin/llvm-readelf" -d "$library" > "$work/needed"
  if grep -Fq '[libc++_shared.so]' "$work/needed"; then
    cp "$llvm/sysroot/usr/lib/$sysroot_target/libc++_shared.so" "$libdir/"
  fi
}
build_abi arm64-v8a aarch64-linux-android aarch64-linux-android aarch64-linux-android
build_abi armeabi-v7a armv7-linux-androideabi armv7a-linux-androideabi arm-linux-androideabi
build_abi x86_64 x86_64-linux-android x86_64-linux-android x86_64-linux-android
(
  cd "$work/dex"
  zip -q "$work/base.apk" classes*.dex
  cd "$work"
  zip -q -0 base.apk lib/*/*.so
)
"$tools/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
mv "$work/aligned.apk" "$out/Mica-$version-android-unsigned.apk"
