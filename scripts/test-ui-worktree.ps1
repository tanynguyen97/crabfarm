$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/ui-worktree.ps1"

function Assert-True($condition, $message) {
    if (-not $condition) { throw $message }
}

$root = Split-Path $PSScriptRoot -Parent
Assert-True (Test-NeedsCompanionDaemon 'Build') 'Build must include the daemon needed by node and startup controls.'
Assert-True (Test-NeedsCompanionDaemon 'Start') 'Start must include the companion daemon.'
Assert-True (-not (Test-NeedsCompanionDaemon 'Test')) 'Isolated UI tests must not require a daemon.'
foreach ($action in @('build', 'test')) {
    $arguments = Get-UiCargoArguments $action 'isolated-ui-target'
    Assert-True (($arguments -join '|') -eq "$action|--manifest-path|ui/Cargo.toml|--locked|--target-dir|isolated-ui-target|--jobs|2") 'UI builds must bound parallelism without changing scope or wrapper configuration.'
}
Assert-True ((Get-WorktreeKey $root) -ne (Get-WorktreeKey "$root/other")) 'Worktrees must have distinct identities.'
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
