#requires -Version 7.4
[CmdletBinding()]
param(
    [ValidateSet('Watch', 'Once', 'Status')]
    [string]$Action = 'Watch',
    [ValidateRange(1, 3600)] [int]$PollSeconds = 10,
    [ValidateRange(1, 3600)] [int]$RetrySeconds = 60
)

$ErrorActionPreference = 'Stop'

function Test-DevBuildDue([string]$Commit, [string]$LastAttempt, [datetime]$RetryAt) {
    return $Commit -ne $LastAttempt -or [datetime]::UtcNow -ge $RetryAt
}

function Get-DevBuildArguments([string]$Target) {
    return @('build', '--release', '--locked', '-p', 'crabfarm', '-p', 'crabfarm-ui',
        '--bins', '--jobs', '2', '--target-dir', $Target)
}

function Get-DevSnapshotRecord([string]$Commit, [string]$Directory) {
    return @{ commit = $Commit; directory = $Directory; builtUtc = [datetime]::UtcNow.ToString('o') }
}

function Publish-DevSnapshot([string]$State, [string]$Commit, [string]$BuiltDirectory) {
    $generation = Join-Path $State "snapshots/$Commit-$([guid]::NewGuid().ToString('N'))"
    $null = New-Item -ItemType Directory -Force -Path $generation
    foreach ($name in @('crabfarm.exe', 'crabfarmd.exe', 'cargo-crabfarm.exe', 'crabfarm-ui.exe')) {
        $built = Join-Path $BuiltDirectory $name
        $copied = Join-Path $generation $name
        Copy-Item -LiteralPath $built -Destination $copied
        if ((Get-FileHash -LiteralPath $built).Hash -ne (Get-FileHash -LiteralPath $copied).Hash) { throw 'Snapshot hash mismatch.' }
    }
    $record = Get-DevSnapshotRecord $Commit $generation
    $temporary = Join-Path $State 'latest.next.json'
    $record | ConvertTo-Json | Set-Content -LiteralPath $temporary -Encoding utf8
    [IO.File]::Move($temporary, (Join-Path $State 'latest.json'), $true)
    return $generation
}

function Invoke-DevCommand([string]$Executable, [string[]]$Arguments, [string]$Directory,
    [int]$TimeoutSeconds = 60, [string]$Log = '') {
    $info = [Diagnostics.ProcessStartInfo]::new($Executable)
    $info.WorkingDirectory = $Directory
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    foreach ($argument in $Arguments) { $info.ArgumentList.Add($argument) }
    if ([IO.Path]::GetFileNameWithoutExtension($Executable) -eq 'cargo' -and $Log) {
        # Do not discover the enclosing main checkout's tags from an archive.
        $info.Environment['GIT_CEILING_DIRECTORIES'] = Split-Path $Directory -Parent
        $info.Environment['CARGO_INCREMENTAL'] = '0'
    }
    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $info
    $started = $false
    try {
        $null = $child.Start()
        $started = $true
        $stdout = $child.StandardOutput.ReadToEndAsync()
        $stderr = $child.StandardError.ReadToEndAsync()
        if (-not $child.WaitForExit($TimeoutSeconds * 1000)) {
            $child.Kill($true)
            $null = $child.WaitForExit(10000)
            throw "$Executable exceeded its timeout."
        }
        if (-not [Threading.Tasks.Task]::WaitAll(@($stdout, $stderr), 10000)) {
            throw "$Executable output capture exceeded its timeout."
        }
        if ($Log) { [IO.File]::WriteAllText($Log, $stdout.Result + $stderr.Result) }
        if ($child.ExitCode -ne 0) {
            # Compiler diagnostics go to the local build log, not watcher messages.
            throw "$Executable failed with exit code $($child.ExitCode). See the build log when available."
        }
        return $stdout.Result.Trim()
    }
    finally {
        # Ctrl+C or timeout must not leave this watcher's own compiler running.
        if ($started -and -not $child.HasExited) {
            $child.Kill($true)
            $null = $child.WaitForExit(10000)
        }
        $child.Dispose()
    }
}

