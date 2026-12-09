#!/usr/bin/env bash
# Stamp the aec-studio package version from a release tag.
#
#   scripts/ci/stamp_version.sh <version>       # e.g. 0.22.0, 0.22.0-rc.1

set -euo pipefail

VERSION="${1:?usage: stamp_version.sh <version>}"

CURRENT=$(cargo metadata --no-deps --format-version=1 \
    | jq -r '.packages[] | select(.name == "aec-studio") | .version')

if [[ "$VERSION" == "$CURRENT" ]]; then
    echo "Version already $VERSION, nothing to stamp."
    exit 0
fi

perl -i -pe 'if (!$done && /^version = "/) { s/^version = ".*"/version = "'"$VERSION"'"/; $done=1 }' Cargo.toml

echo "Stamped aec-studio: $CURRENT -> $VERSION"
