#requires -Version 5.1
[CmdletBinding()]
param([ValidateRange(1, 3600)] [int]$RestartSeconds = 60)

$ErrorActionPreference = 'Stop'

function Get-DevSupervisorKey([string]$Root) {
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [Text.Encoding]::UTF8.GetBytes($Root.ToLowerInvariant().TrimEnd('\', '/'))
        return ([BitConverter]::ToString($hash.ComputeHash($bytes))).Replace('-', '').ToLowerInvariant().Substring(0, 16)
    }
    finally { $hash.Dispose() }
}

function Write-DevSupervisorLog([string]$Log, [string]$Message) {
    $stream = [IO.FileStream]::new($Log, [IO.FileMode]::Append, [IO.FileAccess]::Write, [IO.FileShare]::ReadWrite)
    $writer = [IO.StreamWriter]::new($stream, [Text.UTF8Encoding]::new($false))
    try { $writer.WriteLine("$([datetime]::UtcNow.ToString('o')) $Message") }
    finally { $writer.Dispose() }
}

function Invoke-DevWatchSupervisor([string]$Root, [string]$Worker = '', [int]$RestartDelay = 60) {
    $rootPath = [IO.Path]::GetFullPath($Root)
    if (-not $Worker) { $Worker = Join-Path $rootPath 'scripts/dev-watch.ps1' }
    $key = Get-DevSupervisorKey $rootPath
    $mutex = [Threading.Mutex]::new($false, "Local\crabfarm-build-watch-supervisor-$key")
    $held = $false
    $child = $null
    try {
        try { $held = $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { throw 'A dev watcher supervisor is already active for this checkout.' }
        $workerMutex = [Threading.Mutex]::new($false, "Local\crabfarm-build-watch-$key")
        $workerHeld = $false
        try {
            try { $workerHeld = $workerMutex.WaitOne(0) }
            catch [Threading.AbandonedMutexException] { $workerHeld = $true }
            if (-not $workerHeld) { throw 'A build watcher is already active for this checkout.' }
        }
        finally {
            if ($workerHeld) { $workerMutex.ReleaseMutex() }
            $workerMutex.Dispose()
        }
        $state = Join-Path $rootPath '.dev/build-watch'
        $null = New-Item -ItemType Directory -Force -Path $state
        $stop = Join-Path $state 'stop-request.json'
        if (Test-Path -LiteralPath $stop) { Remove-Item -LiteralPath $stop }
        $log = Join-Path $state 'watch.session.log'
        $status = Join-Path $state 'supervisor.json'
        $pwsh = (Get-Command pwsh -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
        Write-DevSupervisorLog $log "Supervisor started: PID $PID."
        while (-not (Test-Path -LiteralPath $stop)) {
            try {
                $child = Start-Process -FilePath $pwsh -ArgumentList @('-NoLogo', '-NonInteractive',
                    '-WindowStyle', 'Hidden', '-File', ('"' + $Worker + '"'), 'Watch') `
                    -WorkingDirectory $rootPath -WindowStyle Hidden -PassThru `
                    -RedirectStandardOutput (Join-Path $state 'watch.out.log') `
                    -RedirectStandardError (Join-Path $state 'watch.err.log')
                $null = $child.Handle
                @{ supervisorPid = $PID; workerPid = $child.Id; workerStartedUtc = $child.StartTime.ToUniversalTime().ToString('o') } |
                    ConvertTo-Json | Set-Content -LiteralPath $status -Encoding utf8
                Write-DevSupervisorLog $log "Watcher started: PID $($child.Id)."
                $stopAt = [datetime]::MaxValue
                while (-not $child.WaitForExit(1000)) {
                    if (Test-Path -LiteralPath $stop) {
                        if ($stopAt -eq [datetime]::MaxValue) { $stopAt = [datetime]::UtcNow.AddSeconds(90) }
                        if ([datetime]::UtcNow -ge $stopAt) {
                            # Only this supervisor's recorded child can be terminated.
                            $child.Kill()
                            $null = $child.WaitForExit(10000)
                        }
                    }
                }
                $exitCode = $child.ExitCode
                $child.Dispose()
                $child = $null
                if (Test-Path -LiteralPath $stop) { break }
                Write-DevSupervisorLog $log "Watcher exited with code $exitCode; restarting in $RestartDelay seconds."
            }
            catch {
                if ($child -and -not $child.HasExited) { throw }
                if ($child) { $child.Dispose(); $child = $null }
                # Avoid writing exception details or the child environment to logs.
                Write-DevSupervisorLog $log "Watcher launch failed; restarting in $RestartDelay seconds."
            }
            $retryAt = [datetime]::UtcNow.AddSeconds($RestartDelay)
            while ([datetime]::UtcNow -lt $retryAt -and -not (Test-Path -LiteralPath $stop)) {
                Start-Sleep -Milliseconds 500
            }
        }
        Write-DevSupervisorLog $log 'Supervisor stopped by request.'
    }
    finally {
        if ($child) { $child.Dispose() }
        if ($held) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    Invoke-DevWatchSupervisor ([IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))) '' $RestartSeconds
}
