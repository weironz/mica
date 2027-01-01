#!/bin/sh
# Mica CLI installer for Linux and macOS.
#
#   curl -fsSL https://raw.githubusercontent.com/weironz/mica/main/install.sh | sh
#
# Re-run any time to update to the latest release. To pin a version:
#   MICA_VERSION=0.5.4 curl -fsSL https://raw.githubusercontent.com/weironz/mica/main/install.sh | sh
#
# Installs `mica` to ~/.local/bin (override with MICA_BIN_DIR). Downloads the
# prebuilt binary from the GitHub release — nothing is built.
set -eu

repo="weironz/mica"
os="$(uname -s)"
arch="$(uname -m)"

# Only the platforms the release CI actually builds are supported.
case "$os" in
  Linux)
    case "$arch" in
      x86_64 | amd64) suffix="linux-x64" ;;
      *) echo "no prebuilt mica for linux/$arch — build from source: cargo build --release -p mica" >&2; exit 1 ;;
    esac ;;
  Darwin)
    case "$arch" in
      arm64 | aarch64) suffix="macos-arm64" ;;
      *) echo "prebuilt mica is Apple Silicon only (got macOS/$arch) — build from source: cargo build --release -p mica" >&2; exit 1 ;;
    esac ;;
  *) echo "unsupported OS: $os" >&2; exit 1 ;;
esac

version="${MICA_VERSION:-}"
version="${version#v}"
if [ -z "$version" ]; then
  # Pull just the tag_name out of the latest-release JSON — no jq dependency.
  tag="$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest" \
    | grep '"tag_name"' | head -1 | sed -E 's/.*"tag_name" *: *"([^"]+)".*/\1/')"
  [ -n "$tag" ] || { echo "could not resolve the latest release" >&2; exit 1; }
  version="${tag#v}"
fi

base="https://github.com/$repo/releases/download/v${version}"
dir="${MICA_BIN_DIR:-$HOME/.local/bin}"
dest="$dir/mica"

echo "Installing mica ${version} -> ${dest}"
mkdir -p "$dir"
# Download BESIDE the target, then rename into place — never straight onto
# "$dest". `curl -o` truncates the file in place, and Linux refuses that for a
# binary something is currently executing: "Text file busy" (ETXTBSY). Anyone
# actually using this has an MCP client holding mica open, which is the
# normal state — so "re-run to update" broke for exactly the people it mattered
# to. Measured in a container: the in-place write fails, the rename succeeds and
# the already-running process keeps its inode.
#
# install.ps1 fixed the same bug for Windows long before this; the POSIX half
# never got the same treatment. Same fix, same reason, one platform late.
tmp="$dest.new.$$"
# Up to 0.15.27 the command was called mica-cli, and so were its release assets.
curl -fsL "$base/mica-${version}-${suffix}" -o "$tmp" \
  || curl -fSL "$base/mica-cli-${version}-${suffix}" -o "$tmp"
chmod +x "$tmp"
mv -f "$tmp" "$dest"

case ":$PATH:" in
  *":$dir:"*) : ;;
  *) echo "Note: $dir is not on your PATH. Add it, e.g.:  export PATH=\"$dir:\$PATH\"" ;;
esac

"$dest" --version || true
echo ""
echo "Installed. Next:"
echo "  mica auth login --server https://your-server.example.com --email you@example.com"
echo "Re-run this line any time to update."
if [ -e "$dir/mica-cli" ]; then
  echo ""
  echo "mica-cli is now called mica. The old $dir/mica-cli is still there:"
  echo "point scripts and MCP client configs at $dest, then delete it."
fi
