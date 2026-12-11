#Requires -Version 7.4
<#
.SYNOPSIS
Bounded Windows x64 Rust dylib experiment, never production admission.
.DESCRIPTION
Retains independent artifact, Rust-consumer, metadata and loader evidence.
Direct rustc invocations are the experiment, not a Cargo bootstrap bypass.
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
            $process.WaitForExit()
            throw 'Owned probe process exceeded 120 seconds.'
        }
        return @{ exitCode = $process.ExitCode; stdout = $stdout.GetAwaiter().GetResult(); stderr = $stderr.GetAwaiter().GetResult() }
    } finally { $process.Dispose() }
}
function Assert-Success($Result) {
    if ($Result.exitCode -ne 0) { throw "Probe process failed: $($Result.stderr) $($Result.stdout)" }
}
function Save-Result([string]$Directory, [string]$Name, $Result) {
    $Result | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Directory "$Name.json") -Encoding utf8
}
function Manifest([string]$Directory) {
    @(Get-ChildItem -LiteralPath $Directory -File | Sort-Object Name | ForEach-Object {
        [ordered]@{ name = $_.Name; size = $_.Length; sha256 = (Get-FileHash -LiteralPath $_.FullName).Hash }
    })
}
$version = Invoke-Owned 'rustc' @('-vV') $PWD.Path
Assert-Success $version
if ($version.stdout -notmatch 'release: 1\.100\.0\r?\n' -or
    $version.stdout -notmatch 'host: x86_64-pc-windows-msvc') { throw 'Use pinned Rust 1.100.0 Windows x64.' }
