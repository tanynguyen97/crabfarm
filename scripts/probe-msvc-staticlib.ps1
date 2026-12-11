#Requires -Version 7.4
<#
.SYNOPSIS
Bounded staticlib investigation, not remote admission.
.DESCRIPTION
Independently assembles archives in two directories, returns the worker archive
to a fresh submitter-side consumer directory, and links/runs local consumers.
The directive case demonstrates that successful assembly does not close native
inputs. Evidence is retained; -RequireReady deliberately fails while blocked.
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
    foreach ($name in 'LIB', 'LIBPATH', 'LINK', '_LINK_', 'RUSTC_BOOTSTRAP') { $null = $start.Environment.Remove($name) }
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
function Save-Result([string]$Directory, [string]$Name, $Result) {
    [IO.File]::WriteAllText((Join-Path $Directory "$Name-stdout.txt"), $Result.stdout)
    [IO.File]::WriteAllText((Join-Path $Directory "$Name-stderr.txt"), $Result.stderr)
}

$version = Invoke-Owned 'rustc' @('-vV') $PWD.Path
Assert-Success $version
if ($version.stdout -notmatch 'release: 1\.100\.0\r?\n' -or
    $version.stdout -notmatch 'host: x86_64-pc-windows-msvc') { throw 'Use pinned Rust 1.100.0 Windows x64.' }
