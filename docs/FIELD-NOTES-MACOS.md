# Field notes: Windows to Apple Silicon macOS trial

This records the 2026-12-07 trial on the existing farm. It is evidence for the
specific builds below, not a claim that the complete mixed-OS workflow passed.
`DESIGN.md` remains the specification.

## Builds and machines

- Windows submitter: `acer-nitro-5`, `x86_64-pc-windows-msvc`.
- Existing Windows worker and farm owner: `legion-5-pro`; left on its stable build.
- New worker: `macbook-apple`, `aarch64-apple-darwin`, joined to the same farm.
- Windows trial binaries and the native Mac package: commit `d9442fc8ec4e811f2531ea492a9cc3aee9555e84`.
- Both trial packages reported version `1.1.0`, protocol 10. The version string
  alone did not distinguish these binaries from the stable installation.
- Rust on the Mac: `1.100.0`, commit `0ef1bc386059596dada8fb65b50425aab2ea637a`,
  with `aarch64-apple-darwin` and `x86_64-pc-windows-msvc` targets installed.

## Observed results

| Check | Result | Scope |
|---|---|---|
| Farm membership and discovery | Passed | Both Windows peers and the Mac were online together. |
| Directed Windows-to-Mac metadata compilation | Passed, 587 ms | The test explicitly selected the Mac, used the farm's mutual TLS authentication, compiled the fixed fixture for Windows, and verified the returned metadata size and content hash before accepting success. |
| Full remote library, Windows link/run and Cargo freshness | Incomplete | No successful full library result was obtained in this live trial. The Mac later went offline; direct retries timed out. |
| Trial Windows daemon stability under subsequent activity | Failed | The trial daemon logged `memory allocation of 1048576 bytes failed` while other local builds were active. The cause was not isolated. |
| Restore original Windows service process | Passed | The original stable daemon executable was restarted; the existing Windows worker reconnected. No autostart, service registration or persistent Cargo configuration was changed. |

An early full-library probe omitted the required reservation frame and was
rejected before execution. After adding reservation, retries could not connect
to the offline Mac. Neither attempt proves a library execution defect.

The directed test used the management machine-test client through authenticated
local IPC to the trial Windows daemon. This avoids counting a job executed by
the other Windows worker as evidence of Mac execution. A general increase in
`remote ok` alone is insufficient on a farm with multiple workers.

## CI evidence for the trial commit

[Run 47749531508](https://github.com/tanynguyen97/crabfarm/actions/runs/47749531508)
built native optimized CLI/daemon packages for Apple Silicon and Intel macOS.
Both downloaded archives matched their SHA-256 checksum lists.

The same run passed all three backend jobs, the Intel Mac Windows-target
executor test, and the native macOS companion job. The companion passed Clippy,
113 unit tests and a build alongside the CLI and daemon. The Windows dev-watch
automation and installer reinstall jobs failed separately, so the overall run
was red. These CI results precede integration with subsequent `main` changes.

## Follow-up acceptance

1. Keep the Mac online for the entire trial and confirm the same compiler commit
   and requested target are advertised on both sides.
2. Use compatible binaries from the same integrated revision; do not assume the
   old protocol-10 artifacts can join a later protocol version merely because
   both binaries print `1.1.0`.
3. Repeat the directed check, then verify a full remote library on the Mac,
   local Windows link/run, observable `file!()` paths, rewritten dep-info and a
   second Cargo build with no recompilation. Confirm the job destination.
4. Investigate/reproduce the Windows memory exhaustion with bounded build
   concurrency. Do not mark daemon stability as accepted from the metadata pass.
5. Reverse-direction full builds and interactive macOS desktop acceptance remain
   unverified by this live trial.
