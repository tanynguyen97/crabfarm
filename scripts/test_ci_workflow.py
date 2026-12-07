"""Ordering regressions for Windows CI prerequisites."""
import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]


class WindowsWorkflowTests(unittest.TestCase):
    def test_ui_installs_wrapper_before_cargo_probes(self):
        workflow = (ROOT / '.github/workflows/ci.yml').read_text()
        ui = workflow.split('  ui:\n', 1)[1].split('  installer:\n', 1)[0]
        self.assertLess(ui.index('uses: mozilla-actions/sccache-action@'),
                        ui.index('run: cargo fetch --locked'))


if __name__ == '__main__':
    unittest.main()
