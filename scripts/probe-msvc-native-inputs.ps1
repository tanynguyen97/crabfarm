#Requires -Version 7.4
<#
.SYNOPSIS
Bounded independent native-input investigation; does not enable remote linking.
.DESCRIPTION
Links identical bundled COFF objects in separate directories. A second object
requests an unshipped companion through .drectve /DEFAULTLIB. Retains evidence;
-RequireReady fails until that incomplete-input case has a verified contract.
#>
param([switch]$RequireReady)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This probe requires Windows x64 MSVC.' }

function Invoke-Owned([string]$File, [string[]]$Arguments, [string]$Directory) {
    $start = [Diagnostics.ProcessStartInfo]::new($File)
    $start.WorkingDirectory = $Directory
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
        if (-not $process.WaitForExit(120000)) {
            $process.Kill($true)
            throw 'Owned probe process exceeded 120 seconds.'
        }
        return @{ exitCode = $process.ExitCode; stdout = $stdout.GetAwaiter().GetResult(); stderr = $stderr.GetAwaiter().GetResult() }
    } finally { $process.Dispose() }
}
function Assert-Success($Result) {
    if ($Result.exitCode -ne 0) { throw "Probe process failed: $($Result.stderr) $($Result.stdout)" }
}

$version = Invoke-Owned 'rustc' @('-vV') $PWD.Path
Assert-Success $version
if ($version.stdout -notmatch 'release: 1\.100\.0\r?\n' -or
    $version.stdout -notmatch 'host: x86_64-pc-windows-msvc') { throw 'Use the pinned Rust 1.100.0 Windows x64 host.' }
