import copy
import importlib.util
from pathlib import Path
import unittest
import tempfile

SPEC = importlib.util.spec_from_file_location("validation", Path(__file__).with_name("validate-msvc-machines.py"))
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)


class PhysicalGateTests(unittest.TestCase):
    def profile(self):
        return dict(schema=1, target="x86_64-pc-windows-msvc", fingerprint="a" * 64,
                    compiler_blake3="b" * 64, linker_blake3="c" * 64,
                    native_search_args=["-Lnative=C:/SDK/um/x64"])

    def test_same_release_does_not_override_content_identity(self):
        for key in ("fingerprint", "compiler_blake3", "linker_blake3"):
            peer = self.profile()
            peer[key] = "d" * 64
            with self.assertRaisesRegex(RuntimeError, "installations differ"):
                gate.validate_profiles(self.profile(), peer)

    def test_missing_or_malformed_identity_is_refused(self):
        for key in ("fingerprint", "compiler_blake3", "linker_blake3", "native_search_args"):
            peer = self.profile()
            del peer[key]
            with self.assertRaises(RuntimeError):
                gate.validate_profiles(self.profile(), peer)

    def test_relocation_is_allowed_only_with_equal_content(self):
        peer = copy.deepcopy(self.profile())
        peer["native_search_args"] = ["-Lnative=D:/other/SDK/um/x64"]
        gate.validate_profiles(self.profile(), peer)

    def test_successful_local_build_cannot_pass_remote_gate(self):
        with self.assertRaises(RuntimeError):
            gate.check_delta((0, 0), (2, 0), "build", "remote")
        gate.check_delta((10, 2), (13, 2), "build", "remote")

    def test_fallback_must_be_counted_and_not_execute_link_remotely(self):
        for after in ((3, 0), (2, 0), (3, 1)):
            with self.assertRaises(RuntimeError):
                gate.check_delta((0, 0), after, "build", "fallback")
        gate.check_delta((0, 0), (2, 1), "build", "fallback")

    def test_freshness_and_clean_rebuild_are_distinct(self):
        gate.check_delta((4, 0), (4, 0), "fresh", "remote")
        with self.assertRaises(RuntimeError):
            gate.check_delta((4, 0), (4, 0), "rebuild", "remote")

    def test_online_peers_and_cache_disabled_are_required(self):
        text = "jobs: 3 remote ok, 0 remote failed\ncompile cache: off\n1 of 1 peers online"
        self.assertEqual(gate.counters(text), (3, 0))
        for broken in (text.replace("off", "1 hits"), text.replace("1 of 1", "0 of 1")):
            with self.assertRaises(RuntimeError):
                gate.counters(broken)

    def test_fixture_and_diagnostic_stream_include_local_harness_checks(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            gate.fixture(root)
            self.assertIn('GetCurrentProcessId', (root / 'leaf/src/lib.rs').read_text())
            self.assertIn('"src\\\\main.rs"', (root / 'src/main.rs').read_text())
        payload = '{"reason":"compiler-message","message":{"message":"physical machine link warning"}}\n'
        self.assertEqual(len(gate.diagnostics(payload + 'test result: ok. 1 passed; 0 failed\n')), 1)
        with self.assertRaises(RuntimeError):
            gate.diagnostics('{"reason":"build-finished"}\n')

    def test_artifact_hashes_detect_dep_info_changes_and_debug_companions(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'debug').mkdir()
            (root / 'debug/app.exe').write_bytes(b'executable')
            dep = root / 'debug/app.d'
            dep.write_text('app.exe: src/main.rs')
            first = gate.artifacts(root)
            dep.write_text('app.exe: worker/main.rs')
            self.assertNotEqual(first, gate.artifacts(root))
            (root / 'debug/app.pdb').write_bytes(b'companion')
            with self.assertRaisesRegex(RuntimeError, 'PDB'):
                gate.artifacts(root)


if __name__ == "__main__":
    unittest.main()
