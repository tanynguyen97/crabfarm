#Requires -Version 7.4
<#
.SYNOPSIS
Independent investigation, NOT an opt-in to remote debug linking.
.DESCRIPTION
Builds the same binary and test in two physical directories, remapping the worker
source path back to the submitter. Records every output, byte identity, embedded
physical paths and PE CodeView PDB references. Runs the returned executable/test
locally. No Cargo/farm configuration changes; outputs remain in a unique temp
directory for debugger inspection. -RequireEquivalent is a deliberately strict
readiness gate: it fails if any candidate differs or embeds the worker directory.
#>
param([switch]$RequireEquivalent)
$ErrorActionPreference = 'Stop'
$triple = 'x86_64-pc-windows-msvc'
if (-not $IsWindows) { throw "This probe requires $triple." }
$version = & rustc -vV
if ($LASTEXITCODE -ne 0 -or $version -notcontains "host: $triple") { throw 'Unsupported Rust host.' }
$sysroot = & rustc --print sysroot
if ($LASTEXITCODE -ne 0) { throw 'Could not resolve sysroot.' }
$compiler = Join-Path $sysroot 'bin/rustc.exe'
$linker = Join-Path $sysroot "lib/rustlib/$triple/bin/rust-lld.exe"
if (-not (Test-Path -LiteralPath $linker -PathType Leaf)) { throw 'Bundled rust-lld unavailable.' }

function Invoke-OwnedProcess([string]$File, [string[]]$Arguments, [string]$Directory) {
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
        $text = $stdout.GetAwaiter().GetResult() + $stderr.GetAwaiter().GetResult()
        if ($process.ExitCode -ne 0) { throw "Probe process failed ($($process.ExitCode)): $text" }
        return $text
    } finally { $process.Dispose() }
}

