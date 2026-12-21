# Local-only stack. Down keeps its named volumes. Reset explicitly discards them.
[CmdletBinding()]
param(
    [ValidateSet("Up", "Check", "Down", "Reset")]
    [string] $Action = "Up",
    [switch] $ConfirmReset,
    [switch] $NoBuild
)

$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "wait-business-api.ps1")
$compose = Join-Path (Split-Path -Parent $PSScriptRoot) "deploy/docker-compose.yml"

function Invoke-DevCompose {
    docker compose -p business-platform-dev -f $compose @args
    if ($LASTEXITCODE -ne 0) {
        throw "Development Compose command failed ($($args[0]))"
    }
}

function Test-DevInfrastructure {
    $running = @(Invoke-DevCompose ps --status running --services)
    foreach ($service in "postgres", "minio", "nats", "business-api") {
        if ($service -notin $running) { throw "Missing development service $service" }
    }

    Wait-BusinessApiReady
    Invoke-DevCompose exec -T postgres pg_isready -U postgres -d enterprise_platform
    Invoke-DevCompose run --rm --no-deps migration /app/migration --backend postgres status
    Invoke-DevCompose run --rm --no-deps --entrypoint /usr/bin/sh minio-init -ec 'mc alias set local http://minio:9000 minioadmin minioadmin >/dev/null && mc stat local/contract-test-bucket >/dev/null'
    $jetStream = Invoke-RestMethod -Uri "http://127.0.0.1:8222/jsz" -TimeoutSec 5
    if ($null -eq $jetStream.config) { throw "JetStream is unavailable" }
    Write-Output "PostgreSQL, migrations, MinIO bucket, JetStream and Business API are ready."
}

if ($Action -eq "Down") {
    Invoke-DevCompose down
    return
}
if ($Action -eq "Reset" -and !$ConfirmReset) {
    throw "Reset deletes all business-platform-dev volumes. Pass -ConfirmReset to confirm."
}
if ($Action -ne "Check") {
    Invoke-DevCompose config --quiet
    if (!$NoBuild) { Invoke-DevCompose build business-api }
    if ($Action -eq "Reset") { Invoke-DevCompose down --volumes }
    Invoke-DevCompose up -d --no-build
}
Test-DevInfrastructure