function Invoke-DevWatch {
    if (-not $IsWindows) { throw 'This watcher requires Windows and PowerShell 7.4+.' }
    $root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
    $state = Join-Path $root '.dev/build-watch'
    $latest = Join-Path $state 'latest.json'
    if ($Action -eq 'Status') {
        if (Test-Path -LiteralPath $latest) { Get-Content -LiteralPath $latest }
        else { 'No successful dev snapshot yet.' }
        return
    }
    $keyBytes = [Text.Encoding]::UTF8.GetBytes($root.ToLowerInvariant().TrimEnd('\', '/'))
    $key = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($keyBytes)).ToLowerInvariant().Substring(0, 16)
    $mutex = [Threading.Mutex]::new($false, "Local\crabfarm-build-watch-$key")
    $held = $false
    try {
        try { $held = $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { throw 'A build watcher is already active for this checkout.' }
        $git = (Get-Command git -CommandType Application).Source
        $cargo = (Get-Command cargo -CommandType Application).Source
        $tar = (Get-Command tar -CommandType Application).Source
        $metadata = Invoke-DevCommand $cargo @('metadata', '--no-deps', '--locked', '--format-version', '1') $root | ConvertFrom-Json
        $target = Join-Path (Split-Path $metadata.target_directory -Parent) "crabfarm-dev-watch/$key"
        # Require the configured self-host wrapper; never silently bootstrap or bypass it.
        $config = Join-Path $root '.cargo/config.toml'
        if (-not (Test-Path -LiteralPath $config)) { throw 'Machine-local self-host Cargo config is required.' }
        $configText = Get-Content -LiteralPath $config -Raw
        $wrapper = [regex]::Match($configText, '(?m)^rustc-wrapper\s*=\s*"([^"]+)"')
        if (-not $wrapper.Success -or
            [IO.Path]::GetFileNameWithoutExtension($wrapper.Groups[1].Value) -ne 'crabfarm' -or
            -not (Test-Path -LiteralPath $wrapper.Groups[1].Value)) {
            throw 'An existing absolute crabfarm outer wrapper is required in machine-local Cargo config.'
        }
        if ([IO.Path]::GetFullPath($wrapper.Groups[1].Value).StartsWith(
            [IO.Path]::GetFullPath($target).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar,
            [StringComparison]::OrdinalIgnoreCase)) { throw 'The wrapper must be outside the watcher build output.' }
        foreach ($variable in @('RUSTC_WRAPPER', 'CARGO_BUILD_RUSTC_WRAPPER', 'RUSTC_WORKSPACE_WRAPPER', 'CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER')) {
            if (Test-Path "Env:$variable") { throw "$variable overrides wrapper routing; refusing to change or bypass it." }
        }
        $null = New-Item -ItemType Directory -Force -Path $state
        $lastSuccess = if (Test-Path -LiteralPath $latest) { (Get-Content -LiteralPath $latest -Raw | ConvertFrom-Json).commit } else { '' }
        $lastAttempt = ''
        $retryAt = [datetime]::MinValue
        do {
            try {
                $commit = Invoke-DevCommand $git @('rev-parse', '--verify', 'refs/heads/main^{commit}') $root
                if ($commit -ne $lastSuccess -and (Test-DevBuildDue $commit $lastAttempt $retryAt)) {
                    $lastAttempt = $commit
                    $retryAt = [datetime]::UtcNow.AddSeconds($RetrySeconds)
                    $source = Join-Path $state "sources/$commit"
                    $log = Join-Path $state "$commit.build.log"
                    Write-Host "Building main $($commit.Substring(0, 12)); log: $log"
                    $ready = Join-Path $source '.dev-source-ready'
                    if (-not (Test-Path -LiteralPath $ready)) {
                        $stagedSource = "$source-$([guid]::NewGuid().ToString('N'))"
                        $null = New-Item -ItemType Directory -Force -Path $stagedSource
                        $archive = Join-Path $state "$commit.tar"
                        $null = Invoke-DevCommand $git @('archive', '--format=tar', "--output=$archive", $commit) $root
                        $null = Invoke-DevCommand $tar @('-xf', $archive, '-C', $stagedSource) $root
                        Set-Content -LiteralPath (Join-Path $stagedSource '.dev-source-ready') -Value $commit
                        Move-Item -LiteralPath $stagedSource -Destination $source
                    }
                    # Untracked machine-local config is copied verbatim; its wrappers and cache
                    # remain configured. Snapshot has no Git metadata, so UI channel is dev.
                    $config = Join-Path $root '.cargo/config.toml'
                    if (-not (Test-Path -LiteralPath $config)) { throw 'Machine-local self-host Cargo config is required.' }
                    $null = New-Item -ItemType Directory -Force -Path (Join-Path $source '.cargo')
                    Copy-Item -LiteralPath $config -Destination (Join-Path $source '.cargo/config.toml') -Force
                    $null = Invoke-DevCommand $cargo (Get-DevBuildArguments $target) $source 3600 $log
                    # Stage a unique immutable generation. Never replace live executables.
                    $generation = Publish-DevSnapshot $state $commit "$target/release"
                    $lastSuccess = $commit
                    Write-Host "Dev snapshot ready: $generation"
                }
            }
            catch {
                if ($Action -eq 'Once') { throw }
                $retryAt = [datetime]::UtcNow.AddSeconds($RetrySeconds)
                Write-Warning $_.Exception.Message
            }
            if ($Action -eq 'Watch') { Start-Sleep -Seconds $PollSeconds }
        } while ($Action -eq 'Watch')
    }
    finally {
        if ($held) { $mutex.ReleaseMutex() }
        $mutex.Dispose()
    }
}

if ($MyInvocation.InvocationName -ne '.') { Invoke-DevWatch }
