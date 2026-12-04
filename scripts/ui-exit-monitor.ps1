param(
    [Parameter(Mandatory)][int]$UiPid,
    [Parameter(Mandatory)][string]$Started,
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$OutputPath
)

$ErrorActionPreference = 'Stop'
# Read-only observer: never start/stop a UI or node, including on timeout.
try {
    $process = Get-Process -Id $UiPid -ErrorAction Stop
    $null = $process.Handle
    if ($process.StartTime.ToUniversalTime().Ticks.ToString() -ne $Started -or
        $process.Path -ne $Executable) { return }
    try {
        if (-not $process.WaitForExit(86400000)) { return }
        $code = $process.ExitCode
        @{ pid = $UiPid; started = $Started; exitCode = $code;
            exited = [DateTime]::UtcNow.ToString('o') } |
            ConvertTo-Json | Set-Content -LiteralPath $OutputPath -Encoding utf8
    }
    finally { $process.Dispose() }
}
catch {
    # A process that exited before attachment cannot be diagnosed retrospectively.
    # Never write arbitrary exception text (it can contain private paths).
}
