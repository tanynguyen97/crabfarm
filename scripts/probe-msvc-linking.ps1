#Requires -Version 7.4
# Independent rustc baseline; no farm or machine configuration is modified.
$ErrorActionPreference = 'Stop'
$triple = 'x86_64-pc-windows-msvc'
if (-not $IsWindows) { throw "This probe requires $triple." }
$version = & rustc -vV
if ($LASTEXITCODE -ne 0 -or $version -notcontains "host: $triple") {
    throw "The active Rust toolchain must target $triple."
}
$sysroot = & rustc --print sysroot
if ($LASTEXITCODE -ne 0) { throw 'Could not resolve the active Rust sysroot.' }
$compiler = Join-Path $sysroot 'bin/rustc.exe'
$linker = Join-Path $sysroot "lib/rustlib/$triple/bin/rust-lld.exe"
if (-not (Test-Path -LiteralPath $linker -PathType Leaf)) { throw 'The active sysroot has no rust-lld.exe.' }

$root = Join-Path ([IO.Path]::GetTempPath()) "crabfarm-link-probe-$([guid]::NewGuid().ToString('N'))"
$local = Join-Path $root 'local'
$sandbox = Join-Path $root 'sandbox'
$source = @"
fn main() {
    println!("{}", file!());
}

#[test]
fn source_path_matches_submitter() {
    assert!(file!().ends_with(r"\local\main.rs"));
}
"@
try {
    foreach ($layout in $local, $sandbox) {
        $null = [IO.Directory]::CreateDirectory($layout)
        [IO.File]::WriteAllText((Join-Path $layout 'main.rs'), $source)
    }
    foreach ($kind in 'binary', 'test') {
        foreach ($layout in $local, $sandbox) {
            $out = Join-Path $layout $kind
            $null = [IO.Directory]::CreateDirectory($out)
            $rustcArgs = @(
                '--crate-name', 'probe', '--target', $triple, '--emit=dep-info,link',
                '--out-dir', $out, "-Clinker=$linker", '-Cdebuginfo=0',
                '-Clink-arg=/Brepro', '-Clink-arg=/DEBUG:NONE'
            )
            if ($kind -eq 'binary') { $rustcArgs += '--crate-type=bin' } else { $rustcArgs += '--test' }
            if ($layout -eq $sandbox) { $rustcArgs += "--remap-path-prefix=$sandbox=$local" }
            Push-Location -LiteralPath $layout
            try {
                & $compiler @rustcArgs (Join-Path $layout 'main.rs')
                if ($LASTEXITCODE -ne 0) { throw "Independent $kind compilation failed." }
            } finally { Pop-Location }
            $files = @(Get-ChildItem -LiteralPath $out -Name | Sort-Object)
            if (($files -join ',') -cne 'probe.d,probe.exe') { throw "Unexpected $kind output set." }
        }
        $localOut = Join-Path $local $kind
        $sandboxOut = Join-Path $sandbox $kind
        $localExe = Join-Path $localOut 'probe.exe'
        $sandboxExe = Join-Path $sandboxOut 'probe.exe'
        if ((Get-FileHash -LiteralPath $localExe).Hash -ne (Get-FileHash -LiteralPath $sandboxExe).Hash) {
            throw "The independent $kind executables differ."
        }
        $localDep = [IO.File]::ReadAllText((Join-Path $localOut 'probe.d'))
        $sandboxDep = [IO.File]::ReadAllText((Join-Path $sandboxOut 'probe.d'))
        # Only the final directory component differs, preserving Makefile space escapes.
        if (-not $sandboxDep.Contains('\sandbox\') -or
            $sandboxDep.Replace('\sandbox\', '\local\') -cne $localDep) {
            throw "The $kind dep-info differs after mapping paths back."
        }
        [IO.File]::Copy($sandboxExe, $localExe, $true)
        if ($kind -eq 'binary') {
            $reported = & $localExe
            if ($LASTEXITCODE -ne 0 -or $reported -cne (Join-Path $local 'main.rs')) {
                throw 'The returned binary did not report the submitter source path.'
            }
        } else {
            $testOutput = & $localExe --exact source_path_matches_submitter
            if ($LASTEXITCODE -ne 0 -or -not ($testOutput -match '1 passed; 0 failed')) {
                throw 'The returned test harness did not pass its source path assertion.'
            }
        }
        "${kind}: byte-identical executable, matching mapped dep-info and successful local execution."
    }
} finally {
    foreach ($layout in $local, $sandbox) {
        foreach ($kind in 'binary', 'test') {
            $out = Join-Path $layout $kind
            if ([IO.Directory]::Exists($out)) {
                foreach ($file in [IO.Directory]::EnumerateFiles($out)) { [IO.File]::Delete($file) }
                [IO.Directory]::Delete($out)
            }
        }
        if ([IO.Directory]::Exists($layout)) {
            [IO.File]::Delete((Join-Path $layout 'main.rs'))
            [IO.Directory]::Delete($layout)
        }
    }
    if ([IO.Directory]::Exists($root)) { [IO.Directory]::Delete($root) }
}
