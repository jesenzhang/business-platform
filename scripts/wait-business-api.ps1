# Dot-source from local launchers. The API's /health/live also answers 200 during startup.
function Wait-BusinessApiReady {
    param([int] $TimeoutSeconds = 180)

    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        try {
            $ready = Invoke-RestMethod -Uri "http://127.0.0.1:3000/health/ready" -TimeoutSec 5
            if ($ready.status -ceq "ready") { return }
        } catch {
            # A missing listener and HTTP 503 are both expected during startup.
        }
        Start-Sleep -Seconds 2
    } while ($timer.Elapsed.TotalSeconds -lt $TimeoutSeconds)

    throw "Business API readiness timed out. Check the business-api and migration logs."
}
