# Reproducible Build Instructions for Mica Web Clipper (Firefox AMO Review)

This extension bundles a locally compiled WebAssembly module (`wasm/mica_md_bg.wasm`) built from the open-source Rust Markdown engine (`crates/md-core` + `crates/md-wasm`) alongside TypeScript extension code (`Web-Clipper/src`). No remote code or obfuscation is used.

## Environment Requirements

- OS: Linux (Ubuntu 24.04 recommended), macOS, or Windows (Git Bash)
- Rust toolchain: pinned in `rust-toolchain.toml` with target `wasm32-unknown-unknown`
- `wasm-bindgen-cli`: exact version pinned in `Cargo.lock` (checked automatically by `scripts/check-md-wasm-toolchain.sh`)
- `jq` and `gzip`
- Node.js >= 20 and npm >= 10

## Step-by-Step Build

1. Install the Rust target and exact `wasm-bindgen-cli` version matching `Cargo.lock`:

```bash
rustup target add wasm32-unknown-unknown
WASM_BINDGEN_VER=$(awk '/^name = "wasm-bindgen"$/ { found=1; next } found && /^version = / { gsub(/"/, "", $3); print $3; found=0 }' Cargo.lock)
cargo install wasm-bindgen-cli --version "$WASM_BINDGEN_VER" --locked
```

2. Build the Rust Markdown WebAssembly engine (`packages/mica-md-js/dist/web/mica_md_bg.wasm` and `mica_md.js`):

```bash
bash scripts/build-md-npm.sh
```

3. Install extension build dependencies and compile the Firefox MV3 package:

```bash
cd Web-Clipper
npm ci
npm run build
```

4. Output artifacts:
   - Unpacked Firefox extension directory: `Web-Clipper/dist/firefox/`
   - Signed/submission archive: `Web-Clipper/dist/mica-web-clipper-firefox-v<version>.zip`

5. Optional verification tests (runs real `mica-md` WASM end-to-end tests):

```bash
npm run typecheck
npm test
```
