#!/usr/bin/env bash
# Drive the real scripts/ship.sh through a disposable fixture: every stage
# script is a stub that records that it ran, `gh`/`docker`/`uname` are doubles,
# and `git push` goes to a bare repository inside the fixture.
#
# What it pins:
#   - first run executes all pure-Rust ship stages (preflight, artifacts,
#     images, upload, publish) and prints a stage timing summary;
#   - a resume reuses an artifacts build / image push already done for the same
#     commit, and REBUILD=1 forces both;
#   - a refused publish FAILS the run and the summary says which stage failed —
#     not "passed" because errexit was off inside an `if` (the shape of bug the
#     first draft of this train had);
#   - real release-preflight reports every local environment problem in one pass.
set -euo pipefail
source_root=$(cd "$(dirname "$0")/.." && pwd)
temp_parent=$(cd "${TMPDIR:-/tmp}" && pwd -P)
fixture=$(mktemp -d "$temp_parent/mica-ship.XXXXXX")
[[ "$fixture" == "$temp_parent"/mica-ship.* ]] || exit 2
trap 'rm -rf -- "$fixture"' EXIT
version=1.2.3
repo="$fixture/repo"
log="$fixture/calls.log"
mkdir -p "$repo/scripts" "$fixture/bin"
cp "$source_root/scripts/ship.sh" "$source_root/scripts/lib-local.sh" "$repo/scripts/"
for s in release-preflight release release-artifacts release-images release-upload release-publish; do
  cat > "$repo/scripts/$s.sh" <<EOF
#!/usr/bin/env bash
echo "$s \$*" >> "$log"
if [ "$s" = release-publish ] && [ "\${STUB_PUBLISH_FAIL:-}" = 1 ]; then echo 'REFUSED: stub' >&2; exit 1; fi
if [ "$s" = release-artifacts ]; then mkdir -p dist/v$version && git rev-parse HEAD > dist/v$version/.built-from; fi
if [ "$s" = release-images ]; then mkdir -p dist/v$version && git rev-parse HEAD > dist/v$version/.images-pushed; fi
exit 0
EOF
done
cat > "$fixture/bin/gh" <<'EOF'
#!/usr/bin/env bash
case "$*" in
  'auth status') exit 0 ;;
  *) exit 0 ;;
esac
EOF
cat > "$fixture/bin/docker" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
cat > "$fixture/bin/uname" <<'EOF'
#!/usr/bin/env bash
if [ "${STUB_WINDOWS:-}" = 1 ]; then echo MINGW64_NT-10.0; else echo Linux; fi
EOF
chmod +x "$fixture/bin/"* "$repo/scripts/"*.sh
printf 'dist/\n' > "$repo/.gitignore"
git init -q --bare "$fixture/origin.git"
git -C "$repo" init -q -b main
git -C "$repo" config user.name 'Ship fixture'
git -C "$repo" config user.email 'ship@example.invalid'
git -C "$repo" add -A
git -C "$repo" commit -qm fixture
git -C "$repo" tag "v$version"
git -C "$repo" remote add origin "$fixture/origin.git"

ship() { (cd "$repo" && PATH="$fixture/bin:$PATH" bash scripts/ship.sh "$version"); }
ran() { grep -q "^$1 " "$log"; }

# 1. First run from an existing tag: everything builds and publishes.
: > "$log"
ship > "$fixture/out1" 2>&1 || { cat "$fixture/out1"; echo 'FAIL: first run failed' >&2; exit 1; }
for s in release-preflight release-artifacts release-images release-upload release-publish; do
  ran "$s" || { echo "FAIL: first run skipped $s" >&2; exit 1; }
done
grep -q 'total' "$fixture/out1" || { echo 'FAIL: no stage-time summary' >&2; exit 1; }

# 2. Resume on the same commit: artifacts and images are reused, not rebuilt.
: > "$log"
ship > "$fixture/out2" 2>&1
! ran release-artifacts && ! ran release-images || { echo 'FAIL: resume rebuilt work already done for this commit' >&2; exit 1; }
grep -q 'reused' "$fixture/out2" || { echo 'FAIL: the summary does not say what was reused' >&2; exit 1; }

