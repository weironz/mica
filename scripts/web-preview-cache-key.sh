#!/usr/bin/env bash
# Compute a content-addressed cache key for the lazy mica_preview/{math,mermaid}
# WASM builds, ignoring unrelated workspace version bumps in Cargo.lock.
# Pass `--wbg-version` to print the locked wasm-bindgen version for web-tools caching.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ "${1:-}" == "--wbg-version" ]]; then
  awk '/^name = "wasm-bindgen"$/ { found=1; next } found && /^version = / { gsub(/"/, "", $3); print $3; found=0; exit }' clients/mica_rust/Cargo.lock
  exit 0
fi

if [[ "${1:-}" == "--server-bins-key" ]]; then
  python3 - <<'PY'
import hashlib
from pathlib import Path
import tomllib

h = hashlib.sha256()
h.update(b"TOOLCHAIN:\n")
h.update(Path("rust-toolchain.toml").read_bytes())
h.update(b"\n")

# Hash all external crate pins + workspace dependency edges while stripping
# workspace package version strings so version bumps on Ship keep the cache hot.
root_lock = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))
entries = []
for pkg in root_lock.get("package", []):
    name = pkg.get("name", "")
    if "source" in pkg:
        entries.append((
            name,
            pkg.get("version", ""),
            pkg.get("source", ""),
            pkg.get("checksum", ""),
            tuple(sorted(pkg.get("dependencies", []))),
        ))
    else:
        deps = tuple(sorted(d.split(" ", 1)[0] for d in pkg.get("dependencies", [])))
        entries.append((name, "workspace", "", "", deps))
entries.sort()
for entry in entries:
    h.update(repr(entry).encode("utf-8"))
    h.update(b"\n")
print(h.hexdigest()[:32])
PY
  exit 0
fi

python3 - <<'PY'
import hashlib
import os
from pathlib import Path
import tomllib

h = hashlib.sha256()

def feed_file(path: Path, label: str) -> None:
    h.update(f"FILE:{label}\n".encode("utf-8"))
    h.update(path.read_bytes())
    h.update(b"\n")

# 1. Toolchain, build tools installer, and WASM build script.
for rel in ("rust-toolchain.toml", "scripts/install-web-tools.sh", "scripts/build-web-rust.sh"):
    feed_file(Path(rel), rel)

# 2. Pinned wasm-bindgen CLI version from client lockfile (independent of client app version).
client_lock = tomllib.loads(Path("clients/mica_rust/Cargo.lock").read_text(encoding="utf-8"))
wbg_versions = [p["version"] for p in client_lock.get("package", []) if p.get("name") == "wasm-bindgen"]
assert wbg_versions, "wasm-bindgen missing from clients/mica_rust/Cargo.lock"
h.update(f"WBG:{','.join(sorted(wbg_versions))}\n".encode("utf-8"))

# 3. Root Cargo.lock: all external packages + mica-md / mica-md-wasm dependency graphs.
# Unrelated workspace crates (e.g. mica-api-server version bump on Ship) are excluded.
root_lock = tomllib.loads(Path("Cargo.lock").read_text(encoding="utf-8"))
lock_entries = []
for pkg in root_lock.get("package", []):
    name = pkg.get("name", "")
    if "source" in pkg:
        lock_entries.append((
            name,
            pkg.get("version", ""),
            pkg.get("source", ""),
            pkg.get("checksum", ""),
            tuple(sorted(pkg.get("dependencies", []))),
        ))
    elif name in ("mica-md", "mica-md-wasm"):
        lock_entries.append((
            name,
            pkg.get("version", ""),
            "workspace",
            "",
            tuple(sorted(pkg.get("dependencies", []))),
        ))
lock_entries.sort()
for entry in lock_entries:
    h.update(repr(entry).encode("utf-8"))
    h.update(b"\n")

# 4. Source & manifest files under crates/md-core and crates/md-wasm.
src_files = []
skip_dirs = {"target", "__pycache__", ".git"}
for root_name in ("crates/md-core", "crates/md-wasm"):
    root = Path(root_name)
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = sorted(d for d in dirnames if d not in skip_dirs)
        for fn in sorted(filenames):
            if fn.endswith((".tmp", ".bak")) or fn == ".DS_Store":
                continue
            p = Path(dirpath) / fn
            src_files.append(p)

for p in sorted(src_files, key=lambda x: x.as_posix()):
    feed_file(p, p.as_posix())

print(h.hexdigest()[:32])
PY
