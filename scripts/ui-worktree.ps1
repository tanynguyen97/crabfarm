param(
    [ValidateSet('Start', 'Stop', 'Status', 'Build', 'Test', 'TestUnit', 'VerifyBuild', 'VerifyClippy', 'VerifyTest', 'VerifyCheck')]
    [string]$Action = 'Status'
)

$ErrorActionPreference = 'Stop'

function Get-ApplicationPath([string]$Name) {
    # Several PATH entries can resolve to the same application name (for example
    # the crabfarm cargo routing wrapper plus the rustup cargo shim). Taking the
    # first match keeps PATH precedence, and returning one string keeps the value
    # usable as a single -FilePath.
    $command = Get-Command $Name -CommandType Application -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if (-not $command) { throw "No '$Name' application was found on PATH." }
    return $command.Source
}

function Get-WorktreeKey([string]$Root) {
    $canonical = [IO.Path]::GetFullPath($Root).TrimEnd('\', '/')
    if ($IsWindows) { $canonical = $canonical.ToLowerInvariant() }
    $bytes = [Text.Encoding]::UTF8.GetBytes($canonical)
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($bytes)).ToLowerInvariant().Substring(0, 16)
}

function Get-RecordedUi([object]$Record) {
    if ($null -eq $Record) { return $null }
    $process = Get-Process -Id $Record.pid -ErrorAction SilentlyContinue
    if ($null -eq $process) { return $null }
    $null = $process.Handle
    # PID reuse must never allow a stop to target another process.
    if ($process.StartTime.ToUniversalTime().Ticks.ToString() -ne $Record.started -or
        $process.Path -ne $Record.executable) { return $null }
    return $process
}

function Stop-RecordedUi([object]$Record) {
    $process = Get-RecordedUi $Record
    if ($process) {
        try {
            if (-not $process.HasExited) { $process.Kill() }
            if (-not $process.WaitForExit(10000)) { throw 'UI did not exit within 10 seconds.' }
        }
        finally { $process.Dispose() }
    }
}

function Invoke-BoundedCargo([string[]]$CargoArguments) {
    $cargo = Get-ApplicationPath 'cargo'
    $arguments = ($CargoArguments | ForEach-Object { '"' + $_ + '"' }) -join ' '
    $child = Start-Process -FilePath $cargo -ArgumentList $arguments -NoNewWindow -PassThru
    try {
        if (-not $child.WaitForExit(1800000)) {
            $child.Kill($true)
            $null = $child.WaitForExit(10000)
            throw 'Cargo exceeded the 30-minute timeout.'
        }
        if ($child.ExitCode -ne 0) { throw "Cargo failed with exit code $($child.ExitCode)." }
    }
    finally { $child.Dispose() }
}

function Get-UiCargoArguments([string]$Action, [string]$Target) {
    # UI dependencies need memory headroom; do not inherit machine-wide
    # parallelism intended for small backend crates into each isolated UI build.
    return @($Action, '--manifest-path', 'ui/Cargo.toml', '--locked', '--target-dir', $Target, '--jobs', '2')
}