$sysroot = Invoke-Owned 'rustc' @('--print', 'sysroot') $PWD.Path
Assert-Success $sysroot
$compiler = Join-Path $sysroot.stdout.Trim() 'bin/rustc.exe'
$runtime = Join-Path $sysroot.stdout.Trim() 'lib/rustlib/x86_64-pc-windows-msvc/lib'
$std = @(Get-ChildItem -LiteralPath $runtime -Filter 'std-*.dll')
if ($std.Count -ne 1) { throw 'Expected one pinned std runtime DLL.' }
$linker = Join-Path $sysroot.stdout.Trim() 'lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe'
$common = @('--edition=2024', '--target=x86_64-pc-windows-msvc', '-Cdebuginfo=0', '-Cpanic=unwind',
    "-Clinker=$linker", '-Clink-arg=/Brepro', '-Clink-arg=/DEBUG:NONE')
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = Invoke-Owned $vswhere @('-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath') $PWD.Path
Assert-Success $vs
$tools = Get-ChildItem -LiteralPath (Join-Path $vs.stdout.Trim() 'VC/Tools/MSVC') -Directory |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
$dumpbin = Join-Path $tools.FullName 'bin/Hostx64/x64/dumpbin.exe'
$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-dylib-probe-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($root)
"Evidence tree: $root"
$loader = @'
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
#[link(name="kernel32")] unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetLastError() -> u32;
    fn FreeLibrary(module: *mut c_void) -> i32;
}
fn main() {
    let path = std::env::args_os().nth(1).unwrap();
    let wide: Vec<u16> = OsStr::new(&path).encode_wide().chain(Some(0)).collect();
    unsafe {
        let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x1100);
        if module.is_null() { println!("load-error={}", GetLastError()); std::process::exit(7); }
        assert_ne!(FreeLibrary(module), 0);
        println!("loaded");
    }
}
'@
$results = @()
foreach ($candidate in 'rust-only', 'dynamic-std', 'rust-dependency') {
    $base = Join-Path $root $candidate
    $local = Join-Path $base 'local'
    $worker = Join-Path $base 'worker'
    $returned = Join-Path $base 'returned'
    foreach ($directory in $local, $worker, $returned) { $null = [IO.Directory]::CreateDirectory($directory) }
    $dynamic = $candidate -ne 'rust-only'
    $profile = if ($dynamic) { @('-Cprefer-dynamic=yes') } else { @('-Cprefer-dynamic=no') }
    $source = 'pub fn value() -> String { format!("dylib={}", 42) }'
    if ($candidate -eq 'rust-dependency') {
        [IO.File]::WriteAllText((Join-Path $local 'dep.rs'), 'pub fn value() -> u32 { 42 }')
        Assert-Success (Invoke-Owned $compiler ($common + $profile + @('--crate-name=dep', '--crate-type=dylib', '-Cmetadata=original', 'dep.rs')) $local)
        foreach ($name in 'dep.dll', 'dep.dll.lib') { [IO.File]::Copy((Join-Path $local $name), (Join-Path $worker $name)) }
        $source = 'pub fn value() -> String { format!("dylib={}", dep::value()) }'
    }
    $manifests = @{}
    $builds = @{}
    foreach ($layout in $local, $worker) {
        [IO.File]::WriteAllText((Join-Path $layout 'lib.rs'), $source)
        $out = Join-Path $layout 'out'
        $null = [IO.Directory]::CreateDirectory($out)
        $arguments = $common + $profile + @('--crate-name=probe', '--crate-type=dylib', '--emit=dep-info,link', '--out-dir', $out)
        if ($candidate -eq 'rust-dependency') { $arguments += @('--extern', "dep=$layout/dep.dll") }
        if ($layout -eq $worker) { $arguments += "--remap-path-prefix=$worker=$local" }
        $builds[$layout] = Invoke-Owned $compiler ($arguments + (Join-Path $layout 'lib.rs')) $layout
        Save-Result $layout 'assembly' $builds[$layout]
        Assert-Success $builds[$layout]
        $manifests[$layout] = Manifest $out
        if (($manifests[$layout].name -join ',') -cne 'probe.d,probe.dll,probe.dll.lib') { throw 'Unexpected dylib output set; re-evaluate artifact coverage.' }
        foreach ($kind in 'exports', 'imports', 'headers') {
            $inspection = Invoke-Owned $dumpbin @('/nologo', "/$kind", 'out/probe.dll') $layout
            Assert-Success $inspection
            Save-Result $layout $kind $inspection
            if ($kind -eq 'exports' -and $inspection.stdout -notmatch 'rust_metadata_probe') { throw 'Rust metadata export absent.' }
            if ($dynamic -and $kind -eq 'imports' -and $inspection.stdout -notmatch [regex]::Escape($std[0].Name)) { throw 'Dynamic std import absent.' }
            if ($candidate -eq 'rust-dependency' -and $kind -eq 'imports' -and $inspection.stdout -notmatch 'dep.dll') { throw 'Rust dependency import absent.' }
        }
    }
    $artifactEquality = @{}
    foreach ($name in 'probe.dll', 'probe.dll.lib') {
        if ((Get-FileHash -LiteralPath (Join-Path $local "out/$name")).Hash -cne
            (Get-FileHash -LiteralPath (Join-Path $worker "out/$name")).Hash) { $artifactEquality[$name] = $false } else { $artifactEquality[$name] = $true }
        [IO.File]::Copy((Join-Path $worker "out/$name"), (Join-Path $returned $name))
    }
    $depInfo = [IO.File]::ReadAllText((Join-Path $local 'out/probe.d'))
    if ($depInfo -cne [IO.File]::ReadAllText((Join-Path $worker 'out/probe.d')).Replace('\worker\', '\local\') -or
        $builds[$local].stderr -cne $builds[$worker].stderr -or $builds[$local].stdout -cne $builds[$worker].stdout) { throw 'Dep-info/diagnostic equivalence failed.' }
    [IO.File]::WriteAllText((Join-Path $returned 'loader.rs'), $loader)
    Assert-Success (Invoke-Owned $compiler ($common + @('--crate-name=loader', 'loader.rs')) $returned)
    $initial = Invoke-Owned (Join-Path $returned 'loader.exe') @((Join-Path $returned 'probe.dll')) $local
    Save-Result $returned 'initial-load' $initial
    if ($dynamic) {
        if ($initial.exitCode -ne 7 -or $initial.stdout.Trim() -cne 'load-error=126') { throw 'Expected missing runtime despite DLL link success.' }
        if ($depInfo -match [regex]::Escape($std[0].Name)) { throw 'std runtime now appears in dep-info; re-evaluate blocker.' }
        [IO.File]::Copy($std[0].FullName, (Join-Path $returned $std[0].Name))
        [IO.File]::Copy($std[0].FullName, (Join-Path $local $std[0].Name))
    } else { Assert-Success $initial }
    $metadataRejected = $false
    if ($candidate -eq 'rust-dependency') {
        # Identical source/API, but a different Rust crate identity. This is not
        # a different compiler-version test and must not be reported as one.
        $wrong = Join-Path $base 'wrong-metadata'
        $null = [IO.Directory]::CreateDirectory($wrong)
        [IO.File]::Copy((Join-Path $local 'dep.rs'), (Join-Path $wrong 'dep.rs'))
        Assert-Success (Invoke-Owned $compiler ($common + $profile + @('--crate-name=dep', '--crate-type=dylib', '-Cmetadata=other', 'dep.rs')) $wrong)
        [IO.File]::WriteAllText((Join-Path $wrong 'main.rs'), 'fn main() { println!("{}", probe::value()); }')
        $bad = Invoke-Owned $compiler ($common + $profile + @('--crate-name=consumer', '--extern', "probe=$returned/probe.dll", '-Ldependency=.', 'main.rs')) $wrong
        Save-Result $wrong 'consumer-build' $bad
        if ($bad.exitCode -eq 0 -or $bad.stderr -notmatch 'E0460|E0463') { throw 'Expected Rust dependency metadata rejection.' }
        $metadataRejected = $true
        $missingDep = Invoke-Owned (Join-Path $returned 'loader.exe') @((Join-Path $returned 'probe.dll')) $local
        Save-Result $returned 'std-only-load' $missingDep
        if ($missingDep.exitCode -ne 7 -or $missingDep.stdout.Trim() -cne 'load-error=126') { throw 'Expected transitive Rust DLL missing with std supplied.' }
        foreach ($name in 'dep.dll', 'dep.dll.lib') { [IO.File]::Copy((Join-Path $worker $name), (Join-Path $returned $name)) }
    }
    $consumerRejected = $false
    foreach ($layout in $local, $returned) {
        if ($layout -eq $local) { [IO.File]::Copy((Join-Path $local 'out/probe.dll'), (Join-Path $local 'probe.dll')) }
        [IO.File]::WriteAllText((Join-Path $layout 'main.rs'), 'fn main() { let value: String = probe::value(); assert_eq!(value, "dylib=42"); println!("{value}"); }')
        $search = if ($layout -eq $local) { Join-Path $local 'out' } else { $returned }
        $build = Invoke-Owned $compiler ($common + $profile + @('--crate-name=consumer', '--extern', "probe=$search/probe.dll", "-Ldependency=$layout", 'main.rs')) $layout
        Save-Result $layout 'consumer-build' $build
        if (-not $dynamic) {
            if ($build.exitCode -eq 0 -or $build.stderr -notmatch 'cannot satisfy dependencies') { throw 'Expected static-std Rust consumer rejection.' }
            $consumerRejected = $true
        } else { Assert-Success $build }
    }
    if ($consumerRejected) {
        $results += [ordered]@{ candidate = $candidate; localArtifacts = $manifests[$local]; workerArtifacts = $manifests[$worker]; artifactEquality = $artifactEquality; depInfoEquivalent = $true; diagnosticsEquivalent = $true; initialLoadExit = $initial.exitCode; consumerRejected = $true }
        "${candidate}: static-std Rust consumer rejected; DLL equivalent=$($artifactEquality['probe.dll'])"
        continue
    }
    $consumerEquivalent = (Get-FileHash -LiteralPath (Join-Path $local 'consumer.exe')).Hash -ceq (Get-FileHash -LiteralPath (Join-Path $returned 'consumer.exe')).Hash
    $localRun = Invoke-Owned (Join-Path $local 'consumer.exe') @() $worker
    $run = Invoke-Owned (Join-Path $returned 'consumer.exe') @() $worker
    $load = Invoke-Owned (Join-Path $returned 'loader.exe') @((Join-Path $returned 'probe.dll')) $worker
    Save-Result $local 'consumer-run' $localRun
    Save-Result $returned 'consumer-run' $run
    Save-Result $returned 'complete-load' $load
    foreach ($result in $localRun, $run, $load) { Assert-Success $result }
    if ($localRun.stdout.Trim() -cne 'dylib=42' -or $run.stdout.Trim() -cne 'dylib=42' -or $load.stdout.Trim() -cne 'loaded') { throw 'Rust consumer/loader mismatch.' }
    $results += [ordered]@{ candidate = $candidate; localArtifacts = $manifests[$local]; workerArtifacts = $manifests[$worker]; artifactEquality = $artifactEquality; depInfoEquivalent = $true; diagnosticsEquivalent = $true; consumerExecutableEquivalent = $consumerEquivalent; initialLoadExit = $initial.exitCode; metadataRejected = $metadataRejected; returnedConsumerExit = $run.exitCode; completeLoadExit = $load.exitCode }
    "${candidate}: DLL equivalent=$($artifactEquality['probe.dll']); consumer equivalent=$consumerEquivalent; initialLoadExit=$($initial.exitCode)"
}
$report = Join-Path $root 'report.json'
[ordered]@{ compiler = $version.stdout; compilerSha256 = (Get-FileHash -LiteralPath $compiler).Hash; stdRuntime = $std[0].Name; stdSha256 = (Get-FileHash -LiteralPath $std[0].FullName).Hash; root = $root; results = $results; ready = $false } |
    ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $report -Encoding utf8
"Evidence retained: $report"
if ($RequireReady) { throw 'Dylib readiness gate failed: Rust metadata identity, compiler ABI/runtime closure and loader policy are not a verified production contract; keep dylib local.' }
