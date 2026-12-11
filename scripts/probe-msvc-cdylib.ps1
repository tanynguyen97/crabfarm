#Requires -Version 7.4
<#
.SYNOPSIS
Bounded Windows x64 cdylib experiment, never production admission.
.DESCRIPTION
Compare independently linked DLL/import/export artifacts, then use returned
outputs in local import-linked and explicit-loader consumers. Retains evidence.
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
$linker = Join-Path $sysroot.stdout.Trim() 'lib/rustlib/x86_64-pc-windows-msvc/bin/rust-lld.exe'
$common = @('--edition=2024', '--target=x86_64-pc-windows-msvc', '-Cdebuginfo=0', '-Cpanic=abort',
    "-Clinker=$linker", '-Clink-arg=/Brepro', '-Clink-arg=/DEBUG:NONE')
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = Invoke-Owned $vswhere @('-latest', '-products', '*', '-requires', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', '-property', 'installationPath') $PWD.Path
Assert-Success $vs
$tools = Get-ChildItem -LiteralPath (Join-Path $vs.stdout.Trim() 'VC/Tools/MSVC') -Directory |
    Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
$bin = Join-Path $tools.FullName 'bin/Hostx64/x64'
$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-cdylib-probe-$([guid]::NewGuid().ToString('N'))"
$null = [IO.Directory]::CreateDirectory($root)
"Evidence tree: $root"
$loader = @'
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
#[link(name="kernel32")] unsafe extern "system" {
    fn LoadLibraryExW(path: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetLastError() -> u32;
    fn FreeLibrary(module: *mut c_void) -> i32;
}
fn main() {
    let path = std::env::args_os().nth(1).unwrap();
    let wide: Vec<u16> = OsStr::new(&path).encode_wide().chain(Some(0)).collect();
    unsafe {
        // Search the specified DLL's directory plus System32, not cwd or PATH.
        let module = LoadLibraryExW(wide.as_ptr(), std::ptr::null_mut(), 0x1100);
        if module.is_null() { println!("load-error={}", GetLastError()); std::process::exit(7); }
        let symbol = GetProcAddress(module, c"probe_value".as_ptr().cast());
        assert!(!symbol.is_null());
        let value: unsafe extern "C" fn() -> i32 = std::mem::transmute(symbol);
        assert_eq!(value(), 42);
        assert_ne!(FreeLibrary(module), 0);
        println!("cdylib=42");
    }
}
'@
$consumer = '#[link(name="probe.dll", kind="dylib")] unsafe extern "C" { fn probe_value() -> i32; } fn main() { assert_eq!(unsafe { probe_value() }, 42); println!("cdylib=42"); }'
$results = @()
foreach ($candidate in 'rust-only', 'plain-coff', 'dynamic-companion') {
    $base = Join-Path $root $candidate
    $local = Join-Path $base 'local'
    $worker = Join-Path $base 'worker'
    $returned = Join-Path $base 'returned'
    foreach ($directory in $local, $worker, $returned) { $null = [IO.Directory]::CreateDirectory($directory) }
    $source = '#[unsafe(no_mangle)] pub extern "C" fn probe_value() -> i32 { 42 }'
    if ($candidate -eq 'plain-coff') {
        [IO.File]::WriteAllText((Join-Path $local 'native.c'), 'int native_value(void) { return 42; }')
        Assert-Success (Invoke-Owned (Join-Path $bin 'cl.exe') @('/nologo', '/c', '/O2', '/GS-', '/Brepro', '/Fonative.obj', 'native.c') $local)
        Assert-Success (Invoke-Owned (Join-Path $bin 'lib.exe') @('/nologo', '/Brepro', '/OUT:bundle.lib', 'native.obj') $local)
        [IO.File]::Copy((Join-Path $local 'bundle.lib'), (Join-Path $worker 'bundle.lib'))
        $source = '#[link(name="bundle", kind="static")] unsafe extern "C" { fn native_value() -> i32; } #[unsafe(no_mangle)] pub extern "C" fn probe_value() -> i32 { unsafe { native_value() } }'
    }
    if ($candidate -eq 'dynamic-companion') {
        [IO.File]::WriteAllText((Join-Path $local 'companion.rs'), '#[unsafe(no_mangle)] pub extern "C" fn companion_value() -> i32 { 42 }')
        Assert-Success (Invoke-Owned $compiler ($common + @('--crate-name=companion', '--crate-type=cdylib', 'companion.rs')) $local)
        # An import library is sufficient to link, but is not a runtime closure.
        [IO.File]::Copy((Join-Path $local 'companion.dll.lib'), (Join-Path $worker 'companion.dll.lib'))
        $source = '#[link(name="companion.dll", kind="dylib")] unsafe extern "C" { fn companion_value() -> i32; } #[unsafe(no_mangle)] pub extern "C" fn probe_value() -> i32 { unsafe { companion_value() } }'
    }
    $manifests = @{}
    $builds = @{}
    foreach ($layout in $local, $worker) {
        [IO.File]::WriteAllText((Join-Path $layout 'lib.rs'), $source)
        $out = Join-Path $layout 'out'
        $null = [IO.Directory]::CreateDirectory($out)
        $arguments = $common + @('--crate-name=probe', '--crate-type=cdylib', '--emit=dep-info,link', '--out-dir', $out, "-Lnative=$layout")
        if ($layout -eq $worker) { $arguments += "--remap-path-prefix=$worker=$local" }
        $builds[$layout] = Invoke-Owned $compiler ($arguments + (Join-Path $layout 'lib.rs')) $layout
        Save-Result $layout 'assembly' $builds[$layout]
        Assert-Success $builds[$layout]
        $manifests[$layout] = Manifest $out
        if (($manifests[$layout].name -join ',') -cne 'probe.d,probe.dll,probe.dll.lib') { throw 'Unexpected cdylib output set; re-evaluate artifact coverage.' }
        foreach ($kind in 'exports', 'imports', 'headers') {
            $inspection = Invoke-Owned (Join-Path $bin 'dumpbin.exe') @('/nologo', "/$kind", 'out/probe.dll') $layout
            Assert-Success $inspection
            Save-Result $layout $kind $inspection
            if ($kind -eq 'exports' -and $inspection.stdout -notmatch 'probe_value') { throw 'Export absent.' }
            if ($candidate -eq 'dynamic-companion' -and $kind -eq 'imports' -and $inspection.stdout -notmatch 'companion.dll') { throw 'Runtime dependency absent.' }
        }
    }
    foreach ($name in 'probe.dll', 'probe.dll.lib') {
        if ((Get-FileHash -LiteralPath (Join-Path $local "out/$name")).Hash -cne
            (Get-FileHash -LiteralPath (Join-Path $worker "out/$name")).Hash) { throw "Artifact equivalence failed: $name" }
        [IO.File]::Copy((Join-Path $worker "out/$name"), (Join-Path $returned $name))
    }
    $dep = [IO.File]::ReadAllText((Join-Path $local 'out/probe.d'))
    if ($dep -cne [IO.File]::ReadAllText((Join-Path $worker 'out/probe.d')).Replace('\worker\', '\local\') -or
        $builds[$local].stderr -cne $builds[$worker].stderr -or $builds[$local].stdout -cne $builds[$worker].stdout) { throw 'Dep-info/diagnostic equivalence failed.' }
    foreach ($layout in $local, $returned) {
        if ($layout -eq $local) { [IO.File]::Copy((Join-Path $local 'out/probe.dll'), (Join-Path $local 'probe.dll')) }
        [IO.File]::WriteAllText((Join-Path $layout 'main.rs'), $consumer)
        [IO.File]::WriteAllText((Join-Path $layout 'loader.rs'), $loader)
        $search = if ($layout -eq $local) { Join-Path $local 'out' } else { $returned }
        $consumerBuild = Invoke-Owned $compiler ($common + @('--crate-name=consumer', "-Lnative=$search", 'main.rs')) $layout
        $loaderBuild = Invoke-Owned $compiler ($common + @('--crate-name=loader', 'loader.rs')) $layout
        Save-Result $layout 'consumer-build' $consumerBuild
        Save-Result $layout 'loader-build' $loaderBuild
        Assert-Success $consumerBuild
        Assert-Success $loaderBuild
    }
    foreach ($name in 'consumer.exe', 'loader.exe') {
        if ((Get-FileHash -LiteralPath (Join-Path $local $name)).Hash -cne (Get-FileHash -LiteralPath (Join-Path $returned $name)).Hash) { throw 'Consumer executable equivalence failed.' }
    }
    $localRun = Invoke-Owned (Join-Path $local 'consumer.exe') @() $base
    Assert-Success $localRun
    $load = Invoke-Owned (Join-Path $returned 'loader.exe') @((Join-Path $returned 'probe.dll')) $local
    Save-Result $returned 'initial-load' $load
    if ($candidate -eq 'dynamic-companion') {
        if ($load.exitCode -ne 7 -or $load.stdout.Trim() -cne 'load-error=126') { throw 'Expected missing runtime DLL despite successful links and DLL present in cwd.' }
        if ($dep -match 'companion\.dll') { throw 'Runtime DLL now recorded in dep-info; re-evaluate blocker.' }
        [IO.File]::Copy((Join-Path $local 'companion.dll'), (Join-Path $returned 'companion.dll'))
    } else { Assert-Success $load }
    $run = Invoke-Owned (Join-Path $returned 'consumer.exe') @() $base
    $relocated = Invoke-Owned (Join-Path $returned 'loader.exe') @((Join-Path $returned 'probe.dll')) $worker
    Save-Result $local 'consumer-run' $localRun
    Save-Result $returned 'consumer-run' $run
    Save-Result $returned 'relocated-load' $relocated
    Assert-Success $run
    Assert-Success $relocated
    if ($run.stdout.Trim() -cne 'cdylib=42' -or $relocated.stdout.Trim() -cne 'cdylib=42' -or $localRun.stdout.Trim() -cne 'cdylib=42') { throw 'Consumer result mismatch.' }
    $results += [ordered]@{ candidate = $candidate; localArtifacts = $manifests[$local]; workerArtifacts = $manifests[$worker]; artifactsEquivalent = $true; depInfoEquivalent = $true; diagnosticsEquivalent = $true; consumerExecutableEquivalent = $true; initialLoadExit = $load.exitCode; returnedConsumerExit = $run.exitCode; relocatedLoadExit = $relocated.exitCode }
    "${candidate}: artifacts equivalent; initialLoadExit=$($load.exitCode); returnedConsumerExit=$($run.exitCode)"
}
$report = Join-Path $root 'report.json'
[ordered]@{ compiler = $version.stdout; nativeTools = $bin; root = $root; results = $results; ready = $false } |
    ConvertTo-Json -Depth 10 | Set-Content -LiteralPath $report -Encoding utf8
"Evidence retained: $report"
if ($RequireReady) { throw 'Cdylib readiness gate failed: import-library/link success and dep-info do not cover runtime DLL closure or loader search policy; keep cdylib local.' }
