#Requires -Version 7.4
<#
.SYNOPSIS
Bounded pinned-Clippy local fallback experiment, not remote admission.
.DESCRIPTION
Uses the real wrapper regression to retain JSON diagnostics and exit statuses.
Cargo inherits the configured crabfarm outer and inner compiler wrappers.
#>
param([switch]$RequireReady)
$ErrorActionPreference = 'Stop'
function Invoke-Owned([string]$File, [string[]]$Arguments) {
    $start = [Diagnostics.ProcessStartInfo]::new($File)
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $start
    try {
        $null = $process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(600000)) {
            $process.Kill($true)
            $process.WaitForExit()
            throw 'Owned probe process exceeded ten minutes.'
        }
        $result = @{ exitCode = $process.ExitCode; stdout = $stdout.GetAwaiter().GetResult(); stderr = $stderr.GetAwaiter().GetResult() }
        if ($result.exitCode -ne 0) { throw "Probe command failed: $($result.stderr) $($result.stdout)" }
        return $result
    } finally { $process.Dispose() }
}
$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-clippy-probe-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($root)
$version = Invoke-Owned 'rustc' @('-vV')
if ($version.stdout -notmatch 'release: 1\.100\.0\r?\n') { throw 'Use pinned Rust 1.100.0.' }
$sysroot = (Invoke-Owned 'rustc' @('--print', 'sysroot')).stdout.Trim()
$suffix = if ($IsWindows) { '.exe' } else { '' }
$driver = Join-Path $sysroot "bin/clippy-driver$suffix"
$compiler = Join-Path $sysroot "bin/rustc$suffix"
$driverVersion = Invoke-Owned $driver @('--version')
$previous = $env:CRABFARM_CLIPPY_EVIDENCE
try {
    $env:CRABFARM_CLIPPY_EVIDENCE = $root
    $test = Invoke-Owned 'cargo' @('test', '-p', 'crabfarm', '--test', 'clippy_driver', '--locked', '--', '--nocapture')
} finally { $env:CRABFARM_CLIPPY_EVIDENCE = $previous }
[ordered]@{
    compiler = $version.stdout; driver = $driverVersion.stdout
    compilerSha256 = (Get-FileHash -LiteralPath $compiler).Hash
    driverSha256 = (Get-FileHash -LiteralPath $driver).Hash
    # Inventory, not a claim that this is the complete driver runtime closure.
    binRuntimeInventory = @(Get-ChildItem -LiteralPath (Join-Path $sysroot 'bin') -Filter '*.dll' | Sort-Object Name | ForEach-Object {
        @{ name = $_.Name; sha256 = (Get-FileHash -LiteralPath $_.FullName).Hash }
    })
    test = $test; ready = $false
} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $root 'report.json') -Encoding utf8
"Evidence retained: $root/report.json"
if ($RequireReady) { throw 'Clippy readiness gate failed: no driver capability/identity, config/environment closure, lint-aware cache key or verified peer execution; keep Clippy local.' }