function Get-Evidence([string]$Path, [string]$Worker) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $ascii = [Text.Encoding]::Latin1.GetString($bytes)
    $utf16 = [Text.Encoding]::Unicode.GetString($bytes)
    $spellings = @($Worker, $Worker.Replace('\', '/'))
    $leaks = @($spellings | Where-Object { $ascii.Contains($_) -or $utf16.Contains($_) })
    $codeView = @()
    # RSDS + GUID (16) + age (4) + NUL-terminated PDB path. Report evidence,
    # not a substitute for validating PE/PDB structures or debugger usability.
    if ([IO.Path]::GetExtension($Path) -eq '.exe') {
        $offset = $ascii.IndexOf('RSDS', [StringComparison]::Ordinal)
        if ($offset -ge 0 -and $offset + 24 -lt $bytes.Length) {
            $end = $ascii.IndexOf([char]0, $offset + 24)
            if ($end -gt $offset + 24) {
                $codeView += [ordered]@{
                    signature = [Convert]::ToHexString($bytes[($offset + 4)..($offset + 23)])
                    pdbPath = $ascii.Substring($offset + 24, $end - $offset - 24)
                }
            }
        }
    }
    return [ordered]@{
        name = [IO.Path]::GetFileName($Path)
        size = $bytes.Length
        sha256 = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
        workerPathPresent = $leaks.Count -gt 0
        codeView = $codeView
    }
}

$root = Join-Path $env:LOCALAPPDATA "Temp/opencode/crabfarm-debug-probe-$([guid]::NewGuid().ToString('N'))"
$local = Join-Path $root 'local'
$worker = Join-Path $root 'worker'
$source = @'
fn main() { println!("{}", file!()); }
#[unsafe(no_mangle)]
pub extern "C" fn probe_export() -> u32 { 42 }
#[test]
fn source_path_matches_submitter() { assert!(file!().ends_with(r"\local\main.rs")); }
'@
foreach ($layout in $local, $worker) {
    $null = [IO.Directory]::CreateDirectory($layout)
    [IO.File]::WriteAllText((Join-Path $layout 'main.rs'), $source)
}
$profiles = @(
    @{ name = 'no-debug-control'; debug = '0'; flags = @('/DEBUG:NONE') },
    @{ name = 'implicit-pdb'; debug = '0'; flags = @() },
    @{ name = 'full-debug'; debug = '2'; flags = @('/DEBUG:FULL') },
    @{ name = 'basename-pdb'; debug = '2'; flags = @('/DEBUG:FULL', '/PDBALTPATH:probe.pdb') },
    @{ name = 'export-no-debug'; debug = '0'; flags = @('/DEBUG:NONE', '/EXPORT:probe_export') }
)
$results = @()
foreach ($profile in $profiles) {
    foreach ($kind in 'binary', 'test') {
        $evidence = @{}
        foreach ($layout in $local, $worker) {
            $out = Join-Path $layout "$($profile.name)-$kind"
            $null = [IO.Directory]::CreateDirectory($out)
            $arguments = @('--crate-name', 'probe', '--edition=2024', '--target', $triple,
                '--emit=dep-info,link', '--out-dir', $out, "-Clinker=$linker",
                "-Cdebuginfo=$($profile.debug)", '-Clink-arg=/Brepro')
            foreach ($flag in $profile.flags) { $arguments += "-Clink-arg=$flag" }
            if ($kind -eq 'binary') { $arguments += '--crate-type=bin' } else { $arguments += '--test' }
            if ($layout -eq $worker) { $arguments += "--remap-path-prefix=$worker=$local" }
            $arguments += Join-Path $layout 'main.rs'
            $null = Invoke-OwnedProcess $compiler $arguments $layout
            $evidence[$layout] = @(Get-ChildItem -LiteralPath $out -File | Sort-Object Name |
                ForEach-Object { Get-Evidence $_.FullName $worker })
        }
        $localOut = Join-Path $local "$($profile.name)-$kind"
        $workerOut = Join-Path $worker "$($profile.name)-$kind"
        $comparisons = @()
        foreach ($artifact in $evidence[$local]) {
            $other = @($evidence[$worker] | Where-Object { $_.name -ceq $artifact.name })
            $equal = $other.Count -eq 1 -and $artifact.sha256 -ceq $other[0].sha256
            if ($artifact.name -eq 'probe.d' -and $other.Count -eq 1) {
                $equal = [IO.File]::ReadAllText((Join-Path $localOut 'probe.d')) -ceq
                    [IO.File]::ReadAllText((Join-Path $workerOut 'probe.d')).Replace('\worker\', '\local\')
            }
            $comparisons += [ordered]@{ name = $artifact.name; equivalent = $equal }
        }
        # Retain the independent local outputs. Test the returned set in its own
        # submitter-side directory, not with an accidentally retained local PDB.
        $returned = Join-Path $local "returned-$($profile.name)-$kind"
        $null = [IO.Directory]::CreateDirectory($returned)
        foreach ($file in Get-ChildItem -LiteralPath $workerOut -File) {
            [IO.File]::Copy($file.FullName, (Join-Path $returned $file.Name))
        }
        $exe = Join-Path $returned 'probe.exe'
        if ($kind -eq 'binary') {
            $text = Invoke-OwnedProcess $exe @() $local
            if ($text.Trim() -cne (Join-Path $local 'main.rs')) { throw 'Returned source path mismatch.' }
        } else {
            $text = Invoke-OwnedProcess $exe @('--exact', 'source_path_matches_submitter') $local
            if ($text -notmatch '1 passed; 0 failed') { throw 'Returned test did not execute.' }
        }
        $equivalent = $evidence[$local].Count -eq $evidence[$worker].Count -and
            @($comparisons | Where-Object { -not $_.equivalent }).Count -eq 0 -and
            @($evidence[$worker] | Where-Object { $_.name -ne 'probe.d' -and $_.workerPathPresent }).Count -eq 0
        $results += [ordered]@{
            profile = $profile.name; kind = $kind; flags = $profile.flags; debuginfo = $profile.debug
            equivalent = $equivalent; localExecutionPassed = $true
            local = $evidence[$local]; worker = $evidence[$worker]; comparisons = $comparisons
        }
        "$($profile.name)/${kind}: equivalent=$equivalent; returned execution passed"
    }
}
$report = Join-Path $root 'report.json'
[ordered]@{ compiler = $version; root = $root; results = $results } |
    ConvertTo-Json -Depth 12 | Set-Content -LiteralPath $report -Encoding utf8
"Evidence retained: $report"
if (@($results | Where-Object { $_.profile -eq 'no-debug-control' -and -not $_.equivalent }).Count) {
    throw 'Existing no-debug control regressed; do not interpret candidate evidence.'
}
if ($RequireEquivalent -and @($results | Where-Object { -not $_.equivalent }).Count) {
    throw 'Debug/companion readiness gate failed; keep these profiles local.'
}