# Enabling Android on resume must fill in an APK missing from the original build.
: > "$log"
MICA_BUILD_ANDROID=1 ship > "$fixture/android" 2>&1
ran release-artifacts || { echo 'FAIL: reused a build without the requested Android APK' >&2; exit 1; }

# 3. REBUILD=1 forces both.
: > "$log"
REBUILD=1 ship > /dev/null 2>&1
ran release-artifacts && ran release-images || { echo 'FAIL: REBUILD=1 did not rebuild' >&2; exit 1; }

# 4. A refused publish fails the run, and the summary names the stage.
status=0
STUB_PUBLISH_FAIL=1 ship > "$fixture/out4" 2>&1 || status=$?
[ "$status" != 0 ] || { echo 'FAIL: a refused publish counted as success' >&2; exit 1; }
grep -Eq 'publish +FAILED' "$fixture/out4" || { cat "$fixture/out4"; echo 'FAIL: summary does not name the failed stage' >&2; exit 1; }
! grep -q 'is published' "$fixture/out4" || { echo 'FAIL: claimed published after a refusal' >&2; exit 1; }

# 5. The real preflight reports every problem in one refusal: here gh cannot
#    reach the API, Inno Setup is missing and Docker is down, all at once.
cp "$source_root/scripts/release-preflight.sh" "$repo/scripts/release-preflight.sh"
cat > "$fixture/bin/gh" <<'EOF'
#!/usr/bin/env bash
case "$*" in 'auth status') exit 0 ;; *) exit 1 ;; esac
EOF
cat > "$fixture/bin/docker" <<'EOF'
#!/usr/bin/env bash
exit 1
EOF
status=0
(cd "$repo" && PATH="$fixture/bin:$PATH" STUB_WINDOWS=1 ISCC="$fixture/no-iscc" MICA_MIN_FREE_GB=0 \
  bash scripts/release-preflight.sh "$version") > "$fixture/out5" 2>&1 || status=$?
[ "$status" != 0 ] || { echo 'FAIL: preflight passed a broken machine' >&2; exit 1; }
for needle in 'GitHub API' 'Inno Setup' 'Docker is not running'; do
  grep -q "$needle" "$fixture/out5" || { cat "$fixture/out5"; echo "FAIL: preflight did not report '$needle' alongside the others" >&2; exit 1; }
done

# 5b. Preflight also reports missing wasm-opt / brotli when IMAGES=1.
cat > "$fixture/bin/wasm-opt" <<'EOF'
#!/usr/bin/env bash
echo 'wasm-opt version 117'
EOF
chmod +x "$fixture/bin/wasm-opt"
status=0
(cd "$repo" && PATH="$fixture/bin:$PATH" STUB_WINDOWS=1 ISCC="$fixture/no-iscc" MICA_MIN_FREE_GB=0 \
  bash scripts/release-preflight.sh "$version") > "$fixture/out5b" 2>&1 || status=$?
[ "$status" != 0 ] || { echo 'FAIL: preflight accepted wasm-opt 117' >&2; exit 1; }
grep -q 'binaryen >= 118' "$fixture/out5b" || { cat "$fixture/out5b"; echo 'FAIL: preflight did not reject wasm-opt < 118' >&2; exit 1; }

