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
