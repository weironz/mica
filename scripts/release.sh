#!/usr/bin/env bash
# The whole pre-tag half of docs/ops/release.md as ONE command.
#
#   just release 0.13.28
#
# It exists because of one specific failure mode. The Postgres-backed tests SKIP
# when DATABASE_URL is unset, and a skipped test reports as PASSED — so "I ran
# the tests" and "the tests ran" were different facts, with nothing between them
# but a human remembering the difference. That memory failed often enough to be
# written into CLAUDE.md as a reminder, which is the tell: a rule that needs a
# reminder is not a rule, it is a hope.
#
# So the gate is not "release-check exists and you should run it". The gate is
# that bumping, checking, committing and tagging are ONE step with the check in
# the middle. There is no ordering left to get wrong and nothing to remember.
# `just release-check` still exists to run on its own.
#
# ORDER MATTERS, and it is the opposite of what the old doc string said: bump
# FIRST. release-check asserts the three version numbers agree, which they only
# do after the bump — run it before and it fails on the state it is meant to
# create.
#
# Deliberately NOT gated on docs/plans/roadmap.md being touched. Not every release
# closes a roadmap item, so that gate would fire on releases where nothing is
# wrong, and an alarm that cries wolf gets silenced — the same reason the CI
# compose-drift check had to go. It stays a step in docs/ops/release.md.
set -euo pipefail
[ -d "/c/Program Files/Git/usr/bin" ] && PATH="/c/Program Files/Git/usr/bin:$PATH"

version=$1
tag="v$version"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] \
  || { echo "REFUSED: want X.Y.Z with no leading v (got: $version)" >&2; exit 1; }

bash scripts/check-migration-tracking.sh

# What the bump edits, BY NAME. Declared before the gate because two later steps
# need the same list: the commit, and the failure report when the gate refuses —
# "which of my files did this script touch?" has to stay answerable afterwards.
#
# The two quickstart docs are on it because release-bump moves their `RELEASE=`
# pin: the gate requires those docs to name the version being released, so a bump
# that skipped them could never pass its own gate (#125).
bump_files=(Cargo.toml Cargo.lock clients/mica_rust/Cargo.toml clients/mica_rust/Cargo.lock clients/mica_rust/installer/mica.iss README.md docs/ops/deploy.md)

# Refuse on a dirty tree BEFORE touching anything: the bump edits six files, and
# once it has, "what did I have uncommitted?" is no longer answerable.
git diff --quiet && git diff --cached --quiet \
  || { echo "REFUSED: working tree is dirty — commit or stash first" >&2; exit 1; }

git rev-parse -q --verify "refs/tags/$tag" >/dev/null \
  && { echo "REFUSED: tag $tag already exists locally" >&2; exit 1; }
git ls-remote --exit-code --tags origin "$tag" >/dev/null 2>&1 \
  && { echo "REFUSED: tag $tag exists on origin — that version is published" >&2; exit 1; }

echo "==> 1/4  bump"
bash scripts/release-bump.sh "$version"

echo "==> 2/4  gate (this is the part that used to be skippable)"
# Diagnosis, NOT rollback. A refusal here usually means something real is wrong
# in the tree — and the owner may have edits in it by now — so the bump stays
# exactly where it is, named, with both ways forward printed. Reverting
# automatically could destroy work that arrived while the gate ran.
if ! bash scripts/release-check.sh; then
  {
    echo
    echo "REFUSED: the gate failed. Nothing was committed or tagged."
    echo
    echo "  The bump to $version is still in the working tree, uncommitted:"
    printf '    %s\n' "${bump_files[@]}"
    echo
    echo "  Fix what the gate reported, then finish by hand:"
    echo "      bash scripts/release-check.sh"
    echo "      git add -- ${bump_files[*]}"
    echo "      git commit -m \"chore(release): $version\" -- ${bump_files[*]}"
    echo "      git tag $tag"
    echo
    echo "  Or discard the bump and start over (nothing else is touched):"
    echo "      git checkout -- ${bump_files[*]}"
    echo "      just release $version"
  } >&2
  exit 1
fi

echo "==> 3/4  commit"
# The bump's files BY NAME, not `git add -A`. The tree was clean at the start,
# but the gate takes ~15 minutes and the tree is not frozen while it runs:
# 2026-10-20, an uncommitted ansible/deploy.yml edit that was still waiting on
# the owner's decision was written during the 0.13.59 gate, `-A` swept it into
# "chore(release): 0.13.59", and it reached main unreviewed. Anything else that
# changed meanwhile now stays in the working tree, visible, for its own commit.
git add -- "${bump_files[@]}"
git commit -q -m "chore(release): $version" -- "${bump_files[@]}"
if ! { git diff --quiet && git diff --cached --quiet; }; then
  echo "  NOTE: other files changed while the gate ran; they were left out of this commit:"
  git status --short
fi

echo "==> 4/4  tag"
git tag "$tag"

cat <<EOF

  $version is committed and tagged locally. Nothing has been pushed.

  Pushing does NOT auto-trigger a release (docs/ops/release.md). Next steps:
      git push origin main $tag
      just ship $version   # resumes from tag: artifacts → images → upload → publish
  (or run 'just release-artifacts / release-images / release-upload / release-publish' individually).

  Then deploy:
      just deploy-prod $version --check --diff
      just deploy-prod $version

  Before pushing, check that this release's roadmap entries are moved out of
  docs/plans/roadmap.md into docs/plans/roadmap-done.md.
EOF
