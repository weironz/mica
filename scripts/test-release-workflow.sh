#!/usr/bin/env bash
# Validate structural and conditional-execution invariants across Ship, Release,
# Release dry-run, and Release canary workflows (pure-Rust fullstack pipeline).
set -euo pipefail
cd "$(dirname "$0")/.."
python3 - <<'PY'
from pathlib import Path
import re

ci_text = Path('.github/workflows/ci.yml').read_text(encoding='utf-8')
release_text = Path('.github/workflows/release.yml').read_text(encoding='utf-8')
release_images_text = Path('.github/workflows/release-images.yml').read_text(encoding='utf-8')
dryrun_text = Path('.github/workflows/release-dryrun.yml').read_text(encoding='utf-8')
ship_text = Path('.github/workflows/ship.yml').read_text(encoding='utf-8')
deploy_text = Path('.github/workflows/deploy.yml').read_text(encoding='utf-8')
canary_text = Path('.github/workflows/release-canary.yml').read_text(encoding='utf-8')

# 0. Validate every workflow YAML file (forbid column-0 heredoc `---`/`...` markers inside block scalars; full PyYAML parse when installed).
for wf in sorted(Path('.github/workflows').glob('*.yml')):
    raw = wf.read_text(encoding='utf-8')
    for idx, line in enumerate(raw.splitlines(), 1):
        if idx > 1 and line in ('---', '...'):
            raise AssertionError(f'{wf}:{idx}: unexpected column-0 YAML document marker `{line}`')
    try:
        import yaml  # type: ignore
    except ImportError:
        yaml = None
    if yaml is not None:
        docs = list(yaml.safe_load_all(raw))
        assert len(docs) == 1 and isinstance(docs[0], dict), f'{wf}: expected exactly 1 YAML mapping document, got {len(docs)}'
print('PASS: all workflow YAMLs pass structural and multi-doc validation')

def job(name: str, workflow: str) -> str:
    match = re.search(
        rf'(?ms)^  {re.escape(name)}:\n.*?(?=^  [a-zA-Z0-9_-]+:\n|\Z)', workflow
    )
    assert match, f'missing {name} job'
    return match.group(0)

# 0b. CI gates heavy jobs behind fast `preflight` (workflow YAML lint + rustfmt fail-fast)
#     and runs script/Ansible/icon checks in parallel `hygiene`.
ci_preflight = job('preflight', ci_text)
assert 'cargo fmt --all --check' in ci_preflight
assert 'test-release-workflow.sh' in ci_preflight
ci_hygiene = job('hygiene', ci_text)
assert 'ansible-core' in ci_hygiene
assert 'build-app-icon.py --check' in ci_hygiene
for gated_job in ('rust', 'client-desktop', 'client-web', 'windows-installer', 'release-cli', 'server-bins'):
    jtxt = job(gated_job, ci_text)
    assert re.search(r'^    needs: \[paths, preflight\]$', jtxt, re.M), f'ci::{gated_job} must depend on [paths, preflight]'
assert not re.search(r'^  mcp:\n', ci_text, re.M), 'ci::mcp should be merged into ci::rust'
ci_rust = job('rust', ci_text)
assert '@modelcontextprotocol/inspector' in ci_rust
ci_client_web = job('client-web', ci_text)
assert 'web-preview-cache-key.sh' in ci_client_web
assert 'MICA_PREVIEW_CACHE_DIR=' in ci_client_web
assert '. -> target' in ci_client_web
ci_container = job('container', ci_text)
assert re.search(r'^    needs: \[paths, client-web, server-bins\]$', ci_container, re.M), 'ci::container must depend on client-web'
ci_win = job('windows-installer', ci_text)
assert "inputs.build_windows_installer && needs.paths.outputs.client == 'true'" in ci_win
assert 'Add-MpPreference -ExclusionPath' in ci_win
assert 'shared-key: mica-rust-win-release' in ci_win
ci_rel_cli = job('release-cli', ci_text)
assert "inputs.build_release_cli && needs.paths.outputs.rust == 'true'" in ci_rel_cli
assert 'Add-MpPreference -ExclusionPath' in ci_rel_cli
ci_bins = job('server-bins', ci_text)
assert 'web-preview-cache-key.sh --server-bins-key' in ci_bins
print('PASS: ci gates heavy jobs behind preflight, splits client-desktop/client-web, merges mcp into rust, and prebuilds release-cli')

# 1. Release dry-run calls release.yml with publish=false.
dry_build = job('build', dryrun_text)
assert 'uses: ./.github/workflows/release.yml' in dry_build
assert 'publish: false' in dry_build
print('PASS: release-dryrun calls release.yml with publish=false')

# 2. Release wires windows fallback/artifact reuse, Defender exclusions, release-images, and publish checks.
rel_win = job('windows', release_text)
assert 'inputs.windows_installer_artifact' in rel_win
assert 'Add-MpPreference -ExclusionPath' in rel_win
assert 'shared-key: mica-rust-win-release' in rel_win
rel_cli = job('cli', release_text)
assert 'inputs.cli_artifact_prefix' in rel_cli
assert 'Add-MpPreference -ExclusionPath' in rel_cli
rel_deb = job('linux-deb', release_text)
assert 'Swatinem/rust-cache@v2' in rel_deb
rel_img = job('images', release_text)
assert 'uses: ./.github/workflows/release-images.yml' in rel_img
assert '!inputs.skip_images' in rel_img
img_job = job('images', release_images_text)
assert 'MICA_PREVIEW_CACHE_DIR=' in img_job
assert 'docker/build-push-action' in img_job

