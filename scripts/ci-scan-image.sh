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

# Keep the complete package inventory for the SBOM, including unaffected packages.
"$trivy" image --image-src docker --scanners vuln --severity HIGH,CRITICAL \
  --ignorefile /dev/null --list-all-pkgs --format json --output "$report/trivy.json" "$image_id"
"$trivy" version --format json > "$report/trivy-version.json"

jq -e --arg image_id "$image_id" '
  .Metadata.ImageID == $image_id
  and (.Metadata.OS.Family | type == "string" and length > 0)
  and any(.Results[]?; .Class == "os-pkgs" and (.Packages | length > 0))
' "$report/trivy.json" >/dev/null || { echo "::error::Image scan is missing its expected identity or OS inventory"; exit 1; }

"$trivy" convert --format cyclonedx --output "$report/sbom.cdx.json" "$report/trivy.json"
jq -e '.bomFormat == "CycloneDX" and (.components | length > 0)' "$report/sbom.cdx.json" >/dev/null

findings="$(jq '[.Results[]?.Vulnerabilities[]? | select(.Severity == "HIGH" or .Severity == "CRITICAL")] | length' "$report/trivy.json")"
if (( findings > 0 )); then
  echo "::error::$findings High/Critical findings in $image_id"
  exit 1
fi
echo "No High/Critical findings in $image_id"