$sysrootResult = Invoke-Owned 'rustc' @('--print', 'sysroot') $PWD.Path
Assert-Success $sysrootResult
$sysroot = $sysrootResult.stdout.Trim()
$compiler = Join-Path $sysroot 'bin/rustc.exe'
$linker = Join-Path $sysroot 'lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = Invoke-Owned $vswhere @('-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath') $PWD.Path
Assert-Success $vs
$tools = Get-ChildItem -LiteralPath (Join-Path $vs.stdout.Trim() 'VC/Tools/MSVC') -Directory |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
$bin = Join-Path $tools.FullName 'bin/Hostx64/x64'
$cl = Join-Path $bin 'cl.exe'
$lib = Join-Path $bin 'lib.exe'
$dumpbin = Join-Path $bin 'dumpbin.exe'
$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-staticlib-probe-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($root)
$results = @()
foreach ($candidate in 'rust-only', 'plain-coff', 'defaultlib-companion') {
    $base = Join-Path $root $candidate
    $local = Join-Path $base 'local'
    $worker = Join-Path $base 'worker'
    $returned = Join-Path $base 'returned'
    foreach ($directory in $local, $worker, $returned) { $null = [IO.Directory]::CreateDirectory($directory) }
    $source = '#[unsafe(no_mangle)] pub extern "C" fn probe_value() -> i32 { 42 }'
    if ($candidate -ne 'rust-only') {
        $c = if ($candidate -eq 'plain-coff') { 'int native_value(void) { return 42; }' } else {
            '#pragma comment(lib, "companion.lib")' + "`n" + 'int companion(void); int native_value(void) { return companion(); }'
        }
        [IO.File]::WriteAllText((Join-Path $local 'native.c'), $c)
        Assert-Success (Invoke-Owned $cl @('/nologo', '/c', '/O2', '/GS-', '/Brepro', '/Fonative.obj', 'native.c') $local)
        Assert-Success (Invoke-Owned $lib @('/nologo', '/Brepro', '/OUT:bundle.lib', 'native.obj') $local)
        $directives = Invoke-Owned $dumpbin @('/nologo', '/directives', 'native.obj') $local
        Assert-Success $directives
        Save-Result $base 'directives' $directives
        [IO.File]::Copy((Join-Path $local 'bundle.lib'), (Join-Path $worker 'bundle.lib'))
        $source = '#[link(name="bundle", kind="static")] unsafe extern "C" { fn native_value() -> i32; } #[unsafe(no_mangle)] pub extern "C" fn probe_value() -> i32 { unsafe { native_value() } }'
    }
    if ($candidate -eq 'defaultlib-companion') {
        [IO.File]::WriteAllText((Join-Path $local 'companion.c'), 'int companion(void) { return 42; }')
        Assert-Success (Invoke-Owned $cl @('/nologo', '/c', '/O2', '/GS-', '/Brepro', '/Focompanion.obj', 'companion.c') $local)
        Assert-Success (Invoke-Owned $lib @('/nologo', '/Brepro', '/OUT:companion.lib', 'companion.obj') $local)
    }
    $manifests = @{}
    $assembly = @{}
    foreach ($layout in $local, $worker) {
        [IO.File]::WriteAllText((Join-Path $layout 'lib.rs'), $source)
        $out = Join-Path $layout 'out'
        $null = [IO.Directory]::CreateDirectory($out)
        $arguments = @('--edition=2024', '--crate-name=probe', '--crate-type=staticlib', '--target=x86_64-pc-windows-msvc',
            '--emit=dep-info,link', '--print=native-static-libs', '--out-dir', $out, '-Cdebuginfo=0', '-Cpanic=abort',
            "-Clinker=$linker", '-Clink-arg=/Brepro', '-Clink-arg=/DEBUG:NONE')
        if ($candidate -ne 'rust-only') { $arguments += "-Lnative=$layout" }
        if ($layout -eq $worker) { $arguments += "--remap-path-prefix=$worker=$local" }
        $arguments += Join-Path $layout 'lib.rs'
        $assembly[$layout] = Invoke-Owned $compiler $arguments $layout
        Assert-Success $assembly[$layout]
        Save-Result $layout 'assembly' $assembly[$layout]
        $manifests[$layout] = @(Get-ChildItem -LiteralPath $out -File | Sort-Object Name | ForEach-Object {
            [ordered]@{ name = $_.Name; size = $_.Length; sha256 = (Get-FileHash -LiteralPath $_.FullName).Hash }
        })
        if (@($manifests[$layout].name) -join ',' -cne 'probe.d,probe.lib') { throw 'Unexpected staticlib output set.' }
        $members = Invoke-Owned $lib @('/nologo', '/LIST', 'out/probe.lib') $layout
        Assert-Success $members
        Save-Result $layout 'members' $members
        if ($candidate -ne 'rust-only' -and $members.stdout -notmatch 'native.obj') { throw 'Bundled native member missing.' }
        if ($candidate -eq 'defaultlib-companion' -and $members.stdout -match 'companion.obj') { throw 'Companion unexpectedly bundled.' }
        if ($candidate -eq 'defaultlib-companion' -and $assembly[$layout].stderr -match 'companion.lib') {
            throw 'Native-static-libs diagnostics now record the companion; re-evaluate blocker.'
        }
    }
    $archiveEqual = (Get-FileHash -LiteralPath (Join-Path $local 'out/probe.lib')).Hash -ceq
        (Get-FileHash -LiteralPath (Join-Path $worker 'out/probe.lib')).Hash
    $depEqual = [IO.File]::ReadAllText((Join-Path $local 'out/probe.d')) -ceq
        [IO.File]::ReadAllText((Join-Path $worker 'out/probe.d')).Replace('\worker\', '\local\')
    $diagnosticsEqual = $assembly[$local].stderr -ceq $assembly[$worker].stderr
    [IO.File]::Copy((Join-Path $worker 'out/probe.lib'), (Join-Path $returned 'probe.lib'))
    # Rust is the local C-ABI consumer; it supplies its own verified installed
    # runtime/SDK. This is not evidence for arbitrary C/C++ driver environments.
    $consumer = '#[link(name="probe", kind="static")] unsafe extern "C" { fn probe_value() -> i32; } fn main() { assert_eq!(unsafe { probe_value() }, 42); println!("staticlib=42"); }'
    $consumers = @{}
    foreach ($layout in $local, $returned) {
        [IO.File]::WriteAllText((Join-Path $layout 'main.rs'), $consumer)
        $search = if ($layout -eq $local) { Join-Path $local 'out' } else { $returned }
        $compile = Invoke-Owned $compiler @('--edition=2024', '--crate-name=consumer', '--target=x86_64-pc-windows-msvc',
            '-Cdebuginfo=0', '-Cpanic=abort', "-Clinker=$linker", '-Clink-arg=/Brepro', '-Clink-arg=/DEBUG:NONE',
            "-Lnative=$search", "-Lnative=$layout", 'main.rs') $layout
        Save-Result $layout 'consumer' $compile
        $consumers[$layout] = $compile
        if ($compile.exitCode -eq 0) {
            $run = Invoke-Owned (Join-Path $layout 'consumer.exe') @() $layout
            Assert-Success $run
            if ($run.stdout.Trim() -cne 'staticlib=42') { throw 'Consumer result mismatch.' }
        }
    }
    Assert-Success $consumers[$local]
    $consumerEqual = $false
    if ($candidate -eq 'defaultlib-companion') {
        if ($consumers[$returned].exitCode -eq 0 -or $consumers[$returned].stderr -notmatch 'companion.lib') {
            throw 'Missing directive-selected consumer dependency was not demonstrated.'
        }
        if ([IO.File]::ReadAllText((Join-Path $local 'out/probe.d')) -match 'companion.lib') { throw 'Companion now appears in dep-info; re-evaluate blocker.' }
    } else {
        Assert-Success $consumers[$returned]
        if (-not $archiveEqual -or -not $depEqual -or -not $diagnosticsEqual) { throw 'Control archive/dep-info/diagnostic equivalence failed.' }
        $consumerEqual = (Get-FileHash -LiteralPath (Join-Path $local 'consumer.exe')).Hash -ceq
            (Get-FileHash -LiteralPath (Join-Path $returned 'consumer.exe')).Hash
        if (-not $consumerEqual) { throw 'Consumer executable equivalence failed.' }
    }
    $results += [ordered]@{
        candidate = $candidate; archiveEquivalent = $archiveEqual; depInfoEquivalent = $depEqual; diagnosticsEquivalent = $diagnosticsEqual
        localArtifacts = $manifests[$local]; workerArtifacts = $manifests[$worker]
        localConsumerExit = $consumers[$local].exitCode; returnedConsumerExit = $consumers[$returned].exitCode
        consumerExecutableEquivalent = $consumerEqual
    }
    "${candidate}: archiveEquivalent=$archiveEqual; returnedConsumerExit=$($consumers[$returned].exitCode)"
}
$report = Join-Path $root 'report.json'
[ordered]@{ compiler = $version.stdout; nativeTools = $bin; root = $root; results = $results; ready = $false } |
    ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $report -Encoding utf8
"Evidence retained: $report"
if ($RequireReady) { throw 'Staticlib readiness gate failed: archive assembly does not prove native closure or consumer environment; keep staticlib local.' }
