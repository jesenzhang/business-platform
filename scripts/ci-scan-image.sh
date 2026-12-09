#!/usr/bin/env bash
set -euo pipefail

trivy="$1"
image="$2"
report="$3"
mkdir -p "$report"
image_id="$(docker image inspect --format '{{.Id}}' "$image")"
git rev-parse HEAD > "$report/checkout.txt"
docker image inspect --format '{{.Id}} {{.Os}}/{{.Architecture}} {{json .RepoDigests}}' \
  "$image_id" | tee "$report/image.txt"
printf '%s\n' "$image" > "$report/image-reference.txt"

# Keep database refresh enabled and fail on any High/Critical finding.
"$trivy" image --image-src docker --scanners vuln --severity HIGH,CRITICAL \
  --exit-code 1 --format json --output "$report/trivy.json" "$image_id"
