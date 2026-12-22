#!/usr/bin/env bash
# Package a self-contained reproducible source archive for Firefox AMO review.
# Includes the exact Rust `crates/md-core` + `crates/md-wasm` sources, pinned
# `rust-toolchain.toml` & `Cargo.lock`, and `Web-Clipper/` sources (no build
# artifacts or `node_modules`).
set -euo pipefail

cd "$(dirname "$0")/../.."
repo_root=$(pwd)
version=$(node -e "console.log(JSON.parse(require('fs').readFileSync('Web-Clipper/package.json','utf8')).version)")
out_zip="$repo_root/Web-Clipper/dist/mica-web-clipper-amo-source-v${version}.zip"
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT

mkdir -p "$repo_root/Web-Clipper/dist"

# Minimal workspace Cargo.toml containing only the crates needed to build `mica-md-wasm`.
cat > "$staging/Cargo.toml" <<'EOF'
[workspace]
resolver = "2"
members = [
  "crates/md-core",
  "crates/md-wasm",
]

[workspace.package]
edition = "2024"
license = "MIT OR Apache-2.0"
rust-version = "1.88"

[workspace.dependencies]
serde = { version = "1", features = ["derive"] }
serde_json = "1"
wasm-bindgen = "0.2.129"
EOF

cp rust-toolchain.toml Cargo.lock "$staging/"
cp Web-Clipper/BUILD.md "$staging/BUILD.md"

mkdir -p "$staging/scripts" "$staging/crates" "$staging/packages/mica-md-js" "$staging/Web-Clipper"
cp scripts/build-md-npm.sh scripts/check-md-wasm-toolchain.sh scripts/lib-local.sh "$staging/scripts/"
cp -R crates/md-core crates/md-wasm "$staging/crates/"
cp packages/mica-md-js/package.json "$staging/packages/mica-md-js/"

# Copy Web-Clipper source files (excluding generated dist/ and node_modules/)
for item in package.json package-lock.json tsconfig.json README.md BUILD.md assets manifests scripts src tests; do
  if [ -e "Web-Clipper/$item" ]; then
    cp -R "Web-Clipper/$item" "$staging/Web-Clipper/"
  fi
done

rm -f "$out_zip"
if command -v zip >/dev/null 2>&1; then
  (cd "$staging" && zip -r -q "$out_zip" .)
else
  powershell.exe -NoProfile -Command "Compress-Archive -Path '$(cygpath -w "$staging")\\*' -DestinationPath '$(cygpath -w "$out_zip")' -Force"
fi

echo "==> Firefox AMO source archive ready: Web-Clipper/dist/$(basename "$out_zip")"
