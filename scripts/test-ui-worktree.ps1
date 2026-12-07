$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/ui-worktree.ps1"

function Assert-True($condition, $message) {
    if (-not $condition) { throw $message }
}

$root = Split-Path $PSScriptRoot -Parent
# Git hooks export GIT_DIR; repository discovery must still use the checkout root.
$savedGitDir = $env:GIT_DIR
try {
    $env:GIT_DIR = (git -C $root rev-parse --absolute-git-dir).Trim()
    $resolvedRoot = [IO.Path]::GetFullPath((Get-WorktreeRoot))
    Assert-True ($resolvedRoot -eq [IO.Path]::GetFullPath($root)) 'Hook repository discovery must not select the scripts directory.'
} finally {
    $env:GIT_DIR = $savedGitDir
}
Assert-True (Test-NeedsCompanionDaemon 'Build') 'Build must include the daemon needed by node and startup controls.'
Assert-True (Test-NeedsCompanionDaemon 'Start') 'Start must include the companion daemon.'
Assert-True (-not (Test-NeedsCompanionDaemon 'Test')) 'Isolated UI tests must not require a daemon.'
foreach ($action in @('build', 'test')) {
    $arguments = Get-UiCargoArguments $action 'isolated-ui-target'
    Assert-True (($arguments -join '|') -eq "$action|--manifest-path|ui/Cargo.toml|--locked|--target-dir|isolated-ui-target|--jobs|2") 'UI builds must bound parallelism without changing scope or wrapper configuration.'
}
Assert-True ((Get-WorktreeKey $root) -ne (Get-WorktreeKey "$root/other")) 'Worktrees must have distinct identities.'
# Duplicate names on PATH must still resolve to one executable path, not an array.
$probe = "crabfarm-ui-probe-$([guid]::NewGuid().ToString('N'))"
$probeRoot = Join-Path ([IO.Path]::GetTempPath()) $probe
$first = Join-Path $probeRoot 'first'
$second = Join-Path $probeRoot 'second'
$null = New-Item -ItemType Directory -Path $first, $second -Force
$previousPath = $env:PATH
try {
    foreach ($directory in @($first, $second)) {
        Set-Content -LiteralPath (Join-Path $directory "$probe.cmd") -Value '@exit /b 0'
    }
    $env:PATH = "$first;$second;$previousPath"
    Assert-True (@(Get-Command $probe -CommandType Application).Count -eq 2) 'The duplicate-name fixture must exercise the bug.'
    $resolved = Get-ApplicationPath $probe
    Assert-True ($resolved -is [string]) 'Duplicate PATH names must resolve to a single executable path.'
    Assert-True ($resolved -eq (Join-Path $first "$probe.cmd")) 'The first PATH match must keep precedence.'
} finally {
    $env:PATH = $previousPath
    Remove-Item -LiteralPath $probeRoot -Recurse -Force
}
if ($IsWindows) {
    Assert-True ((Get-WorktreeKey $root.ToUpperInvariant()) -eq (Get-WorktreeKey $root)) 'Windows path case must not change identity.'
}

# Spawn and record only our own disposable child. Never touch an actual UI/node.
$child = Start-Process (Get-Process -Id $PID).Path -ArgumentList '-NoProfile', '-Command', 'Start-Sleep -Seconds 30' -PassThru
$other = Start-Process (Get-Process -Id $PID).Path -ArgumentList '-NoProfile', '-Command', 'Start-Sleep -Seconds 30' -PassThru
try {
    $null = $child.Handle
    $record = @{ pid = $child.Id; started = $child.StartTime.ToUniversalTime().Ticks.ToString(); executable = $child.Path }
    Assert-True ($null -ne (Get-RecordedUi $record)) 'The owned process must match.'
    $record.started = '0'
    Assert-True ($null -eq (Get-RecordedUi $record)) 'PID reuse/start-time mismatch must be rejected.'
    $record.started = $child.StartTime.ToUniversalTime().Ticks.ToString()
    $record.executable = 'not-the-owned-executable'
    Assert-True ($null -eq (Get-RecordedUi $record)) 'Executable mismatch must be rejected.'
    $record.executable = $child.Path
    Stop-RecordedUi $record
    Assert-True $child.HasExited 'Stopping the recorded instance must exit it.'
    Assert-True (-not $other.HasExited) 'Stopping one worktree must leave another instance running.'
}
finally {
    if (-not $child.HasExited) { $child.Kill() }
    Assert-True ($child.WaitForExit(10000)) 'Owned child must stop within its timeout.'
    if (-not $other.HasExited) { $other.Kill() }
    Assert-True ($other.WaitForExit(10000)) 'Other owned test child must also clean up.'
}
'Worktree lifecycle identity tests passed.'

# The exit observer must record a known nonzero status without touching other processes.
$exitPath = Join-Path $env:LOCALAPPDATA "Temp/opencode/ui-exit-test-$([guid]::NewGuid().ToString('N')).json"
$readyPath = "$exitPath.ready"
$releasePath = "$exitPath.release"
# Start-Process can return before Windows has initialized executable metadata.
# Keep the child alive until it has entered PowerShell and we captured identity.
$childCode = @"
Set-Content -LiteralPath '$readyPath' -Value ready
`$deadline = [DateTime]::UtcNow.AddSeconds(20)
while (-not (Test-Path -LiteralPath '$releasePath')) {
    if ([DateTime]::UtcNow -ge `$deadline) { exit 8 }
    Start-Sleep -Milliseconds 50
}
Start-Sleep -Seconds 3
exit 7
"@
$encoded = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($childCode))
$child = Start-Process (Get-Process -Id $PID).Path -ArgumentList '-NoProfile', '-EncodedCommand', $encoded -PassThru
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(15)
    while (-not (Test-Path -LiteralPath $readyPath)) {
        Assert-True (-not $child.HasExited) 'The exit fixture must stay alive until observation.'
        Assert-True ([DateTime]::UtcNow -lt $deadline) 'The exit fixture must initialize within its timeout.'
        Start-Sleep -Milliseconds 50
    }
    $child.Refresh()
    $null = $child.Handle
    Assert-True (-not [string]::IsNullOrEmpty($child.Path)) 'The initialized child must expose its executable path.'
    Set-Content -LiteralPath $releasePath -Value release
    & "$PSScriptRoot/ui-exit-monitor.ps1" -UiPid $child.Id `
        -Started $child.StartTime.ToUniversalTime().Ticks.ToString() `
        -Executable $child.Path -OutputPath $exitPath
    Assert-True (Test-Path -LiteralPath $exitPath) 'The observer must persist termination details.'
    $exit = Get-Content -LiteralPath $exitPath -Raw | ConvertFrom-Json
    Assert-True ($exit.exitCode -eq 7) 'The observer must preserve the actual exit code.'
    Assert-True ($exit.pid -eq $child.Id) 'The exit record must identify the observed child.'
}
finally {
    if (-not $child.HasExited) { $child.Kill() }
    $null = $child.WaitForExit(10000)
    $child.Dispose()
    if (Test-Path -LiteralPath $exitPath) { Remove-Item -LiteralPath $exitPath }
    foreach ($path in @($readyPath, $releasePath)) {
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}
'UI exit observer tests passed.'
