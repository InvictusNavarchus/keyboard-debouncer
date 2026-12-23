#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

if [ "${DRY_RUN:-true}" = true ]; then
    version=Unreleased
else
    version=${NEW_VERSION:?}
fi
bash scripts/release-notes.sh "$version" > /dev/null

bash scripts/validate.sh