function Invoke-BoundedCapture([string]$Executable, [string[]]$Arguments) {
    $temporary = Join-Path $env:LOCALAPPDATA 'Temp/opencode'
    $null = New-Item -ItemType Directory -Force -Path $temporary
    $output = Join-Path $temporary "$([Guid]::NewGuid()).stdout"
    $errorOutput = "$output.stderr"
    $child = $null
    try {
        $quoted = ($Arguments | ForEach-Object { '"' + $_ + '"' }) -join ' '
        $child = Start-Process -FilePath $Executable -ArgumentList $quoted -NoNewWindow -PassThru `
            -RedirectStandardOutput $output -RedirectStandardError $errorOutput
        if (-not $child.WaitForExit(60000)) {
            $child.Kill($true)
            $null = $child.WaitForExit(10000)
            throw 'Metadata command exceeded its 60-second timeout.'
        }
        if ($child.ExitCode -ne 0) { throw 'Metadata command failed.' }
        return Get-Content -LiteralPath $output -Raw
    }
    finally {
        if ($child) { $child.Dispose() }
        foreach ($path in @($output, $errorOutput)) {
            if (Test-Path $path) { Remove-Item -LiteralPath $path }
        }
    }
}

function Get-WorktreeRoot {
    # A hook's GIT_DIR makes Git treat its starting directory as the worktree.
    $checkout = Split-Path $PSScriptRoot -Parent
    return (Invoke-BoundedCapture (Get-ApplicationPath 'git') @('-C', $checkout, 'rev-parse', '--show-toplevel')).Trim()
}

function Test-NeedsCompanionDaemon([string]$RequestedAction) {
    return $RequestedAction -in @('Start', 'Build')
}

function Invoke-UiWorktree([string]$RequestedAction) {
    if (-not $IsWindows) { throw 'This lifecycle helper currently requires PowerShell 7 on Windows.' }
    $root = Get-WorktreeRoot
    $root = [IO.Path]::GetFullPath($root)
    $key = Get-WorktreeKey $root
    $mutex = [Threading.Mutex]::new($false, "Local\crabfarm-ui-worktree-$key")
    $held = $false
    try {
        try { $held = $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { throw 'Another UI lifecycle command is active for this worktree.' }
        # Metadata honors machine-local Cargo configuration without changing it.
        Push-Location $root
        try {
            $json = Invoke-BoundedCapture (Get-ApplicationPath 'cargo') @('metadata', '--format-version', '1', '--no-deps', '--locked')
            $metadata = $json | ConvertFrom-Json
            $target = Join-Path (Split-Path $metadata.target_directory -Parent) "crabfarm-ui-worktrees/$key"
            $recordPath = Join-Path $target 'ui-process.json'
            $exe = Join-Path $target 'debug/crabfarm-ui.exe'
            $record = if (Test-Path $recordPath) { Get-Content $recordPath -Raw | ConvertFrom-Json } else { $null }
            $process = Get-RecordedUi $record
            if ($RequestedAction -eq 'Status') {
                if ($process) { "Running: PID $($process.Id), worktree $key" }
                else {
                    "Stopped: worktree $key"
                    if ($record -and $record.exitRecord -and (Test-Path -LiteralPath $record.exitRecord)) {
                        $exit = Get-Content -LiteralPath $record.exitRecord -Raw | ConvertFrom-Json
                        if ($exit.pid -eq $record.pid -and $exit.started -eq $record.started) {
                            "Last UI exit: code $($exit.exitCode), UTC $($exit.exited)"
                        }
                    }
                }
                return
            }
            if ($RequestedAction -eq 'Stop') {
                Stop-RecordedUi $record
                if (Test-Path $recordPath) { Remove-Item -LiteralPath $recordPath }
                "Stopped: worktree $key (node left running)"
                return
            }
            if ($RequestedAction -eq 'TestUnit') {
                Invoke-BoundedCargo ((Get-UiCargoArguments 'test' $target) + @('--bin', 'crabfarm-ui'))
                return
            }
            if ($process) {
                if ($RequestedAction -eq 'Start') { "Already running: PID $($process.Id), worktree $key"; return }
                throw 'Stop this worktree UI before rebuilding or running its full test gate.'
            }
            if ($RequestedAction.StartsWith('Verify')) {
                $verification = switch ($RequestedAction) {
                    'VerifyBuild'  { Get-UiCargoArguments 'build' $target }
                    'VerifyClippy' { (Get-UiCargoArguments 'clippy' $target) + @('--all-targets', '--', '-D', 'warnings') }
                    'VerifyTest'   { Get-UiCargoArguments 'test' $target }
                    'VerifyCheck'  { (Get-UiCargoArguments 'check' $target) + @('--all-targets') }
                }
                Invoke-BoundedCargo $verification
                return
            }
            $cargoAction = if ($RequestedAction -eq 'Test') { 'test' } else { 'build' }
            # Build CLI and daemon beside the UI for setup and maintenance.
            if (Test-NeedsCompanionDaemon $RequestedAction) {
                Invoke-BoundedCargo @('build', '--locked', '--bin', 'crabfarm', '--bin', 'crabfarmd', '--target-dir', $target)
            }
            Invoke-BoundedCargo (Get-UiCargoArguments $cargoAction $target)
            if ($RequestedAction -ne 'Start') { return }
            $process = Start-Process -FilePath $exe -WorkingDirectory $root -PassThru `
                -Environment @{ CRABFARM_UI_INSTANCE = "$(Split-Path $root -Leaf) [$key]" }
            try {
                $null = $process.Handle
                $record = @{ pid = $process.Id; started = $process.StartTime.ToUniversalTime().Ticks.ToString(); executable = $process.Path }
                $record.exitRecord = Join-Path $target "ui-exit-$($record.pid)-$($record.started).json"
                $record | ConvertTo-Json | Set-Content -LiteralPath $recordPath -Encoding utf8
                $monitor = Join-Path $PSScriptRoot 'ui-exit-monitor.ps1'
                $arguments = @('-NoProfile', '-File', $monitor, '-UiPid', $record.pid,
                    '-Started', $record.started, '-Executable', $record.executable, '-OutputPath', $record.exitRecord)
                $quoted = ($arguments | ForEach-Object { '"' + $_ + '"' }) -join ' '
                try {
                    $observer = Start-Process -FilePath (Get-Process -Id $PID).Path -ArgumentList $quoted -WindowStyle Hidden -PassThru
                    $observer.Dispose()
                }
                catch { Write-Warning 'UI started, but its exit observer could not be launched.' }
                "Started: PID $($process.Id), worktree $key"
            }
            catch {
                if (-not $process.HasExited) { $process.Kill(); $null = $process.WaitForExit(10000) }
                throw
            }
        }
        finally { Pop-Location }
    }
    finally {
        if ($held) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

if ($MyInvocation.InvocationName -ne '.') { Invoke-UiWorktree $Action }
