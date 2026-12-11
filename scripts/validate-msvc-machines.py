"""Bounded operator-driven physical Windows linking gate. See docs/MSVC-MACHINES.md.

Never creates/joins farms, starts/stops nodes, changes admission or persistent config.
Evidence contains only this public fixture, diagnostic text, paths, hashes and counters.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def validate_profiles(local, peer):
    for profile in (local, peer):
        require(profile.get("schema") == 1, "Unknown profile schema")
        require(profile.get("target") == "x86_64-pc-windows-msvc", "Wrong target")
        for key in ("fingerprint", "compiler_blake3", "linker_blake3"):
            value = profile.get(key, "")
            require(len(value) == 64 and all(c in "0123456789abcdef" for c in value),
                    f"Missing or malformed {key}")
        require(profile.get("native_search_args"), "Missing ordered SDK/MSVC search roots")
    for key in ("fingerprint", "compiler_blake3", "linker_blake3"):
        require(local[key] == peer[key], f"Independent installations differ: {key}")


def counters(text):
    import re
    match = re.search(r"jobs: (\d+) remote ok, (\d+) remote failed", text)
    require(match is not None, "Status has no job counters")
    require("compile cache: off" in text, "Disable cache in the isolated validation home")
    require("1 of 1 peers online" in text, "Require exactly one authenticated peer online")
    return tuple(map(int, match.groups()))


def check_delta(before, after, phase, mode):
    delta = tuple(b - a for a, b in zip(before, after))
    expected = {"build": 3, "test": 1, "fresh": 0, "rebuild": 3}
    if mode == "remote":
        require(delta == (expected[phase], 0), f"{phase}: remote counters {delta}")
    else:
        # The leaf and middle may delegate; the executable must fail admission and rerun locally.
        require(delta == (2, 1), f"Counted linking fallback missing: {delta}")
    return delta


def fixture(root):
    files = {
        "Cargo.toml": "[workspace]\n[package]\nname='link_fixture'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nmiddle={path='middle'}\n[profile.dev]\nincremental=false\ndebug=0\n[profile.test]\nincremental=false\ndebug=0\n",
        "middle/Cargo.toml": "[package]\nname='middle'\nversion='0.1.0'\nedition='2024'\n[dependencies]\nleaf={path='../leaf'}\n",
        "middle/src/lib.rs": "pub fn value() -> u32 { leaf::value() + 1 }\n",
        "leaf/Cargo.toml": "[package]\nname='leaf'\nversion='0.1.0'\nedition='2024'\n",
        "leaf/src/lib.rs": '#[link(name="kernel32")] unsafe extern "system" { fn GetCurrentProcessId() -> u32; }\npub fn value() -> u32 { assert_ne!(unsafe { GetCurrentProcessId() }, 0); 41 }\n',
        "src/main.rs": '#[deprecated(note="physical machine link warning")] fn old() {}\nfn main() { old(); assert_eq!(middle::value(), 42); println!("{}", file!()); }\n#[test] fn local_test() { assert_eq!(middle::value(), 42); assert_eq!(file!(), "src\\\\main.rs"); }\n',
    }
    for name, content in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content, encoding="utf-8")


def diagnostics(text):
    messages = []
    for line in text.splitlines():
        if not line.startswith("{"):
            continue
        value = json.loads(line)
        if value.get("reason") == "compiler-message":
            messages.append(value["message"])
    require(any("physical machine link warning" in m["message"] for m in messages),
            "Expected fixture warning missing")
    return messages


def artifacts(target):
    # Compare every executable and rustc dep-info output, not Cargo's binary .d files.
    files = sorted(p for p in (target / "debug").rglob("*")
                   if p.suffix in (".exe", ".d") and ".fingerprint" not in p.parts)
    require(any(p.suffix == ".exe" for p in files), "No executable returned")
    require(any(p.suffix == ".d" for p in files), "No dep-info returned")
    require(not any(target.rglob("*.pdb")), "Unexpected PDB companion")
    return {str(p.relative_to(target)): digest(p) for p in files}


def run_gate(args):
    require(sys.platform == "win32", "Use two physical Windows x64 machines")
    local = json.loads(args.identity.read_text(encoding="utf-8-sig"))
    peer = json.loads(args.peer_identity.read_text(encoding="utf-8-sig"))
    validate_profiles(local, peer)
    require(args.machine != args.peer_machine, "Distinct operator-attested physical asset IDs required")
    require(args.home.resolve() != args.root.resolve(), "Keep farm home separate from evidence")
    require(args.root.is_absolute() and args.home.is_absolute() and args.crabfarm.is_absolute(),
            "Use absolute evidence, home and executable paths")
    args.root.mkdir(parents=True, exist_ok=True)
    work = args.root / "fixture"
    for parent in (args.root, *args.root.parents):
        require(not (parent / ".git").exists(), "Evidence root must be outside a checkout")
    if args.mode == "baseline":
        require(not (args.home / "ipc.port").exists(), "Baseline home must have no node")
        config = (args.home / "config.toml").read_text(encoding="utf-8-sig")
        import tomllib
        settings = tomllib.loads(config)
        require(settings.get("remote_linking") is True and settings.get("cache") is False
                and settings.get("cache_worktrees") is False, "Baseline profile/cache settings missing")
        require(not work.exists(), "Baseline requires a new evidence root")
        fixture(work)
    require(work.is_dir(), "Run baseline first at the same absolute root")
    report = args.root / args.mode
    require(not report.exists(), "Phase evidence already exists; use a new root for a new run")
    report.mkdir()
    env = os.environ.copy()
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WORKSPACE_WRAPPER",
                "CARGO_BUILD_RUSTC_WRAPPER", "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER",
                "CRABFARM_BUILD_REPORT"):
        env.pop(key, None)
    # Only the fixture bypasses the installed inner cache. Repository checks still self-host.
    env.update(CRABFARM_HOME=str(args.home.resolve()), RUSTC_WRAPPER="",
               CRABFARM_INNER_WRAPPER="", CARGO_NET_OFFLINE="true",
               CARGO_INCREMENTAL="0", CARGO_TARGET_DIR=str((work / "target").resolve()),
               CARGO_ENCODED_RUSTFLAGS="\x1f".join((f'-Clinker={local["linker"]}',
                   "-Clink-arg=/Brepro", "-Clink-arg=/DEBUG:NONE")))
    index = 0

    def owned(command, label, seconds=300):
        nonlocal index
        index += 1
        process = subprocess.Popen(list(map(str, command)), cwd=work, env=env,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            out, err = process.communicate(timeout=seconds)
        except subprocess.TimeoutExpired:
            subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"],
                           capture_output=True, timeout=20, check=False)
            process.kill()
            process.communicate(timeout=20)
            raise RuntimeError(f"{label}: owned child exceeded {seconds} seconds") from None
        stdout, stderr = out.decode("utf-8"), err.decode("utf-8")
        (report / f"{index:02}-{label}.stdout").write_text(stdout, encoding="utf-8")
        (report / f"{index:02}-{label}.stderr").write_text(stderr, encoding="utf-8")
        require(process.returncode == 0, f"{label}: failed; inspect retained diagnostics")
        return stdout

    def status():
        return counters(owned([args.crabfarm, "status"], "status", 30))

    summary = {"schema": 1, "machine": args.machine, "peer_machine": args.peer_machine,
               "mode": args.mode, "profile": local, "peer_profile": peer,
               "rustc_vV": owned([local["compiler"], "-vV"], "rustc", 30),
               "crabfarm_sha256": digest(args.crabfarm), "phases": {}}
    reference = None
    if args.mode != "baseline":
        reference = json.loads((args.root / "baseline/summary.json").read_text())
        require(reference["profile"] == local, "Baseline identity changed")
        require(reference["crabfarm_sha256"] == summary["crabfarm_sha256"], "Binary changed since baseline")
    phases = ("build",) if args.mode == "fallback" else ("build", "test", "fresh", "rebuild")
    for phase in phases:
        target = work / "target"
        require(not target.exists() or phase in ("test", "fresh"), "Unexpected existing target; evidence is not clean")
        before = status() if args.mode != "baseline" else None
        command = [args.crabfarm, "cargo", "test" if phase in ("test", "fresh") else "build",
                   "--offline", "--color", "never", "--message-format=json", "-j", "1"]
        output = owned(command, phase)
        data = {"artifacts": artifacts(target), "diagnostics": diagnostics(output)}
        if phase in ("fresh", "rebuild"):
            earlier = summary["phases"]["test" if phase == "fresh" else "build"]
            require(data["artifacts"] == earlier["artifacts"], f"{phase}: local phase identity changed")
            require(data["diagnostics"] == earlier["diagnostics"], f"{phase}: phase diagnostics changed")
        if before is not None:
            data["counter_delta"] = check_delta(before, status(), phase, args.mode)
        if reference is not None:
            expected = reference["phases"][phase]
            require(data["artifacts"] == expected["artifacts"], f"{phase}: executable/dep-info hashes differ")
            require(data["diagnostics"] == expected["diagnostics"], f"{phase}: diagnostic structures differ")
        if phase in ("build", "rebuild"):
            output = owned([target / "debug/link_fixture.exe"], "returned-execution", 20)
            require(output.strip() == r"src\main.rs", "Returned source path mismatch")
        if phase in ("test", "fresh"):
            require("1 passed; 0 failed" in output, "Returned test harness did not pass locally")
        summary["phases"][phase] = data
        if phase in ("fresh", "rebuild") or args.mode == "fallback":
            target.rename(report / f"{phase}-target")
    summary["inputs_sha256"] = {str(p.relative_to(work)): digest(p) for p in sorted(work.rglob("*"))
                               if p.is_file() and "target" not in p.relative_to(work).parts}
    if reference is not None:
        require(summary["inputs_sha256"] == reference["inputs_sha256"], "Fixture inputs changed")
    (report / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"{args.mode}: passed; evidence: {report}. Physical-machine and TLS checklist still requires review.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("baseline", "remote", "fallback"))
    for name in ("root", "home", "identity", "peer-identity", "crabfarm"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--machine", required=True)
    parser.add_argument("--peer-machine", required=True)
    args = parser.parse_args()
    try:
        run_gate(args)
    except (RuntimeError, OSError, ValueError) as error:
        parser.exit(1, f"Validation failed: {error}\n")


if __name__ == "__main__":
    main()
