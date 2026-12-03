"""Lightweight policy tests; never build or touch the real farm."""
import pathlib
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]


class DevWatchTests(unittest.TestCase):
    def test_snapshot_failure_preserves_latest(self):
        with tempfile.TemporaryDirectory() as directory:
            command = f"""
            $ErrorActionPreference = 'Stop'
            . '{ROOT / 'scripts/dev-watch.ps1'}'
            function Get-DevProcesses {{ return @() }}
            $state = '{directory}'
            $built = Join-Path $state 'built'
            $null = New-Item -ItemType Directory -Path $built
            foreach ($name in @('crabfarm.exe','crabfarmd.exe','cargo-crabfarm.exe','crabfarm-ui.exe')) {{
                Set-Content -LiteralPath (Join-Path $built $name) -Value $name
            }}
            $first = Publish-DevSnapshot $state 'first' $built
            $previous = Get-Content -LiteralPath (Join-Path $state 'latest.json') -Raw
            Remove-Item -LiteralPath (Join-Path $built 'crabfarm-ui.exe')
            $failed = $false
            try {{ Publish-DevSnapshot $state 'broken' $built }} catch {{ $failed = $true }}
            if (-not $failed) {{ throw 'incomplete snapshot accepted' }}
            if ((Get-Content -LiteralPath (Join-Path $state 'latest.json') -Raw) -ne $previous) {{ throw 'last good pointer lost' }}
            if (-not (Test-Path (Join-Path $first 'crabfarm-ui.exe'))) {{ throw 'last good binary lost' }}
            if (@(Get-ChildItem $state -Directory | Where-Object {{ $_.Name -like 'bin.*' }}).Count) {{ throw 'failed staging retained' }}
            """
            result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                    capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_only_latest_snapshot_is_retained(self):
        with tempfile.TemporaryDirectory() as directory:
            command = f"""
            $ErrorActionPreference = 'Stop'
            . '{ROOT / 'scripts/dev-watch.ps1'}'
            function Get-DevProcesses {{ return @() }}
            $state = '{directory}'
            $built = Join-Path $state 'built'
            $null = New-Item -ItemType Directory -Path $built
            foreach ($name in @('crabfarm.exe','crabfarmd.exe','cargo-crabfarm.exe','crabfarm-ui.exe')) {{
                Set-Content -LiteralPath (Join-Path $built $name) -Value $name
            }}
            $first = Publish-DevSnapshot $state ('a' * 40) $built
            $second = Publish-DevSnapshot $state ('b' * 40) $built
            if ($first -ne (Join-Path $state 'bin') -or $second -ne $first) {{ throw 'output is not flat bin directory' }}
            if (Test-Path (Join-Path $state 'snapshots')) {{ throw 'snapshot history accumulated' }}
            if ((Get-Content (Join-Path $state 'latest.json') -Raw | ConvertFrom-Json).directory -ne $second) {{ throw 'wrong latest snapshot' }}
            """
            result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                    capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_cleanup_preserves_live_snapshots_and_unrelated_files(self):
        with tempfile.TemporaryDirectory() as directory:
            command = f"""
            $ErrorActionPreference = 'Stop'
            . '{ROOT / 'scripts/dev-watch.ps1'}'
            function Get-DevProcesses {{ return @() }}
            $state = '{directory}'
            $built = Join-Path $state 'built'
            $null = New-Item -ItemType Directory -Path $built
            foreach ($name in @('crabfarm.exe','crabfarmd.exe','cargo-crabfarm.exe','crabfarm-ui.exe')) {{
                Set-Content -LiteralPath (Join-Path $built $name) -Value $name
            }}
            $first = Join-Path $state ('snapshots/' + ('a' * 40) + '-' + ('c' * 32))
            $null = New-Item -ItemType Directory -Force -Path $first
            Copy-Item "$built/*" $first
            function Get-DevProcesses {{ [pscustomobject]@{{ Path = (Join-Path $first 'crabfarm-ui.exe') }} }}
            $second = Publish-DevSnapshot $state ('b' * 40) $built
            if (-not (Test-Path -LiteralPath $first)) {{ throw 'live snapshot removed' }}
            $source = Join-Path $state ('sources/' + ('a' * 40))
            $null = New-Item -ItemType Directory -Force -Path $source
            Set-Content (Join-Path $source 'input') 'temporary source'
            Set-Content (Join-Path $state (('a' * 40) + '.tar')) 'archive'
            Set-Content (Join-Path $state (('b' * 40) + '.build.log')) 'latest diagnostics'
            Set-Content (Join-Path $state (('a' * 40) + '.build.log')) 'old diagnostics'
            Set-Content (Join-Path $state 'notes.txt') 'keep'
            $unrelated = Join-Path $state 'sources/notes'
            $null = New-Item -ItemType Directory -Force -Path $unrelated
            Clear-DevWatchHistory $state '{ROOT}'
            if (Test-Path -LiteralPath $source) {{ throw 'source history retained' }}
            if (@(Get-ChildItem $state -File | Where-Object {{ $_.Name -match '^[0-9a-f]{{40}}\\.(tar|build\\.log)$' }}).Count) {{ throw 'archive/log history retained' }}
            if ((Get-Content (Join-Path $state 'latest.build.log')) -ne 'latest diagnostics') {{ throw 'latest log lost' }}
            if (-not (Test-Path -LiteralPath $unrelated) -or -not (Test-Path (Join-Path $state 'notes.txt'))) {{ throw 'unrelated files removed' }}
            function Get-DevProcesses {{ return @() }}
            Clear-DevWatchHistory $state '{ROOT}'
            if (Test-Path -LiteralPath $first) {{ throw 'unused snapshot retained' }}
            if (-not (Test-Path -LiteralPath $second)) {{ throw 'latest snapshot removed' }}
            """
            result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                    capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_live_bin_defers_publication(self):
        with tempfile.TemporaryDirectory() as directory:
            command = f"""
            $ErrorActionPreference = 'Stop'
            . '{ROOT / 'scripts/dev-watch.ps1'}'
            function Get-DevProcesses {{ return @() }}
            $state = '{directory}'
            $built = Join-Path $state 'built'
            $null = New-Item -ItemType Directory -Path $built
            foreach ($name in @('crabfarm.exe','crabfarmd.exe','cargo-crabfarm.exe','crabfarm-ui.exe')) {{
                Set-Content (Join-Path $built $name) 'old'
            }}
            $bin = Publish-DevSnapshot $state ('a' * 40) $built
            $previous = Get-Content (Join-Path $state 'latest.json') -Raw
            function Get-DevProcesses {{ [pscustomobject]@{{ Path = (Join-Path $bin 'crabfarmd.exe') }} }}
            Set-Content (Join-Path $built 'crabfarm.exe') 'new'
            $failed = $false
            try {{ Publish-DevSnapshot $state ('b' * 40) $built }} catch {{ $failed = $true }}
            if (-not $failed) {{ throw 'live bin replaced' }}
            if ((Get-Content (Join-Path $bin 'crabfarm.exe')) -ne 'old') {{ throw 'live binary changed' }}
            if ((Get-Content (Join-Path $state 'latest.json') -Raw) -ne $previous) {{ throw 'pointer changed' }}
            function Get-DevProcesses {{ return @() }}
            $lock = [IO.File]::Open((Join-Path $state 'latest.json'), [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
            try {{
                $failed = $false
                try {{ Publish-DevSnapshot $state ('b' * 40) $built }} catch {{ $failed = $true }}
                if (-not $failed) {{ throw 'locked pointer accepted' }}
            }} finally {{ $lock.Dispose() }}
            if ((Get-Content (Join-Path $bin 'crabfarm.exe')) -ne 'old') {{ throw 'rollback lost old binary' }}
            if ((Get-Content (Join-Path $state 'latest.json') -Raw) -ne $previous) {{ throw 'rollback changed pointer' }}
            """
            result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                    capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_legacy_layout_migration(self):
        with tempfile.TemporaryDirectory() as directory:
            command = f"""
            $ErrorActionPreference = 'Stop'
            . '{ROOT / 'scripts/dev-watch.ps1'}'
            $state = '{directory}'
            $legacy = Join-Path $state ('snapshots/' + ('a' * 40) + '-' + ('c' * 32))
            $null = New-Item -ItemType Directory -Force -Path $legacy
            foreach ($name in @('crabfarm.exe','crabfarmd.exe','cargo-crabfarm.exe','crabfarm-ui.exe')) {{
                Set-Content (Join-Path $legacy $name) $name
            }}
            $record = Get-DevSnapshotRecord ('a' * 40) $legacy
            $record.builtUtc = '2026-12-03T01:00:00Z'
            $record | ConvertTo-Json | Set-Content (Join-Path $state 'latest.json')
            function Get-DevProcesses {{ [pscustomobject]@{{ Path = (Join-Path $legacy 'crabfarmd.exe') }} }}
            Convert-DevBinLayout $state
            $new = Get-Content (Join-Path $state 'latest.json') -Raw | ConvertFrom-Json
            if ($new.directory -ne (Join-Path $state 'bin') -or (Get-Content (Join-Path $state 'latest.json') -Raw) -notmatch '2026-12-03T01:00:00Z') {{ throw 'migration provenance changed' }}
            if (-not (Test-Path $legacy)) {{ throw 'live legacy snapshot removed' }}
            foreach ($name in @('crabfarm.exe','crabfarmd.exe','cargo-crabfarm.exe','crabfarm-ui.exe')) {{
                if ((Get-FileHash (Join-Path $legacy $name)).Hash -ne (Get-FileHash (Join-Path $new.directory $name)).Hash) {{ throw 'migration bytes changed' }}
            }}
            function Get-DevProcesses {{ return @() }}
            Clear-DevWatchHistory $state '{ROOT}'
            if (Test-Path (Join-Path $state 'snapshots')) {{ throw 'legacy directory retained' }}
            """
            result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                    capture_output=True, text=True, timeout=30)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_policy(self):
        script = ROOT / 'scripts/dev-watch.ps1'
        command = f"""
        $ErrorActionPreference = 'Stop'
        . '{script}'
        if (-not (Test-DevBuildDue 'abc' 'def' ([datetime]::MaxValue))) {{ throw 'new commit must build' }}
        if (Test-DevBuildDue 'abc' 'abc' ([datetime]::MaxValue)) {{ throw 'backoff must wait' }}
        if (-not (Test-DevBuildDue 'abc' 'abc' ([datetime]::MinValue))) {{ throw 'failed commit must retry' }}
        $args = Get-DevBuildArguments 'X:/isolated'
        if (($args -join ' ') -ne 'build --release --locked -p crabfarm -p crabfarm-ui --bins --jobs 2 --target-dir X:/isolated') {{ throw 'build selection/isolation changed' }}
        $record = Get-DevSnapshotRecord 'abc' 'X:/snapshot'
        if ($record.commit -ne 'abc' -or $record.directory -ne 'X:/snapshot') {{ throw 'wrong provenance' }}
        """
        result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_stop_policy(self):
        script = ROOT / 'scripts/dev-watch.ps1'
        command = f"""
        $ErrorActionPreference = 'Stop'
        . '{script}'
        $root = '{ROOT}'
        $key = Get-DevCheckoutKey $root
        if (-not (Test-DevProcessPath (Join-Path $root '.dev/build-watch/snapshots/x/crabfarm-ui.exe') $root)) {{ throw 'snapshot path rejected' }}
        if (-not (Test-DevProcessPath (Join-Path $root '.dev/build-watch/bin/crabfarm-ui.exe') $root)) {{ throw 'bin path rejected' }}
        if (Test-DevProcessPath (Join-Path $root '.dev/build-watch/bin-other/crabfarm-ui.exe') $root) {{ throw 'bin sibling accepted' }}
        $devTarget = "X:/cache/crabfarm-dev-watch/$key/release/crabfarm-ui.exe"
        if (-not (Test-DevProcessPath $devTarget $root)) {{ throw 'dev target path rejected' }}
        if (Test-DevProcessPath 'X:/cache/crabfarm-dev-watch/otherkey/release/crabfarm-ui.exe' $root) {{ throw 'foreign checkout target accepted' }}
        foreach ($stable in @(
            (Join-Path $root 'release/crabfarm-ui.exe'),
            'C:/Program Files/crabfarm/crabfarmd.exe',
            'C:/cache/crabfarm-selfhost/debug/crabfarm.exe',
            'C:/cache/crabfarm-selfhost/debug/deps/crabfarm-ui.exe')) {{
            if (Test-DevProcessPath $stable $root) {{ throw "stable path accepted: $stable" }}
        }}
        $state = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
        $null = New-Item -ItemType Directory -Path $state
        try {{
            if (Test-DevStopRequested $state) {{ throw 'stop unexpectedly requested' }}
            Set-Content -LiteralPath (Get-DevStopRequestPath $state) -Value 'stop'
            if (-not (Test-DevStopRequested $state)) {{ throw 'stop request not detected' }}
        }} finally {{ Remove-Item -LiteralPath $state -Recurse -Force }}
        """
        result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_executable_resolution(self):
        script = ROOT / 'scripts/dev-watch.ps1'
        command = f"""
        $ErrorActionPreference = 'Stop'
        . '{script}'
        $resolved = Resolve-DevExecutable 'cargo'
        if ($resolved -match ' ' -or -not [IO.File]::Exists($resolved)) {{ throw "cargo not resolved to one file: $resolved" }}
        $missing = $false
        try {{ Resolve-DevExecutable 'crabfarm-no-such-tool' }} catch {{ $missing = $true }}
        if (-not $missing) {{ throw 'missing executable accepted' }}
        """
        result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_child_execution(self):
        script = ROOT / 'scripts/dev-watch.ps1'
        command = f"""
        $ErrorActionPreference = 'Stop'
        . '{script}'
        $exe = (Get-Command pwsh).Source
        $result = Invoke-DevCommand $exe @('-NoProfile', '-Command', 'Write-Output hello') '{ROOT}'
        if ($result -ne 'hello') {{ throw 'capture failed' }}
        $failed = $false
        try {{ Invoke-DevCommand $exe @('-NoProfile', '-Command', 'exit 7') '{ROOT}' }} catch {{ $failed = $true }}
        if (-not $failed) {{ throw 'nonzero child exit accepted' }}
        $failed = $false
        try {{ Invoke-DevCommand $exe @('-NoProfile', '-Command', 'Start-Sleep 30') '{ROOT}' 1 }} catch {{ $failed = $true }}
        if (-not $failed) {{ throw 'timeout accepted' }}
        """
        result = subprocess.run(['pwsh', '-NoProfile', '-Command', command],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == '__main__':
    unittest.main()
