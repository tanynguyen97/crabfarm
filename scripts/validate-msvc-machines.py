"""Bounded operator-driven physical Windows linking gate. See docs/MSVC-MACHINES.md.

Never creates/joins farms, starts/stops nodes, changes admission or persistent config.
Evidence contains only this public fixture, diagnostic text, paths, hashes and counters.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys


OPERATOR_EVIDENCE = (
    "Attest separate physical assets and map each fresh profile to its node ID and certificate "
    "fingerprint on the same authenticated validation farm, with matching public CA hashes.",
    "Correlate the remote build, test compile and clean rebuild with the expected authenticated "
    "worker's fixture activity, and confirm isolation and zero jobs for the fresh phase.",
    "Correlate the fallback link_fixture executable job with the same worker's refusal "
    "'executable linking disabled' and the submitter's successful local rerun.",
    "Sign the reviewed evidence manifests for both directions before declaring the physical gate passed.",
)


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
    lines = text.splitlines()
    require([line for line in lines if line.startswith("compile cache:")] == ["compile cache: off"],
            "Disable cache in the isolated validation home")
    farm = [line for line in lines if line.startswith("farm:")]
    require(len(farm) == 1 and re.fullmatch(r"farm: 1 of 1 peers online, \d+ free remote slots", farm[0]),
            "Require exactly one peer online")
    jobs = [line for line in lines if line.startswith("jobs:")]
    match = re.fullmatch(r"jobs: (\d+) remote ok, (\d+) remote failed, \d+ local, 0 running remote",
                         jobs[0]) if len(jobs) == 1 else None
    require(match is not None, "Status must report unambiguous counters and no running remote jobs")
    return tuple(map(int, match.groups()))


def check_delta(before, after, phase, mode):
    delta = tuple(b - a for a, b in zip(before, after))
    expected = {"build": 3, "test": 1, "fresh": 0, "rebuild": 3}
    if mode == "remote":
        require(delta == (expected[phase], 0), f"{phase}: remote counters {delta}")
    else:
        # Aggregate prerequisite only. Operator evidence identifies the refused job and reason.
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


def disjoint_paths(root, home):
    # Resolve the closest existing ancestor of a new root. Refuse ambiguous
    # missing components which Win32 could later alias when mkdir creates them.
    for path in (root, home):
        require(path.is_absolute() and all(not part.endswith((".", " ")) and ":" not in part
                                           for part in path.parts[1:]),
                "Use absolute evidence and home paths without ambiguous components")
    home = home.resolve(strict=True)
    require(home.is_dir(), "Farm home must already exist as a directory")
    prefix = root
    missing = []
    while True:
        try:
            prefix.lstat()
        except FileNotFoundError:
            require(prefix != prefix.parent, "Evidence volume is unavailable")
            missing.append(prefix.name)
            prefix = prefix.parent
        else:
            break
    prefix = prefix.resolve(strict=True)
    require(prefix.is_dir(), "Evidence root or its existing ancestor must be a directory")
    # File IDs also catch case, drive-letter and mount aliases that may retain
    # different spellings after resolve(). Check both directions for existing trees.
    require(not any(home.samefile(path) for path in (prefix, *prefix.parents)) and
            (missing or not any(prefix.samefile(path) for path in home.parents)),
            "Farm home and evidence trees overlap")
    return prefix.joinpath(*reversed(missing)), home


def check_evidence_tree(directory):
    for path in directory.iterdir():
        info = path.lstat()
        require(not stat.S_ISLNK(info.st_mode) and
                not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                f"Evidence contains a symbolic link or reparse point: {path}")
        if stat.S_ISDIR(info.st_mode):
            check_evidence_tree(path)


def run_gate(args):
    require(sys.platform == "win32", "Use two physical Windows x64 machines")
    root, home = disjoint_paths(args.root, args.home)
    require(args.crabfarm.is_absolute() and args.profile_probe.is_absolute(),
            "Use absolute CLI and profile probe paths")
    require(args.machine.strip() and args.peer_machine.strip() and
            args.machine.strip().casefold() != args.peer_machine.strip().casefold(),
            "Distinct physical asset labels required for the operator record")
    local = json.loads(args.identity.read_text(encoding="utf-8-sig"))
    peer = json.loads(args.peer_identity.read_text(encoding="utf-8-sig"))
    validate_profiles(local, peer)
    require(all(isinstance(local.get(key), str) and Path(local[key]).is_absolute()
                for key in ("compiler", "linker")), "Expected absolute compiler and linker in local profile")
    compiler = Path(local["compiler"]).resolve(strict=True)
    cargo = compiler.with_name("cargo.exe")
    require(cargo.is_file() and cargo.resolve(strict=True).parent == compiler.parent,
            "Use the real cargo.exe adjacent to the profiled rustc.exe")

    work = root / "fixture"
    for parent in (work, *work.parents):
        require(not (parent / ".git").exists(), "Evidence root must be outside a checkout")
        require(not any(os.path.lexists(parent / ".cargo" / name) for name in ("config", "config.toml")),
                "Fixture must not inherit ancestor Cargo configuration")
    root.mkdir(parents=True, exist_ok=True)
    if args.mode == "baseline":
        require(not any(root.iterdir()), "Baseline requires a new, empty evidence root")
        require(not (home / "ipc.port").exists(), "Baseline home must have no node")
        config = (home / "config.toml").read_text(encoding="utf-8-sig")
        import tomllib
        settings = tomllib.loads(config)
        require(settings.get("remote_linking") is True and settings.get("cache") is False
                and settings.get("cache_worktrees") is False, "Baseline profile/cache settings missing")
        fixture(work)
    else:
        check_evidence_tree(root)
    require(work.is_dir(), "Run baseline first at the same absolute root")
    report = root / args.mode
    require(not report.exists(), "Phase evidence already exists; use a new root for a new run")
    report.mkdir()
    cargo_home = report / "cargo-home"
    cargo_home.mkdir()
    env = {key: value for key, value in os.environ.items()
           if not key.upper().startswith(("CARGO_", "RUSTC", "RUSTUP_", "CRABFARM_"))
           and key.upper() not in ("RUSTFLAGS", "RUSTDOC", "RUSTDOCFLAGS")}
    require("RUSTC_BOOTSTRAP" not in os.environ, "Unset RUSTC_BOOTSTRAP before profiling")
    # Only the fixture bypasses the installed inner cache. Repository checks still self-host.
    env.update(CRABFARM_HOME=str(home), CRABFARM_REAL_CARGO=str(cargo),
               RUSTC=str(compiler), RUSTC_WRAPPER="", RUSTC_WORKSPACE_WRAPPER="",
               CRABFARM_INNER_WRAPPER="", CARGO_HOME=str(cargo_home), CARGO_NET_OFFLINE="true",
               CARGO_INCREMENTAL="0", CARGO_TARGET_DIR=str(work / "target"),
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

    def check_fresh_profile(label):
        fresh = json.loads(owned([args.profile_probe, compiler], label))
        require(fresh == local, f"{label}: fresh production profile differs from --identity")
        validate_profiles(fresh, peer)

    check_fresh_profile("profile-before")
    summary = {"schema": 2, "machine": args.machine, "peer_machine": args.peer_machine,
               "mode": args.mode, "profile": local, "peer_profile": peer,
               "automated_checks": "complete", "physical_gate": "pending_operator_review",
               "required_operator_evidence": OPERATOR_EVIDENCE,
               "rustc_vV": owned([compiler, "-vV"], "rustc", 30),
               "cargo_sha256": digest(cargo), "profile_probe_sha256": digest(args.profile_probe),
               "crabfarm_sha256": digest(args.crabfarm), "phases": {}}
    reference = None
    if args.mode != "baseline":
        reference = json.loads((root / "baseline/summary.json").read_text(encoding="utf-8"))
        require(reference.get("schema") == summary["schema"], "Run a new baseline with this harness")
        for key in ("profile", "peer_profile", "machine", "peer_machine", "rustc_vV",
                    "cargo_sha256", "profile_probe_sha256", "crabfarm_sha256"):
            require(reference.get(key) == summary[key], f"{key} changed since baseline")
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
    check_fresh_profile("profile-after")
    for path, key in ((cargo, "cargo_sha256"), (args.crabfarm, "crabfarm_sha256"),
                      (args.profile_probe, "profile_probe_sha256")):
        require(digest(path) == summary[key], f"{key} changed during the run")
    (report / "summary.json").write_text(json.dumps(summary, indent=2), encoding="utf-8")
    print(f"{args.mode}: automated checks complete. Evidence: {report}.")
    print("Physical gate PENDING. Signed operator evidence is required for both directions.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("baseline", "remote", "fallback"))
    for name in ("root", "home", "identity", "peer-identity", "crabfarm", "profile-probe"):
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