$sysrootResult = Invoke-Owned 'rustc' @('--print', 'sysroot') $PWD.Path
Assert-Success $sysrootResult
$sysroot = $sysrootResult.stdout.Trim()
$compiler = Join-Path $sysroot 'bin/rustc.exe'
$linker = Join-Path $sysroot 'lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = Invoke-Owned $vswhere @('-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath') $PWD.Path
Assert-Success $vs
$toolsRoot = Join-Path $vs.stdout.Trim() 'VC/Tools/MSVC'
$tools = Get-ChildItem -LiteralPath $toolsRoot -Directory | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
$bin = Join-Path $tools.FullName 'bin/Hostx64/x64'
$cl = Join-Path $bin 'cl.exe'
$lib = Join-Path $bin 'lib.exe'
$dumpbin = Join-Path $bin 'dumpbin.exe'
$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-native-probe-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($root)
$results = @()
foreach ($candidate in 'plain-coff', 'defaultlib-companion') {
    $base = Join-Path $root $candidate
    $local = Join-Path $base 'local'
    $worker = Join-Path $base 'worker'
    foreach ($directory in $local, $worker) { $null = [IO.Directory]::CreateDirectory($directory) }
    $c = if ($candidate -eq 'plain-coff') { 'int native_value(void) { return 42; }' } else {
        '#pragma comment(lib, "companion.lib")' + "`n" + 'int companion(void); int native_value(void) { return companion(); }'
    }
    [IO.File]::WriteAllText((Join-Path $local 'native.c'), $c)
    Assert-Success (Invoke-Owned $cl @('/nologo', '/c', '/O2', '/GS-', '/Brepro', '/Fonative.obj', 'native.c') $local)
    Assert-Success (Invoke-Owned $lib @('/nologo', '/Brepro', '/OUT:bundle.lib', 'native.obj') $local)
    $directives = Invoke-Owned $dumpbin @('/nologo', '/directives', 'native.obj') $local
    Assert-Success $directives
    [IO.File]::WriteAllText((Join-Path $base 'native-directives.txt'), $directives.stdout)
    [IO.File]::WriteAllText((Join-Path $local 'lib.rs'), 'unsafe extern "C" { fn native_value() -> i32; } pub fn value() -> i32 { unsafe { native_value() } }')
    Assert-Success (Invoke-Owned $compiler @('--edition=2024', '--crate-name=native_probe', '--crate-type=rlib', '--emit=dep-info,link', '-Cdebuginfo=0', '-Lnative=.', '-lstatic=bundle', 'lib.rs') $local)
    $members = Invoke-Owned $lib @('/nologo', '/LIST', 'libnative_probe.rlib') $local
    Assert-Success $members
    if ($members.stdout -notmatch 'native.obj') { throw 'Native object was not bundled into the rlib.' }
    [IO.File]::WriteAllText((Join-Path $base 'rlib-members.txt'), $members.stdout)
    [IO.File]::Copy((Join-Path $local 'libnative_probe.rlib'), (Join-Path $worker 'libnative_probe.rlib'))
    if ($candidate -eq 'defaultlib-companion') {
        [IO.File]::WriteAllText((Join-Path $local 'companion.c'), 'int companion(void) { return 42; }')
        Assert-Success (Invoke-Owned $cl @('/nologo', '/c', '/O2', '/GS-', '/Brepro', '/Focompanion.obj', 'companion.c') $local)
        Assert-Success (Invoke-Owned $lib @('/nologo', '/Brepro', '/OUT:companion.lib', 'companion.obj') $local)
    }
    $source = 'fn main() { assert_eq!(native_probe::value(), 42); println!("native=42"); }' + "`n" + '#[test] fn native_test() { assert_eq!(native_probe::value(), 42); }'
    foreach ($layout in $local, $worker) { [IO.File]::WriteAllText((Join-Path $layout 'main.rs'), $source) }
    foreach ($kind in 'binary', 'test') {
        $outputs = @{}
        foreach ($layout in $local, $worker) {
            $out = Join-Path $layout $kind
            $null = [IO.Directory]::CreateDirectory($out)
            $arguments = @('--edition=2024', '--crate-name=probe', '--target=x86_64-pc-windows-msvc', '--emit=dep-info,link', '--out-dir', $out,
                "-Clinker=$linker", '-Cdebuginfo=0', '-Clink-arg=/Brepro', '-Clink-arg=/DEBUG:NONE', "-Clink-arg=/REPRODUCE:$out/repro.tar",
                '--extern', "native_probe=$layout/libnative_probe.rlib", "-Lnative=$layout")
            if ($kind -eq 'test') { $arguments += '--test' } else { $arguments += '--crate-type=bin' }
            if ($layout -eq $worker) { $arguments += "--remap-path-prefix=$worker=$local" }
            $arguments += Join-Path $layout 'main.rs'
            $outputs[$layout] = Invoke-Owned $compiler $arguments $layout
            [IO.File]::WriteAllText((Join-Path $out 'compiler-stderr.txt'), $outputs[$layout].stderr)
        }
        Assert-Success $outputs[$local]
        $equivalent = $false
        $executed = $false
        if ($candidate -eq 'plain-coff') {
            Assert-Success $outputs[$worker]
            $first = Join-Path $local "$kind/probe.exe"
            $second = Join-Path $worker "$kind/probe.exe"
            $equivalent = (Get-FileHash -LiteralPath $first).Hash -ceq (Get-FileHash -LiteralPath $second).Hash
            $depEqual = [IO.File]::ReadAllText((Join-Path $local "$kind/probe.d")) -ceq
                [IO.File]::ReadAllText((Join-Path $worker "$kind/probe.d")).Replace('\worker\', '\local\')
            if (-not $equivalent -or -not $depEqual) { throw 'Plain COFF equivalence control failed.' }
            $returned = Join-Path $local "returned-$kind.exe"
            [IO.File]::Copy($second, $returned)
            $run = Invoke-Owned $returned @() $local
            Assert-Success $run
            if ($kind -eq 'test' -and $run.stdout -notmatch '1 passed; 0 failed') { throw 'Returned native test did not run.' }
            if ($kind -eq 'binary' -and $run.stdout.Trim() -cne 'native=42') { throw 'Returned native binary output mismatch.' }
            $executed = $true
        } else {
            if ($outputs[$worker].exitCode -eq 0 -or $outputs[$worker].stderr -notmatch 'companion.lib') {
                throw 'Expected missing directive-selected companion was not demonstrated.'
            }
            $dep = [IO.File]::ReadAllText((Join-Path $local "$kind/probe.d"))
            if ($dep -match 'companion.lib') { throw 'Probe assumption changed: rustc now records the companion in dep-info.' }
        }
        $results += [ordered]@{
            candidate = $candidate; kind = $kind; executableEquivalent = $equivalent; returnedExecutionPassed = $executed
            rlibIdentical = (Get-FileHash -LiteralPath (Join-Path $local 'libnative_probe.rlib')).Hash -ceq (Get-FileHash -LiteralPath (Join-Path $worker 'libnative_probe.rlib')).Hash
            localExit = $outputs[$local].exitCode; workerExit = $outputs[$worker].exitCode
        }
        "$candidate/${kind}: equivalent=$equivalent; workerExit=$($outputs[$worker].exitCode)"
    }
}
$report = Join-Path $root 'report.json'
[ordered]@{ compiler = $version.stdout; nativeTools = $bin; root = $root; results = $results; ready = $false } |
    ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $report -Encoding utf8
"Evidence retained: $report"
if ($RequireReady) { throw 'Native readiness gate failed: directive-selected companion has no verified input contract; production guards must remain.' }
