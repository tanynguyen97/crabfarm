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
