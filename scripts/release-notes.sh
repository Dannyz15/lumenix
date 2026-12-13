#!/usr/bin/env bash
# Print the CHANGELOG.md section for a release tag, as the GitHub release body.
#
#   scripts/release-notes.sh v0.3.0        -> the "## [0.3.0]" section
#   scripts/release-notes.sh v0.3.0-rc1    -> the same section, marked as a pre-release
#
# Fails when CHANGELOG.md has no section for the version, so a release never
# goes out without notes.
set -euo pipefail

tag="${1:?usage: release-notes.sh <tag>}"
changelog="${2:-CHANGELOG.md}"
version="${tag#v}"
base="${version%%-*}"

section=$(awk -v want="## [$base]" '
  index($0, want) == 1 { found = 1; next }
  found && /^## \[/ { exit }
  found { print }
' "$changelog")

# Drop leading and trailing blank lines.
section=$(printf '%s\n' "$section" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}')

if [ -z "$section" ]; then
  echo "CHANGELOG.md has no section for $base. Add '## [$base] - <date>' before tagging $tag." >&2
  exit 1
fi

if [ "$version" != "$base" ]; then
  printf '> **Pre-release for testing.** Please report problems in [Issues](https://github.com/Dannyz15/lumenix/issues).\n\n'
fi
printf '%s\n' "$section"
