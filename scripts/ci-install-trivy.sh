#!/usr/bin/env bash
set -euo pipefail

# Bump the version and upstream release checksum together.
version=0.74.0
sha256=2ae6fe3ee734b7fdf11335663e18c75ea12dccc76062f09f164a3b0f8be4371a
install_dir="$1"
mkdir -p "$install_dir"
archive="$(mktemp)"
trap 'rm -f "$archive"' EXIT

curl -fsSL --retry 3 -o "$archive" \
  "https://github.com/aquasecurity/trivy/releases/download/v${version}/trivy_${version}_Linux-64bit.tar.gz"
printf '%s  %s\n' "$sha256" "$archive" | sha256sum --check
tar -xzf "$archive" -C "$install_dir" trivy