publish = job('publish', release_text)
assert re.search(r'^    needs: \[draft, windows, cli, server, images, linux-deb, android\]$', publish, re.M)
assert 'verify_asset "Mica-${VERSION}-android.apk"' in publish
assert 'verify_asset' in publish and 'generate-notes' in publish
pub_cond = re.search(r'^    if: \$\{\{(.*?)\}\}\s*$', publish, re.M)
assert pub_cond, 'publish has no job condition'
assert '!failure() && !cancelled()' in pub_cond.group(1)
assert 'inputs.publish' in pub_cond.group(1)
print('PASS: release wires Windows artifact reuse, Defender exclusions, release-images, and publish guards')

# 3. Deploy checks expected_previous_tag when running in parallel with release/publish.
dep_job = job('deploy', deploy_text)
assert 'EXPECTED_PREVIOUS_TAG' in dep_job
assert 'releases/latest' in dep_job
print('PASS: deploy guards /releases/latest under both require_latest and expected_previous_tag')

# 4. CI and selected Android acceptance gate promotion. A public release gates production.
ship_ci = job('ci', ship_text)
assert 'build_windows_installer: true' in ship_ci
assert 'build_release_cli: true' in ship_ci
ship_img = job('images', ship_text)
assert 'uses: ./.github/workflows/release-images.yml' in ship_img
assert 'needs: [prepare, ci, promote, android]' in ship_img
assert 'needs.android.result' in job('promote', ship_text)
assert 'uses: ./.github/workflows/android-apk.yml' in job('android', ship_text)
ship_rel = job('release', ship_text)
assert 'needs: [prepare, ci, promote, android]' in ship_rel
assert 'skip_images: true' in ship_rel
assert 'web_bundle_artifact: ${{ needs.ci.outputs.web_bundle_artifact }}' in ship_rel
assert 'server_bins_artifact: ${{ needs.ci.outputs.server_bins_artifact }}' in ship_rel
assert 'windows_installer_artifact: ${{ needs.ci.outputs.windows_installer_artifact }}' in ship_rel
assert 'cli_artifact_prefix: ${{ needs.ci.outputs.cli_artifact_prefix }}' in ship_rel
ship_dep = job('deploy', ship_text)
assert 'uses: ./.github/workflows/deploy.yml' in ship_dep
assert 'needs: [prepare, images, release]' in ship_dep
assert "needs.images.result == 'success'" in ship_dep
assert "needs.release.result == 'success'" in ship_dep
assert 'require_latest: true' in ship_dep
ship_can = job('canary', ship_text)
assert 'uses: ./.github/workflows/release-canary.yml' in ship_can
assert "!inputs.dry_run && needs.release.result == 'success'" in ship_can
ship_clean = job('cleanup', ship_text)
assert 'needs: [prepare, images, release, deploy, canary]' in ship_clean
assert "needs.images.result == 'success'" in ship_clean
assert "needs.deploy.result == 'success' && needs.canary.result == 'success'" in ship_clean
print('PASS: Ship gates promotion on selected Android acceptance and deploys the public release')

# 5. Release canary exposes workflow_call and installs pure-Rust GTK4 deps on Linux.
assert 'workflow_call:' in canary_text
assert 'libgtk-4-1' in canary_text and 'libgtk-3' not in canary_text
print('PASS: release-canary supports workflow_call with pure-Rust GTK4 runtime')
PY

# 6. Verify web-preview-cache-key.sh determinism & output format.
k1=$(bash scripts/web-preview-cache-key.sh)
k2=$(bash scripts/web-preview-cache-key.sh)
[[ "$k1" == "$k2" ]] || { echo "FAIL: web-preview-cache-key.sh is non-deterministic ($k1 vs $k2)" >&2; exit 1; }
[[ "$k1" =~ ^[0-9a-f]{32}$ ]] || { echo "FAIL: unexpected preview key format: $k1" >&2; exit 1; }
wbg=$(bash scripts/web-preview-cache-key.sh --wbg-version)
[[ "$wbg" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "FAIL: unexpected wbg version: $wbg" >&2; exit 1; }
sb1=$(bash scripts/web-preview-cache-key.sh --server-bins-key)
sb2=$(bash scripts/web-preview-cache-key.sh --server-bins-key)
[[ "$sb1" == "$sb2" ]] || { echo "FAIL: --server-bins-key is non-deterministic ($sb1 vs $sb2)" >&2; exit 1; }
[[ "$sb1" =~ ^[0-9a-f]{32}$ ]] || { echo "FAIL: unexpected server-bins key format: $sb1" >&2; exit 1; }
echo "PASS: web-preview-cache-key.sh deterministic (preview=$k1, wbg=$wbg, server-bins=$sb1)"
