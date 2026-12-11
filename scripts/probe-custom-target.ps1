#Requires -Version 7.4
<#
.SYNOPSIS
Bounded Windows x64 custom-target investigation, never production admission.
.DESCRIPTION
Direct rustc is the experiment, not a Cargo bootstrap bypass. RUSTC_BOOTSTRAP
is set only on explicitly identified experimental child processes, never Cargo.
#>
param([switch]$RequireReady)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This probe requires Windows x64 MSVC.' }
$compiler = (Get-Command rustc -CommandType Application).Source
function Invoke-Owned([string[]]$Arguments, [bool]$Experimental = $false) {
    $start = [Diagnostics.ProcessStartInfo]::new($compiler)
    $start.WorkingDirectory = $PWD.Path
    $start.UseShellExecute = $false
    $start.RedirectStandardOutput = $true
    $start.RedirectStandardError = $true
    foreach ($name in 'RUSTC_BOOTSTRAP', 'RUST_TARGET_PATH', 'RUSTFLAGS', 'LIB', 'LIBPATH', 'LINK', '_LINK_') { $null = $start.Environment.Remove($name) }
    if ($Experimental) { $start.Environment['RUSTC_BOOTSTRAP'] = '1' }
    foreach ($argument in $Arguments) { $start.ArgumentList.Add($argument) }
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = $start
    try {
        $null = $process.Start()
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(120000)) {
            $process.Kill($true); $process.WaitForExit()
            throw 'Owned rustc probe process exceeded 120 seconds.'
        }
        return @{ exitCode = $process.ExitCode; stdout = $stdout.GetAwaiter().GetResult(); stderr = $stderr.GetAwaiter().GetResult() }
    } finally { $process.Dispose() }
}
function Save-Result([string]$Name, $Result) {
    $Result | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $root "$Name.json") -Encoding utf8
}
function Assert-Success($Result) {
    if ($Result.exitCode -ne 0) { throw "Unexpected compiler failure: $($Result.stderr)" }
}
$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-custom-target-probe-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($root)
"Evidence tree: $root"
$version = Invoke-Owned @('-vV')
Assert-Success $version
if ($version.stdout -notmatch 'release: 1\.100\.0\r?\n' -or $version.stdout -notmatch 'host: x86_64-pc-windows-msvc') { throw 'Use pinned Rust 1.100.0 Windows x64.' }
$export = Invoke-Owned @('-Zunstable-options', '--print=target-spec-json', '--target=x86_64-pc-windows-msvc') $true
Assert-Success $export
$spec = $export.stdout | ConvertFrom-Json -AsHashtable
$path = Join-Path $root 'custom.json'
$spec | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath $path -Encoding utf8
$originalHash = (Get-FileHash -LiteralPath $path).Hash
$stable = Invoke-Owned @('--target', $path, '--print=cfg')
Save-Result 'stable-rejection' $stable
if ($stable.exitCode -eq 0 -or $stable.stderr -notmatch 'custom targets are unstable') { throw 'Expected stable custom-target gate; re-evaluate admission policy.' }
$cfg = Invoke-Owned @('-Zunstable-options', '--target', $path, '--print=cfg') $true
Assert-Success $cfg
Save-Result 'original-cfg' $cfg
$spec['features'] += ',+sse4.2'
$spec | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath $path -Encoding utf8
$changedHash = (Get-FileHash -LiteralPath $path).Hash
$changed = Invoke-Owned @('-Zunstable-options', '--target', $path, '--print=cfg') $true
Assert-Success $changed
Save-Result 'changed-cfg' $changed
if ($originalHash -ceq $changedHash -or $cfg.stdout -ceq $changed.stdout -or $changed.stdout -notmatch 'target_feature="sse4.2"') { throw 'Same-path JSON edit did not change cfg as expected.' }
[IO.File]::WriteAllText((Join-Path $root 'lib.rs'), 'pub fn value() -> u8 { 42 }')
$std = Invoke-Owned @('-Zunstable-options', '--target', $path, '--crate-type=lib', '--emit=metadata', '--out-dir', $root, (Join-Path $root 'lib.rs')) $true
Save-Result 'std-metadata' $std
if ($std.exitCode -eq 0 -or $std.stderr -notmatch 'E0461|E0463|couldn.t find crate') { throw 'Expected custom-target std identity/install failure.' }
# no_core bypasses the missing std/core solely to expose target-embedded linker selection.
[IO.File]::WriteAllText((Join-Path $root 'entry.rs'), '#![feature(no_core, lang_items)] #![no_core] #![no_main] #[lang="pointee_sized"] pub trait PointeeSized {} #[lang="meta_sized"] pub trait MetaSized: PointeeSized {} #[lang="sized"] pub trait Sized: MetaSized {} #[unsafe(no_mangle)] pub extern "C" fn entry() {}')
$spec['linker'] = Join-Path $root 'unavailable-linker.exe'
$spec | ConvertTo-Json -Depth 16 | Set-Content -LiteralPath $path -Encoding utf8
$link = Invoke-Owned @('-Zunstable-options', '--target', $path, '--crate-type=bin', '--out-dir', $root, (Join-Path $root 'entry.rs')) $true
Save-Result 'embedded-linker' $link
if ($link.exitCode -eq 0 -or $link.stderr -notmatch 'unavailable-linker.exe') { throw "Expected target-embedded linker dependency: $($link.stderr)" }
[ordered]@{
    compiler = $version.stdout; originalSha256 = $originalHash; changedSha256 = $changedHash
    cfgChangedAtSamePath = $true; stableRejected = $true; stdRejected = $true
    embeddedLinkerRequired = $true; experimentalBootstrapChildrenOnly = $true; ready = $false
} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $root 'report.json') -Encoding utf8
"Evidence retained: $root/report.json"
if ($RequireReady) { throw 'Custom-target readiness failed: unstable schema, target/sysroot identity and referenced tool/input closure are not a verified execution/cache contract; keep local.' }
