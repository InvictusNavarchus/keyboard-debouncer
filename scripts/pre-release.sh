#!/usr/bin/env bash
# cargo-release's pre-release-hook: the last gate before the commit and tag.
set -euo pipefail
cd "$(dirname "$0")/.."

# A dry run does not write the changelog rollover, so the section to check is
# still called Unreleased.
if [ "${DRY_RUN:-true}" = true ]; then
  section=Unreleased
else
  section=${NEW_VERSION:?}
fi
bash scripts/release-notes.sh "$section" >/dev/null

# HEAD is still the last ordinary commit here. Requiring its CI run catches
# failures that only occur on GitHub's runners, and rejects unpushed commits.
head=$(git rev-parse HEAD)
passed=$(gh run list --workflow ci.yml --branch master --event push \
  --commit "$head" --status success --limit 1 --json databaseId --jq length)
if [ "$passed" != 1 ]; then
  echo "error: no successful CI run on master for $head" >&2
  echo "Push it and wait for ci.yml to pass, then release again." >&2
  exit 1
fi

bash scripts/validate.sh
