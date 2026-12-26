# Historical physical Remote Build validation on the Legion

> Preserved as a technical record only. Milestone 1 no longer admits
> whole-project Remote Build or remote linking. This is not a current setup or
> release-validation procedure.

The Acer submits; the Legion coordinates. This procedure exercises Remote Build
over the private tailnet without touching the installed farm. It does not cover
the separate [MSVC executable-linking gate](MSVC-MACHINES.md).

## Connect and stage

1. Use the existing Windows OpenSSH login and independently verified host key.
   In the operator's local SSH config, set `Host legion-validation`, `HostName`
   to the Legion's tailnet FQDN, and `User` to the authorized Windows SSH account.
   Keep the account, tailnet name and credentials out of repository logs. Check
   that the hostname is the expected second physical machine:

   ```powershell
   ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=15 legion-validation hostname
   ```

2. Check Windows x64 MSVC, Rust 1.100.0, Clippy and the VS C++ tools/Windows SDK.
   Inventory installed toolchains with `rustup toolchain list`; query the
   installed binaries directly rather than invoking a rustup proxy that might
   install a missing toolchain. Set `RUSTUP_AUTO_INSTALL=0` in validation shells.
   Stop if prerequisites are missing; installation is a separate operator step.
3. Record the tested revision and self-host `cargo build --locked -p crabfarm
   --bin crabfarm` using the configured outer wrapper and inner cache. Stage
   the executable outside `release/`. Create fresh, uniquely named validation
   directories on each machine, with separate farm homes and evidence. Copy the
   staged executable to the Legion with SCP using the same verified host key;
   compare SHA-256 on both ends using `Get-FileHash`.
4. For scripted remote PowerShell, pass UTF-16LE Base64 to `powershell
   -NoProfile -OutputFormat Text -EncodedCommand` over SSH instead of nesting
   Windows shell quotes. Use bounded commands, set `$ErrorActionPreference =
   'Stop'`, and check `$LASTEXITCODE` after native commands. Base64 is quoting,
   not secrecy; never put tokens or join codes into captured commands or logs.

## Start a temporary coordinator

Use a fresh, process-only `CRABFARM_HOME` on each end. Do not copy existing
farm identities or change installed services, autostart, environment settings,
or firewall rules. Choose unused loopback ports; for example, 48242 on the
Legion and 48243 on the Acer. On the Legion, write `home/config.toml`:

```toml
node_name = "legion-validation"
listen = "127.0.0.1:48242"
mdns = false
auto_install = false
accept_remote_jobs = false
cache = false
remote_build = true
```

In the isolated Legion shell, run `crabfarm farm create --name
legion-validation`, then `crabfarm node` using the staged executable. Keep that
SSH session open and the node in the foreground; do not rely on a detached
Windows SSH child surviving logout. If automating, bound the node session to
30 minutes and record the spawned PID, start time and full executable path.

Open the forward from the Acer in a separate shell:

```powershell
ssh -N -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=15 `
    -o ExitOnForwardFailure=yes -L 127.0.0.1:48243:127.0.0.1:48242 legion-validation
```

Wait up to 45 seconds for the intended Legion listener and authenticated local
node status. A successful SSH port bind alone does not prove node readiness.
In another Legion shell using the same isolated home, run `crabfarm farm
invite --addr 127.0.0.1:48243`. Privately pass the fresh one-time code to
`crabfarm farm join <code> --name acer-validation` in the isolated Acer shell.
Do not print or retain the code in transcripts or shell history. The forward
carries normal mutually authenticated Crabfarm TLS; it does not replace it.

## Run the gate

Adapt the public fixtures in [`tests/remote_build.rs`](../tests/remote_build.rs)
to the two hosts. That test itself is loopback, not physical evidence. Use
`[[remote_workspaces]]` in the isolated client config with the absolute fixture
root, explicit `files`, `retain = true`, and only the required `external_files`.
Invoke the staged CLI from the fixture member as `crabfarm remote --peer
legion-validation <action>`. Bound each invocation and keep stdout, stderr,
exit code and build ID for the public fixture. For the zero-local-build check,
start the client suspended, assign it to a Windows Job Object before resuming,
and assert lifetime `TotalProcesses == 1` (the CLI only).

| Check | Acceptance |
| --- | --- |
| Native and external inputs | Refuse an undeclared sibling proc macro, then explicitly approve it. Build debug and release with `--symbols --runtime native.dll`. Run the returned EXE with its DLL; compare output and exit with direct Cargo and execution on the Legion. Inspect the PDB for the Acer source path. |
| Diagnostics | Compare direct and remote failing `test` and `clippy --json` exit codes and diagnostic text. Check a syntax error points to the Acer source file and line. |
| Status and cancellation | On a deliberately slow test, wait for live test output and read its build ID from the CLI log. Query `status`, issue `cancel`, and query `status` again through separate connections. Expect `Running`, then `Cancelled`, and nonzero exit on the original request. Separately recover `Finished(0)` for a successful build. |
| Registry | Only exercise downloads with explicit approval to reach crates.io. Hosting already permits downloads for approved client workspaces. Check refusal without client registry approval and without an approved lockfile, then check a locked download into the private coordinator cache and `Fresh itoa` on repeat. |
| Interrupted delivery | Hash a previously published EXE and PDB. Change the fixture so an uninterrupted build would produce a different executable and output. Use an isolated, test-only coordinator binary that flushes the first valid output with `send_flushed`, then returns through the normal connection close before sending the remaining output or `Exit`. Keep the client unchanged. Require the fault marker, a nonzero client exit with no local retry, and unchanged EXE/PDB hashes and behavior. Disable the fault, retry, and require both files to change and the replacement executable to run. Retain the test-only diff and remove it from production sources. A disconnect before any output, or after `Exit`, does not exercise this gate. |

For direct Cargo controls, copy only the approved fixture sources to the Legion.
Use a private Cargo home and target directory and direct pinned tools with the
matching MSVC setup. Do not change the repository's self-hosting settings.

## Clean up and record

Stop the temporary coordinator with `crabfarm node --stop` from a separate
shell pointing at its isolated home, then close the forward and node SSH
session. If IPC stop fails, verify the recorded PID, start time and canonical
executable path before stopping that exact process. Compare paths in native
Windows form, not an SCP path with forward slashes. Verify the process and
listener are gone; never stop by process name. Keep credential-bearing homes
separate from shareable evidence and remove them when no replay needs them.

### Recorded run: 2026-12-14

The Acer and Legion passed the checks above on application revision
`b0b839867abd5118ad55689de06bef1a3d548053`, using Windows x64 MSVC and Rust
1.100.0. The follow-up used the same unmodified Acer client and a test-only
Legion coordinator. The connection closed between output frames: the client
exited 1 with `coordinator disconnected; no local retry`, both published
SHA-256 hashes were unchanged, and the retry exited 0 and changed both files.
All measured CLI commands, including the three interruption/control commands,
had zero child processes. The temporary coordinator was stopped and the fault
hook was removed. This is fixture-level functional evidence, not performance,
mid-frame fault coverage, or interactive debugger stepping.