# 6. Real release-images.sh retries transient docker push failures and reuses
#    already-built images on resume without re-running build-web-rust / docker build.
img_repo="$fixture/img-repo"
img_log="$fixture/img-calls.log"
img_push_count="$fixture/img-push-count"
mkdir -p "$img_repo/scripts" "$img_repo/deploy/docker" "$fixture/img-bin" "$fixture/images/html"
cp "$source_root/scripts/release-images.sh" "$source_root/scripts/package-server.sh" "$source_root/scripts/lib-local.sh" "$img_repo/scripts/"
cp -R "$source_root/deploy/binary" "$img_repo/deploy/"
cp "$source_root/deploy/docker/nginx.conf" "$img_repo/deploy/docker/"
echo server > "$fixture/images/mica-server"
echo page > "$fixture/images/html/index.html"
cat > "$img_repo/scripts/manifest-version.sh" <<EOF
#!/usr/bin/env bash
echo "$version"
EOF
cat > "$img_repo/scripts/check-migration-tracking.sh" <<'EOF'
#!/usr/bin/env bash
exit 0
EOF
cat > "$img_repo/scripts/build-web-rust.sh" <<EOF
#!/usr/bin/env bash
echo "build-web-rust" >> "$img_log"
exit 0
EOF
cat > "$fixture/img-bin/docker" <<EOF
#!/usr/bin/env bash
echo "docker \$1 \$2" >> "$img_log"
case "\$1" in
  info | build) exit 0 ;;
  image)
    if [ "\${STUB_IMAGES_PRESENT:-0}" = 1 ]; then exit 0; else exit 1; fi
    ;;
  push)
    n=\$(cat "$img_push_count" 2>/dev/null || echo 0)
    n=\$((n + 1))
    echo "\$n" > "$img_push_count"
    if [ "\$n" = 1 ]; then echo "transient timeout" >&2; exit 1; fi
    exit 0
    ;;
  create) echo container ;;
  cp) tar -C "$fixture/images" -cf - "\$(basename "\$2")" ;;
  *) exit 0 ;;
esac
EOF
chmod +x "$img_repo/scripts/"*.sh "$fixture/img-bin/docker"
printf 'dist/\n' > "$img_repo/.gitignore"
git -C "$img_repo" init -q -b main
git -C "$img_repo" config user.name 'Ship fixture'
git -C "$img_repo" config user.email 'ship@example.invalid'
git -C "$img_repo" add -A
git -C "$img_repo" commit -qm fixture
git -C "$img_repo" tag "v$version"

: > "$img_log"
(cd "$img_repo" && PATH="$fixture/img-bin:$PATH" PUSH_RETRY_DELAY=0 bash scripts/release-images.sh "$version") \
  > "$fixture/out6" 2>&1 || { cat "$fixture/out6"; echo 'FAIL: release-images did not recover from transient push failure' >&2; exit 1; }
grep -q '^build-web-rust$' "$img_log" || { echo 'FAIL: first release-images run skipped build-web-rust' >&2; exit 1; }
[ -s "$img_repo/dist/v$version/.images-built" ] && [ -s "$img_repo/dist/v$version/.images-pushed" ] \
  || { echo 'FAIL: release-images did not write both .images-built and .images-pushed' >&2; exit 1; }
(cd "$img_repo/dist/v$version" && sha256sum -c sha256-linux-server.txt >/dev/null) \
  && tar -tzf "$img_repo/dist/v$version/mica-server-$version-linux-x64.tar.gz" > "$fixture/package" \
  && grep -qx "mica-server-$version/mica-server" "$fixture/package" \
  && grep -qx "mica-server-$version/web/index.html" "$fixture/package" \
  || { echo 'FAIL: release-images did not package the server and web app of the images' >&2; exit 1; }

# Resume with .images-built present: must skip build-web-rust and docker build, only push.
: > "$img_log"
rm -f "$img_repo/dist/v$version/.images-pushed" "$img_push_count"
(cd "$img_repo" && PATH="$fixture/img-bin:$PATH" STUB_IMAGES_PRESENT=1 PUSH_RETRY_DELAY=0 bash scripts/release-images.sh "$version") \
  > "$fixture/out6b" 2>&1 || { cat "$fixture/out6b"; echo 'FAIL: release-images resume failed' >&2; exit 1; }
! grep -q '^build-web-rust$' "$img_log" && ! grep -q '^docker build ' "$img_log" \
  || { cat "$img_log"; echo 'FAIL: release-images resume rebuilt already-built images' >&2; exit 1; }
grep -q '^docker push ' "$img_log" || { echo 'FAIL: release-images resume did not push' >&2; exit 1; }

echo "PASS: ship executes all stages, resumes without rebuilding, retries image pushes, and fails loudly on a refused publish"
