$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$envFile = if (Test-Path -LiteralPath "deploy/demo/.env") { "deploy/demo/.env" } else { "deploy/demo/.env.example" }
docker compose -f deploy/demo/docker-compose.yml --env-file $envFile up -d --build
if ($LASTEXITCODE -ne 0) {
    throw "Demo stack failed to start"
}

. (Join-Path $PSScriptRoot "wait-business-api.ps1")
Wait-BusinessApiReady

Write-Output "Business Platform demo is ready."
Write-Output "Web URL:       http://localhost:4173"
Write-Output "REST API URL:  http://localhost:3000"
Write-Output "OpenAPI:       http://localhost:3000/openapi.json"
Write-Output "MCP URL:       http://localhost:3100/mcp"
