import copy
import importlib.util
import json
import os
from pathlib import Path
import subprocess
from types import SimpleNamespace
import unittest
from unittest.mock import patch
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
        text = ("jobs: 3 remote ok, 0 remote failed, 0 local, 0 running remote\n"
                "compile cache: off\nfarm: 1 of 1 peers online, 1 free remote slots\n")
        self.assertEqual(gate.counters(text), (3, 0))
        for broken in (text.replace("off", "1 hits"), text.replace("1 of 1", "0 of 1"),
                       text.replace("1 of 1", "11 of 1"), text.replace("off", "offline")):
            with self.assertRaises(RuntimeError):
                gate.counters(broken)

    def test_gate_rejects_nested_home_or_root_before_writing_evidence(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            identity = base / "identity.json"
            identity.write_text(json.dumps(self.profile()))
            parent = base / "parent"
            child = parent / "child"
            child.mkdir(parents=True)
            for root, home in ((parent, child), (child, parent), (child, child)):
                args = SimpleNamespace(mode="remote", root=root, home=home,
                                       crabfarm=base / "crabfarm.exe", identity=identity,
                                       peer_identity=identity, machine="A", peer_machine="B")
                with patch.object(gate.sys, "platform", "win32"):
                    with self.assertRaisesRegex(RuntimeError, "overlap"):
                        gate.run_gate(args)
                self.assertFalse((root / "remote").exists())

    @unittest.skipUnless(os.name == "nt", "Windows directory junctions")
    def test_junction_and_case_alias_cannot_hide_overlap(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            home = base / "Farm Home"
            home.mkdir()
            alias = base / "junction"
            subprocess.run(["cmd.exe", "/d", "/c", "mklink", "/J", str(alias), str(home)],
                           check=True, capture_output=True, timeout=10)
            for root in (alias, alias / "new", base / "fArM hOmE" / "new"):
                with self.subTest(root=root), self.assertRaisesRegex(RuntimeError, "overlap"):
                    gate.disjoint_paths(root, home)
            with self.assertRaisesRegex(RuntimeError, "reparse point"):
                gate.check_evidence_tree(base)

    def test_fallback_evidence_with_only_counters_stays_pending_and_pins_toolchain(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory).resolve()
            root, home = base / "evidence", base / "home"
            home.mkdir()
            work = root / "fixture"
            gate.fixture(work)
            cargo = base / "cargo.exe"
            compiler = base / "rustc.exe"
            linker = base / "rust-lld.exe"
            probe = base / "msvc-profile.exe"
            cli = base / "crabfarm.exe"
            for path in (cargo, compiler, linker, probe, cli):
                path.touch()
            profile = dict(self.profile(), compiler=str(compiler), linker=str(linker))
            identity = base / "identity.json"
            identity.write_text(json.dumps(profile))
            args = SimpleNamespace(mode="fallback", root=root, home=home, crabfarm=cli,
                                   identity=identity, peer_identity=identity, profile_probe=probe,
                                   machine="A", peer_machine="B")
            warning = {"message": "physical machine link warning"}
            ref = {"schema": 2, "profile": profile, "peer_profile": profile, "machine": "A", "peer_machine": "B",
                   "crabfarm_sha256": gate.digest(cli), "cargo_sha256": gate.digest(cargo),
                   "profile_probe_sha256": gate.digest(probe), "rustc_vV": "rustc 1.100.0",
                   "phases": {"build": {"artifacts": {}, "diagnostics": [warning]}},
                   "inputs_sha256": {str(p.relative_to(work)): gate.digest(p)
                                     for p in work.rglob("*") if p.is_file()}}
            (root / "baseline").mkdir()
            (root / "baseline/summary.json").write_text(json.dumps(ref))
            statuses = iter(((0, 0), (2, 1)))
            launched = []

            def child(command, *, cwd, env, **_):
                launched.append((command, env))
                self.assertEqual(cwd, work)
                if command[0] == str(probe):
                    out = json.dumps(profile)
                elif command[0] == str(compiler):
                    out = "rustc 1.100.0"
                elif command[1:2] == ["status"]:
                    ok, failed = next(statuses)
                    out = (f"jobs: {ok} remote ok, {failed} remote failed, 0 local, 0 running remote\n"
                           "compile cache: off\nfarm: 1 of 1 peers online, 1 free remote slots\n")
                elif command[1:2] == ["cargo"]:
                    (work / "target").mkdir()
                    out = json.dumps({"reason": "compiler-message", "message": warning})
                else:
                    out = r"src\main.rs"
                return SimpleNamespace(communicate=lambda timeout: (out.encode(), b""), returncode=0)

            with (patch.object(gate.sys, "platform", "win32"),
                  patch.object(gate.subprocess, "Popen", side_effect=child),
                  patch.object(gate, "artifacts", return_value={}),
                  patch.dict(gate.os.environ, {"RUSTC": "wrong.exe", "RUSTUP_TOOLCHAIN": "wrong",
                                               "CRABFARM_REAL_CARGO": "other.exe",
                                               "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER": "other-wrapper.exe"})):
                gate.run_gate(args)
            summary = json.loads((root / "fallback/summary.json").read_text())
            self.assertEqual(summary["physical_gate"], "pending_operator_review")
            self.assertIn("executable linking disabled", " ".join(summary["required_operator_evidence"]))
            self.assertIn("authenticated", " ".join(summary["required_operator_evidence"]))
            self.assertEqual([cmd for cmd, _ in launched if cmd[0] == str(probe)],
                             [[str(probe), str(compiler)]] * 2)
            actual = next(env for cmd, env in launched if cmd[1:2] == ["cargo"])
            self.assertEqual(actual["RUSTC"], str(compiler))
            self.assertEqual(actual["CRABFARM_REAL_CARGO"], str(cargo))
            self.assertNotIn("RUSTUP_TOOLCHAIN", actual)
            self.assertNotIn("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", actual)
            self.assertEqual(Path(actual["CARGO_HOME"]), root / "fallback/cargo-home")

            args.mode = "remote"
            launched.clear()
            stale = dict(profile, compiler_blake3="d" * 64)
            with (patch.object(gate.sys, "platform", "win32"),
                  patch.object(gate.subprocess, "Popen", side_effect=child),
                  patch.dict(profile, stale)):
                with self.assertRaisesRegex(RuntimeError, "fresh production profile differs"):
                    gate.run_gate(args)
            self.assertEqual([cmd for cmd, _ in launched], [[str(probe), str(compiler)]])
            self.assertFalse((root / "remote/summary.json").exists())

            args.mode = "baseline"
            args.root = base / "new-evidence"
            (base / ".cargo").mkdir()
            (base / ".cargo/config.toml").write_text('[build]\nrustc = "wrong.exe"\n')
            with patch.object(gate.sys, "platform", "win32"):
                with self.assertRaisesRegex(RuntimeError, "ancestor Cargo configuration"):
                    gate.run_gate(args)
            self.assertFalse(args.root.exists())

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
