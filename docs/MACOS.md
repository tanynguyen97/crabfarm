# macOS nodes and Windows-target builds

A Mac can serve eligible Rust compilation jobs for Windows peers, submit native
macOS builds, or submit Windows-target builds. Mixed-OS delegation remains
experimental. Use matching Crabfarm revisions/protocols and Rust compiler release
and commit hashes on both machines; the executing peer must advertise the
requested target. The field trial used Rust 1.100.0. See the
[Mac worker trial](GETTING-STARTED.md#try-a-mac-as-a-worker-for-a-windows-build)
for joining a farm and verifying which peer actually compiled a job.

## Check setup without installing anything

Run `crabfarm doctor` on the Mac. In the companion's **Repositories** tab,
**Check machine** uses the same diagnostics; choose **Show details** in the **Diagnostics** card to see the
informational findings. `crabfarm doctor --dump` includes them in its report.

Doctor separates worker setup from optional Windows build tools:

- It compares the Mac node's advertised native compiler release/commit and
  Windows target with online Windows x64 peers. A target on another compiler
  installation does not count. Missing targets get a manual rustup command;
  restart the node after installing so its advertisement updates. When node or
  peer status is unavailable, compatibility remains unknown.
- It looks for executable `clang-cl`, `lld-link`, `llvm-rc` and `cargo-xwin` files
  on this process's PATH. Missing tools are informational, since workers do not
  need them; the finding shows manual installation commands and this guide.
  Native Mac builds do not require this optional Windows setup.

These checks do not launch the tools, install software, download the SDK or edit
shell profiles. They establish tool discovery and advertised compatibility, not
build acceptance. Terminal and desktop-app PATHs can differ. `--fix` does not
install cross-compilation tools; follow the explicit commands below when needed.

## Choose where the build runs

| Workflow | Tools needed on the Mac | Where linking and tests run |
| --- | --- | --- |
| Serve Windows-target Rust libraries for a Windows submitter | Matching native Rust toolchain with `x86_64-pc-windows-msvc` installed | On the Windows submitter |
| Submit a native macOS build | Native Rust toolchain and Xcode Command Line Tools | On the Mac |
| Check Windows-target pure Rust code | Native Rust toolchain with the Windows target and Clippy for linting | No final executable link; build scripts and proc macros still need host tools |
| Build a Windows executable or DLL from macOS | Windows target, LLVM, LLD and cargo-xwin with its MSVC CRT/Windows SDK | Link on the Mac; execute on Windows or through a separately installed compatible runner |

For the recommended workflow, use the Mac for checks and eligible dependency
compilation, and submit the final build, tests and installers on a Windows
machine or Windows CI. In the field-trial farm, `acer-nitro-5` is the Windows
submitter. A build started on the Mac keeps its final link there; choosing a
Windows worker does not move the complete Cargo build to Windows.

## Why the link step stays on the Mac

For this mixed-OS workflow, Crabfarm delegates eligible rustc library/codegen and
metadata work. Final executable/DLL linking, build-script execution and test
execution stay on the submitting machine. A binary or test build normally reports:

```text
crabfarm: local (binary/test output requires linking)
```

That is an intentional local decision. A Mac can produce Windows-target
`.rlib`/`.rmeta` files itself or receive them from an eligible peer without a
Windows linker. Producing an `.exe` or `.dll` also needs a linker that runs on
macOS and understands Windows MSVC output, plus the target CRT and SDK libraries.
Adding the rustup target alone does not provide these. An ordinary cross-target
build can therefore fail with:

```text
error: linker `link.exe` not found
note: the msvc targets depend on the msvc linker but `link.exe` was not found
```

Crabfarm's former [controlled executable linking](DESIGN.md#5-classifying-a-rustc-invocation-wrapper)
profile requires matching Windows hosts and a restricted build with recorded ordinary Rust dependencies.
It does not offload a Mac submitter's Windows link.

## Check Windows-target code without the Windows SDK

In the project directory, install the target for the selected toolchain:

```sh
rustup target add x86_64-pc-windows-msvc
rustup component add clippy
crabfarm cargo check --release --target x86_64-pc-windows-msvc
crabfarm cargo clippy --release --target x86_64-pc-windows-msvc
```

For pure Rust projects these commands need no Windows linker or SDK. A direct
`rustc --crate-type lib --target x86_64-pc-windows-msvc src/lib.rs` can likewise
produce a Rust library without a final executable link. Build scripts, proc
macros, native C/C++ dependencies and resource generation may still require host
or cross-compilation tools. Clippy's driver stays local; eligible dependency
compilation can use the farm. The release profile avoids the default incremental
workspace-compilation restriction when trying delegation.

## Link Windows MSVC output on Apple Silicon

Install Xcode Command Line Tools (`xcode-select --install`) if they are missing.
With Homebrew available, run:

```sh
rustup target add x86_64-pc-windows-msvc
brew install llvm lld
export PATH="$(brew --prefix llvm)/bin:$(brew --prefix lld)/bin:$PATH"
cargo install cargo-xwin --locked
```

With Homebrew LLVM 23, `lld-link` comes from the separate `lld` formula.
`brew install llvm` alone is insufficient. Using `brew --prefix` also avoids
hard-coding Apple Silicon or Intel Homebrew paths. The export above affects the
current shell; use that shell for the build. Check the tools before starting:

```sh
clang-cl --version
lld-link --version
llvm-rc /?
```

First test the local cross-compilation tools:

```sh
cargo xwin build --release --target x86_64-pc-windows-msvc
```

Then, with a configured farm and running node, use:

```sh
crabfarm cargo xwin build --release --target x86_64-pc-windows-msvc
```

Always pass `--target`: cargo-xwin does not automatically choose the Windows
triple. The explicit `crabfarm cargo` prefix supplies the compiler wrapper to
cargo-xwin's Cargo child. Automatic repository routing recognizes built-in
commands such as `build` and `check`; use this explicit prefix for `xwin`.
Eligible dependency jobs can use peers, while the final link remains local.
Inspect Activity for job destinations and counted fallback reasons; dependencies
with native inputs or proc macros may stay local under the normal safety rules.

The first cargo-xwin build downloads Microsoft's CRT and Windows SDK to
`~/Library/Caches/cargo-xwin` by default. The reported Mac run downloaded about
1.1 GB; size varies with SDK version and selected components. Subsequent builds
reuse the download. cargo-xwin's [upstream guide](https://github.com/rust-cross/cargo-xwin#readme)
links the Microsoft license terms and documents `XWIN_CACHE_DIR` and SDK options.

## Build and execution limits

- **Linking:** the farm does not accelerate or offload the Mac's final link.
  Final native linking is host-only; old `remote_linking` settings do not enable
  a current remote-link workflow.
- **Native dependencies:** build scripts execute on macOS. cargo-xwin configures
  `clang-cl` with xwin headers/libraries for compatible `cc` crate builds;
  Windows resources need `llvm-rc`. Projects that require Visual Studio,
  `signtool`, WiX or NSIS should run those steps on Windows.
- **Rust flags:** cargo-xwin removes `RUSTFLAGS` from its child environment and
  rewrites flags for the Windows target; preservation and merging vary by
  version. Use target-scoped Cargo configuration, prefer array-valued
  `target.x86_64-pc-windows-msvc.rustflags`, and inspect verbose compiler commands
  to confirm required flags. Do not depend on a global `RUSTFLAGS` reaching host
  build scripts or proc macros unchanged.
- **Tests:** `cargo xwin test --target x86_64-pc-windows-msvc` defaults to a Wine
  runner. cargo-xwin does not install Wine. Use a separately installed compatible
  Wine setup or run tests on Windows.
  `cargo xwin test --no-run --target x86_64-pc-windows-msvc` builds test executables
  without running them.
- **Cache separation:** Crabfarm's result key includes the target triple and
  compiler arguments (including profile/codegen flags). Windows-target and
  macOS-target results, and differing debug/release compilations, do not collide.
  Cache hits require the remaining compiler/input/environment checks as well.
- **Zig alternative:** for projects that can use the Windows GNU ABI, evaluate
  `brew install zig`, `cargo install cargo-zigbuild --locked`,
  `rustup target add x86_64-pc-windows-gnu`, then
  `cargo zigbuild --target x86_64-pc-windows-gnu`. This changes the target ABI and
  has its own native-dependency limits. Do not assume
  `cargo zigbuild --target x86_64-pc-windows-msvc` supplies Microsoft's CRT,
  headers and Windows SDK; use cargo-xwin for the MSVC recipe above.
