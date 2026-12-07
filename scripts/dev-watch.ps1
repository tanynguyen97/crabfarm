#requires -Version 7.4
[CmdletBinding()]
param(
    [ValidateSet('Watch', 'Once', 'Status', 'Stop')]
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

function Get-DevStopRequestPath([string]$State) {
    return Join-Path $State 'stop-request.json'
}

function Test-DevStopRequested([string]$State) {
    return Test-Path -LiteralPath (Get-DevStopRequestPath $State)
}

function Get-DevCheckoutKey([string]$Root) {
    $keyBytes = [Text.Encoding]::UTF8.GetBytes($Root.ToLowerInvariant().TrimEnd('\', '/'))
    return [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($keyBytes)).ToLowerInvariant().Substring(0, 16)
}

# Get-Command returns every match on PATH, so a shadowing cargo-route dispatcher
# can turn this into a joined multi-path string. Take one real executable.
function Resolve-DevExecutable([string]$Name) {
    $match = @(Get-Command $Name -CommandType Application -ErrorAction Stop |
        Where-Object { $_.Path -and [IO.File]::Exists($_.Path) }) | Select-Object -First 1
    if (-not $match) { throw "$Name was not found as an executable." }
    return $match.Path
}

function Get-DevStateDirectory([string]$Root) {
    return Join-Path $Root '.dev/build-watch'
}

function Get-DevTargetDirectory([string]$Root, [string]$MetadataTargetDirectory) {
    $key = Get-DevCheckoutKey $Root
    return Join-Path (Split-Path $MetadataTargetDirectory -Parent) "crabfarm-dev-watch/$key"
}

# A dev process is one this checkout's watcher produced: bin or a legacy snapshot
# under .dev/build-watch, or an artifact of its keyed isolated target directory.
# Stable installs, release/ output, self-host debug builds and other checkouts
# never match, so Stop never touches them by name or by broad path prefix.
function Test-DevProcessPath([string]$ExecutablePath, [string]$Root) {
    if (-not $ExecutablePath -or -not $Root) { return $false }
    try { $path = [IO.Path]::GetFullPath($ExecutablePath) } catch { return $false }
    $separator = [IO.Path]::DirectorySeparatorChar
    $snapshot = [IO.Path]::GetFullPath((Join-Path $Root '.dev/build-watch/snapshots')).TrimEnd('\', '/') + $separator
    if ($path.StartsWith($snapshot, [StringComparison]::OrdinalIgnoreCase)) { return $true }
    $bin = [IO.Path]::GetFullPath((Join-Path $Root '.dev/build-watch/bin')).TrimEnd('\', '/') + $separator
    if ($path.StartsWith($bin, [StringComparison]::OrdinalIgnoreCase)) { return $true }
    $key = Get-DevCheckoutKey ([IO.Path]::GetFullPath($Root))
    $devTarget = [regex]::Escape("$separator") + 'crabfarm-dev-watch' + [regex]::Escape("$separator") + $key + [regex]::Escape("$separator")
    return [regex]::IsMatch($path, $devTarget, [Text.RegularExpressions.RegexOptions]::IgnoreCase)
}

function Get-DevProcesses([string]$Root) {
    foreach ($process in Get-CimInstance Win32_Process -Filter "Name='crabfarm.exe' OR Name='crabfarmd.exe' OR Name='cargo-crabfarm.exe' OR Name='crabfarm-ui.exe'") {
        if (-not $process.ExecutablePath) { continue }
        if (Test-DevProcessPath $process.ExecutablePath $Root) {
            [pscustomobject]@{ Id = [int]$process.ProcessId; Name = $process.Name; Path = $process.ExecutablePath; Started = $process.CreationDate }
        }
    }
}

function Stop-DevProcesses([string]$Root) {
    foreach ($process in @(Get-DevProcesses $Root)) {
        try {
            $live = Get-Process -Id $process.Id -ErrorAction Stop
            $null = $live.Handle
            # Validate the recorded executable and creation time against PID reuse.
            # CIM creation times lose sub-microsecond precision compared with Get-Process.
            $startedDifference = [math]::Abs($live.StartTime.ToUniversalTime().Ticks - $process.Started.ToUniversalTime().Ticks)
            if ($live.Path -ne $process.Path -or $startedDifference -ge 10) { continue }
            $live.Kill()
            $null = $live.WaitForExit(10000)
            "Stopped dev process: PID $($process.Id) $($process.Path)"
        }
        catch {
            "Skipped dev process PID $($process.Id): $($_.Exception.Message)"
        }
    }
}

function Stop-DevProcessesForBuild([string]$Root) {
    $stopped = @(Stop-DevProcesses $Root)
    foreach ($message in $stopped) { Write-Host $message }
    $remaining = @(Get-DevProcesses $Root)
    if ($remaining.Count) {
        $paths = ($remaining | ForEach-Object { $_.Path }) -join '; '
        throw "Cannot start build while watcher-owned binaries are running: $paths"
    }
}

function Clear-DevSnapshots([string]$State, [string]$Root) {
    $latest = Join-Path $State 'latest.json'
    $keep = if (Test-Path -LiteralPath $latest) {
        [IO.Path]::GetFullPath((Get-Content -LiteralPath $latest -Raw | ConvertFrom-Json).directory)
    } else { '' }
    # Retain live generations without terminating anything. If process inspection
    # fails, leave snapshots alone rather than guess whether they are in use.
    $processes = @(Get-DevProcesses $Root)
    $snapshots = Join-Path $State 'snapshots'
    if (-not (Test-Path -LiteralPath $snapshots)) { return }
    foreach ($directory in Get-ChildItem -LiteralPath $snapshots -Directory) {
        if ($directory.Name -notmatch '^[0-9a-f]{40}-[0-9a-f]{32}$' -or
            $directory.Attributes -band [IO.FileAttributes]::ReparsePoint -or
            $directory.FullName -eq $keep) { continue }
        $prefix = $directory.FullName.TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
        if (@($processes | Where-Object { ([IO.Path]::GetFullPath($_.Path)).StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) }).Count) { continue }
        try { Remove-Item -LiteralPath $directory.FullName -Recurse -Force }
        catch { Write-Warning "Retained dev snapshot $($directory.FullName): $($_.Exception.Message)" }
    }
    if (-not @(Get-ChildItem -LiteralPath $snapshots -Force).Count) {
        Remove-Item -LiteralPath $snapshots
    }
}

function Clear-DevWatchHistory([string]$State, [string]$Root) {
    Clear-DevSnapshots $State $Root
    # Only watcher-owned names are candidates; unrelated files are untouched.
    $logs = @(Get-ChildItem -LiteralPath $State -File | Where-Object { $_.Name -match '^[0-9a-f]{40}\.build\.log$' })
    $log = Join-Path $State 'latest.build.log'
    if (-not (Test-Path -LiteralPath $log) -and $logs.Count) {
        $latest = Join-Path $State 'latest.json'
        $commit = if (Test-Path -LiteralPath $latest) { (Get-Content -LiteralPath $latest -Raw | ConvertFrom-Json).commit } else { '' }
        $previous = $logs | Where-Object { $_.Name -eq "$commit.build.log" } | Select-Object -First 1
        if (-not $previous) { $previous = $logs | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1 }
        Move-Item -LiteralPath $previous.FullName -Destination $log
    }
    foreach ($file in Get-ChildItem -LiteralPath $State -File) {
        if ($file.Name -match '^[0-9a-f]{40}\.(tar|build\.log)$') {
            Remove-Item -LiteralPath $file.FullName -Force
        }
    }
    $sources = Join-Path $State 'sources'
    if (Test-Path -LiteralPath $sources) {
        foreach ($directory in Get-ChildItem -LiteralPath $sources -Directory) {
            if ($directory.Name -match '^[0-9a-f]{40}(-[0-9a-f]{32})?$' -and
                -not ($directory.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                Remove-Item -LiteralPath $directory.FullName -Recurse -Force
            }
        }
    }
}

function Publish-DevSnapshot([string]$State, [string]$Commit, [string]$BuiltDirectory, [string]$BuiltUtc = '') {
    $bin = Join-Path $State 'bin'
    $root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
    $prefix = [IO.Path]::GetFullPath($bin).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    # Join-Path/CIM and older PowerShell hosts can use different separators.
    # Normalize both sides before comparing ownership; raw prefixes miss live files.
    if (@(Get-DevProcesses $root | Where-Object { ([IO.Path]::GetFullPath($_.Path)).StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) }).Count) {
        throw 'Dev bin is in use; publication deferred until its executables exit.'
    }
    $generation = Join-Path $State "bin.next-$([guid]::NewGuid().ToString('N'))"
    $backup = Join-Path $State "bin.previous-$([guid]::NewGuid().ToString('N'))"
    $temporary = Join-Path $State 'latest.next.json'
    $replaced = $false
    $null = New-Item -ItemType Directory -Force -Path $generation
    try {
        foreach ($name in @('crabfarm.exe', 'crabfarmd.exe', 'cargo-crabfarm.exe', 'crabfarm-ui.exe')) {
            $built = Join-Path $BuiltDirectory $name
            $copied = Join-Path $generation $name
            Copy-Item -LiteralPath $built -Destination $copied
            if ((Get-FileHash -LiteralPath $built).Hash -ne (Get-FileHash -LiteralPath $copied).Hash) { throw 'Snapshot hash mismatch.' }
        }
        $record = Get-DevSnapshotRecord $Commit $bin
        if ($BuiltUtc) { $record.builtUtc = $BuiltUtc }
        $record | ConvertTo-Json | Set-Content -LiteralPath $temporary -Encoding utf8
        # Swap whole directories, not individual executables. Windows refuses a
        # rename when a newly started process locks bin; leave the old build intact.
        if (Test-Path -LiteralPath $bin) { [IO.Directory]::Move($bin, $backup) }
        [IO.Directory]::Move($generation, $bin)
        $replaced = $true
        [IO.File]::Move($temporary, (Join-Path $State 'latest.json'), $true)
    }
    catch {
        if ($replaced) { Remove-Item -LiteralPath $bin -Recurse -Force }
        if (Test-Path -LiteralPath $backup) { [IO.Directory]::Move($backup, $bin) }
        throw
    }
    finally {
        if (Test-Path -LiteralPath $generation) { Remove-Item -LiteralPath $generation -Recurse -Force }
        if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary -Force }
    }
    if (Test-Path -LiteralPath $backup) { Remove-Item -LiteralPath $backup -Recurse -Force }
    try { Clear-DevSnapshots $State $root }
    catch { Write-Warning "Dev snapshot cleanup deferred: $($_.Exception.Message)" }
    return $bin
}

function Convert-DevBinLayout([string]$State) {
    $latest = Join-Path $State 'latest.json'
    if (-not (Test-Path -LiteralPath $latest)) { return }
    $json = Get-Content -LiteralPath $latest -Raw
    $record = $json | ConvertFrom-Json
    $directory = [IO.Path]::GetFullPath($record.directory)
    $snapshots = [IO.Path]::GetFullPath((Join-Path $State 'snapshots'))
    if ((Split-Path $directory -Parent) -eq $snapshots -and
        (Split-Path $directory -Leaf) -match '^[0-9a-f]{40}-[0-9a-f]{32}$') {
        # Newer PowerShell versions deserialize ISO strings as DateTime. Read the
        # original JSON string so migration preserves provenance verbatim.
        $document = [Text.Json.JsonDocument]::Parse($json)
        try { $builtUtc = $document.RootElement.GetProperty('builtUtc').GetString() }
        finally { $document.Dispose() }
        $null = Publish-DevSnapshot $State $record.commit $directory $builtUtc
    }
}

function Invoke-DevCommand([string]$Executable, [string[]]$Arguments, [string]$Directory,
    [int]$TimeoutSeconds = 60, [string]$Log = '', [string]$StopPath = '') {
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
        $deadline = [datetime]::UtcNow.AddSeconds($TimeoutSeconds)
        while (-not $child.WaitForExit(1000)) {
            if ($StopPath -and (Test-Path -LiteralPath $StopPath)) {
                $child.Kill($true)
                $null = $child.WaitForExit(10000)
                throw 'Stopped by request.'
            }
            if ([datetime]::UtcNow -ge $deadline) {
                $child.Kill($true)
                $null = $child.WaitForExit(10000)
                throw "$Executable exceeded its timeout."
            }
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
    $state = Get-DevStateDirectory $root
    $latest = Join-Path $state 'latest.json'
    if ($Action -eq 'Status') {
        if (Test-Path -LiteralPath $latest) { Get-Content -LiteralPath $latest }
        else { 'No successful dev snapshot yet.' }
        return
    }
    $key = Get-DevCheckoutKey $root
    $mutex = [Threading.Mutex]::new($false, "Local\crabfarm-build-watch-$key")
    if ($Action -eq 'Stop') {
        # A watcher holds this mutex; Stop must never wait on it. Only an active
        # watcher or supervisor gets a stop request; stale markers are cleared at startup.
        $active = $false
        try { $active = -not $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $active = $false }
        if (-not $active) { $mutex.ReleaseMutex() }
        # The worker may be absent while a supervisor waits to restart it.
        $supervisorMutex = [Threading.Mutex]::new($false, "Local\crabfarm-build-watch-supervisor-$key")
        $supervisorHeld = $false
        try {
            try { $supervisorHeld = $supervisorMutex.WaitOne(0) }
            catch [Threading.AbandonedMutexException] { $supervisorHeld = $true }
            $active = $active -or -not $supervisorHeld
        }
        finally {
            if ($supervisorHeld) { $supervisorMutex.ReleaseMutex() }
            $supervisorMutex.Dispose()
        }
        if ($active) {
            $null = New-Item -ItemType Directory -Force -Path $state
            Set-Content -LiteralPath (Get-DevStopRequestPath $state) -Value ([datetime]::UtcNow.ToString('o')) -Encoding utf8
        }
        Stop-DevProcesses $root
        if ($active) { "Requested watcher stop for this checkout; it exits after the current step." }
        else { 'No active watcher for this checkout.' }
        $mutex.Dispose()
        return
    }
    $held = $false
    try {
        try { $held = $mutex.WaitOne(0) }
        catch [Threading.AbandonedMutexException] { $held = $true }
        if (-not $held) { throw 'A build watcher is already active for this checkout.' }
        $cargo = Resolve-DevExecutable 'cargo'
        $git = Resolve-DevExecutable 'git'
        $tar = Resolve-DevExecutable 'tar'
        $metadata = Invoke-DevCommand $cargo @('metadata', '--no-deps', '--locked', '--format-version', '1') $root | ConvertFrom-Json
        $target = Get-DevTargetDirectory $root $metadata.target_directory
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
        if (Test-DevStopRequested $state) { Remove-Item -LiteralPath (Get-DevStopRequestPath $state) -Force }
        Convert-DevBinLayout $state
        Clear-DevWatchHistory $state $root
        $lastSuccess = if (Test-Path -LiteralPath $latest) { (Get-Content -LiteralPath $latest -Raw | ConvertFrom-Json).commit } else { '' }
        $lastAttempt = ''
        $retryAt = [datetime]::MinValue
        do {
            if (Test-DevStopRequested $state) { break }
            try {
                $commit = Invoke-DevCommand $git @('rev-parse', '--verify', 'refs/heads/main^{commit}') $root
                if ($commit -ne $lastSuccess -and (Test-DevBuildDue $commit $lastAttempt $retryAt)) {
                    $lastAttempt = $commit
                    $retryAt = [datetime]::UtcNow.AddSeconds($RetrySeconds)
                    $source = Join-Path $state "sources/$commit"
                    $log = Join-Path $state 'latest.build.log'
                    Set-Content -LiteralPath $log -Value "Building main $commit" -Encoding utf8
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
                    # Stop every executable this watcher produced before Cargo starts.
                    # This prevents the current bin directory from locking publication.
                    Stop-DevProcessesForBuild $root
                    $null = Invoke-DevCommand $cargo (Get-DevBuildArguments $target) $source 3600 $log (Get-DevStopRequestPath $state)
                    # Stage and verify the whole bin directory.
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
            finally {
                # The compiler has exited (or was killed by Invoke-DevCommand),
                # so no archived build inputs need to remain between attempts.
                try { Clear-DevWatchHistory $state $root }
                catch { Write-Warning "Dev history cleanup deferred: $($_.Exception.Message)" }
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
