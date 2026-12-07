"""NSIS helper regressions; never run setup or change a real installation."""
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
MAKENSIS = os.environ.get('CRABFARM_MAKENSIS')


@unittest.skipUnless(os.name == 'nt' and MAKENSIS, 'requires Windows and CRABFARM_MAKENSIS')
class InstallerHelperTests(unittest.TestCase):
    def compile(self, directory, name, body):
        source = directory / f'{name}.nsi'
        executable = directory / f'{name}.exe'
        source.write_text(f'''Unicode true
RequestExecutionLevel user
SilentInstall silent
OutFile "{executable}"
{body}
''')
        result = subprocess.run([MAKENSIS, '-V2', str(source)],
                                capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return executable

    def test_move_aside_succeeds_when_reboot_cleanup_cannot_be_scheduled(self):
        temporary = pathlib.Path(os.environ['LOCALAPPDATA']) / 'Temp/opencode'
        temporary.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix='nsis helper ', dir=temporary) as directory:
            directory = pathlib.Path(directory)
            holder = directory / 'holder.exe'
            shutil.copyfile(pathlib.Path(os.environ['SystemRoot']) / 'System32/cmd.exe', holder)
            source = (ROOT / 'installer/crabfarm.nsi').read_text()
            macro = source[source.index('!macro MOVE_ASIDE un'):
                           source.index('!insertmacro MOVE_ASIDE ""')]
            # A per-user installer may not be allowed to schedule reboot deletion.
            # Inject that error without writing a real PendingFileRenameOperations.
            self.assertIn('Delete /REBOOTOK "$R2"', macro)
            macro = macro.replace('Delete /REBOOTOK "$R2"', 'SetErrors')
            probe = self.compile(directory, 'probe', f'''!include LogicLib.nsh
{macro}
!insertmacro MOVE_ASIDE ""
Section
StrCpy $R0 "{holder}"
Call MoveAside
${{If}} ${{Errors}}
SetErrorLevel 3
${{EndIf}}
SectionEnd''')
            child = subprocess.Popen([str(holder), '/d', '/q', '/c', 'set /p waiting='],
                                     stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
            try:
                result = subprocess.run([str(probe)], timeout=15)
                self.assertEqual(result.returncode, 0, 'successful rename was reported as failure')
                self.assertIsNone(child.poll(), 'move-aside must not stop the process')
                self.assertFalse(holder.exists())
                self.assertTrue(holder.with_suffix('.exe.old').exists())
            finally:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=10)
                child.stdin.close()


if __name__ == '__main__':
    unittest.main()
