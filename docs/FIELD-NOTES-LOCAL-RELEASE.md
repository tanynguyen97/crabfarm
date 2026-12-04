# Field notes: promoting the local release install on Windows

This is a record of one real deployment, kept because copying the four release
binaries into `release\` does not install them or change what starts at sign-in.
It is not a specification: where this file and `DESIGN.md` disagree, `DESIGN.md`
is right and this file is stale. See
[RELEASING.md](RELEASING.md#local-release-builds-on-the-owner-windows-pc) for
building the binaries themselves.

On the owner PC the release destination is `O:\CodingRepos\crabfarm\release\`
in the `main` checkout. `/release/` is gitignored. Promotion is two explicit
commands from that directory:

```powershell
cd O:\CodingRepos\crabfarm\release
.\crabfarm.exe --version          # confirm the intended version first
.\crabfarm.exe path add           # this folder to the front of the user PATH
.\crabfarm.exe service install    # autostart -> this folder's crabfarmd.exe
.\crabfarm.exe service status     # expect: autostart: on, node: running
```

Open a new terminal afterwards and verify that the name and the install agree:

```powershell
(Get-Command crabfarm).Source     # expect O:\CodingRepos\crabfarm\release\crabfarm.exe
crabfarm --version                # expect the release version
crabfarm doctor
```

What the commands change:

- `path add` moves `O:\CodingRepos\crabfarm\release` to the front of the user
  `Path`. Existing terminals keep their old environment, so they still resolve
  the previous install until reopened.
- `service install` turns per-user autostart on and writes
  `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\crabfarm` as
  `"O:\CodingRepos\crabfarm\release\crabfarmd.exe"`. It starts the node if none
  is running; if a node from another install is running it may be restarted
  from the promoted one.
- Both change persistent per-user state. Run them deliberately; ordinary builds
  and copying the four executables must not do either (P2).
- The node keeps the configured data directory. On this PC that is
  `CRABFARM_HOME=O:\CodingCache\crabfarm`, so the farm identity, peers and
  counters carry over and the peer reconnects after the restart.
- Cargo's compiler wrapper is selected separately by the machine-local
  `.cargo\config.toml`; `path add` and `service install` do not update it.
  The wrapper and running daemon must speak the same protocol. The current
  owner-PC configuration below points both at `release\`.

The `release\` folder must contain all four executables together:
`crabfarm.exe`, `crabfarmd.exe`, `cargo-crabfarm.exe` and `crabfarm-ui.exe`.
Only the node autostarts; the UI is launched separately when wanted.

## Current owner-PC setup (verified 2026-12-04)

The wrapper and daemon both come from `O:\CodingRepos\crabfarm\release\`:

| Role | Executable or setting |
| --- | --- |
| Cargo outer wrapper | `O:\CodingRepos\crabfarm\release\crabfarm.exe` |
| Running daemon and per-user autostart | `O:\CodingRepos\crabfarm\release\crabfarmd.exe` |
| Local inner cache wrapper | `O:\CodingCache\kache\bin\kache.exe` |
| Farm data home | `O:\CodingCache\crabfarm` |
| Shared backend build output | `O:\CodingCache\cargo-target\crabfarm-selfhost` |

The gitignored `O:\CodingRepos\crabfarm\.cargo\config.toml` contains:

```toml
[build]
rustc-wrapper = "O:/CodingRepos/crabfarm/release/crabfarm.exe"
target-dir = "O:/CodingCache/cargo-target/crabfarm-selfhost"

[env]
CRABFARM_INNER_WRAPPER = "O:/CodingCache/kache/bin/kache.exe"
```

This is an excerpt; existing jobs, linker and other settings are retained.
The main checkout and its nested worktrees inherit this configuration unless
closer Cargo configuration or environment overrides it. Keep build output
separate from the release executables used for self-hosting, and never commit
the machine-local config.

Verify with the release CLI's `doctor` and `status`, then build an eligible crate
with plain `cargo build`. Use `doctor --dump --log-lines 0` with each CLI to
compare its protocol when diagnosing a mismatch. Existing terminals may still
resolve `crabfarm` to an old PATH entry; use the release executable's full path
until a new terminal picks up the promoted PATH.

## Session record: 2026-12-04 on `acer-nitro-5`

Cargo had been using
`O:\CodingCache\cargo-target\crabfarm-selfhost\debug\crabfarm.exe`, which
spoke protocol 8. The running release daemon and release CLI spoke protocol 7.
Both CLIs reported package version 1.0.3: the protocol bump followed that release,
so package version alone did not establish compatibility. The node log recorded
`this node speaks protocol 7, the wrapper speaks protocol 8`. The debug wrapper's
status failed and its doctor reported a held data directory with no answer,
while the matching release CLI reached the healthy daemon and online peer.

Changed only the machine-local Cargo `build.rustc-wrapper` to the release CLI.
The daemon was already running from `release\`, and its autostart entry already
pointed there. Preserved the inner kache wrapper, build output, farm home and
other configuration. No daemon restart was needed.

Verified a tiny dependency-free library with separate probe output using
`cargo build --offline --release --jobs 1`: it completed remotely on
`legion-5-pro`, and `remote ok` increased from 1 to 2. The release doctor then
reported zero problems and confirmed that plain Cargo uses this install.

These retained release binaries speak protocol 7; newer source builds may speak
protocol 8. Any later switch to protocol 8 must align the wrappers, management
clients and participating peer nodes as well.

## Session record: 2026-12-03 on `acer-nitro-5`

The machine was running `crabfarmd.exe` 1.0.2 from a
`.dev\build-watch\snapshots\...` output directory. User `PATH` resolved
`crabfarm` to the 1.0.0-rc.9 install under
`C:\Users\admib\AppData\Local\Programs\crabfarm`, and autostart pointed at that
install's `crabfarmd.exe`. The `release\` folder held 1.0.3.

Done in that session:

1. Stopped the old node with `.\crabfarm.exe node --stop` (clean shutdown, not a
   process kill).
2. Started `.\crabfarmd.exe` from `release\` with the existing
   `CRABFARM_HOME`, then confirmed `crabfarm status`: node `acer-nitro-5`,
   peer `legion-5-pro` online.
3. Launched `.\crabfarm-ui.exe` from `release\`. The UI does not implement
   `--help` or `--version`; those flags start a normal window, so do not probe
   it that way.
4. Ran `.\crabfarm.exe path add`; it reported that an earlier entry held another
   crabfarm.
5. Ran `.\crabfarm.exe service install`; autostart was rewritten to
   `"O:\CodingRepos\crabfarm\release\crabfarmd.exe"` and the node was restarted
   from `release\` (PID 11516 -> 23784).
6. Verified in a fresh environment: `crabfarm` resolved to
   `O:\CodingRepos\crabfarm\release\crabfarm.exe`, version 1.0.3;
   `service status` showed `autostart: on` and `node: running`; the peer was
   online again.

Not done: tagging, pushing, uninstalling the old installs, or changing
`CRABFARM_HOME`. The old build-watch snapshot and the rc.9 tree under
`AppData\Local\Programs\crabfarm` were left in place but are no longer on the
user PATH or referenced by autostart. If the rc.9 `uninstall.exe` is run, check
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\crabfarm` afterwards: an
uninstaller can remove the shared value, in which case re-run
`.\crabfarm.exe service install` from `release\`.
