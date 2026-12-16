# Releasing crabfarm

Every release needs the owner's yes. The script prepares and tags the commit, CI builds the packages and prepares a **draft** GitHub release, and publishing that draft is the owner's yes. This fork distributes GitHub release artifacts; it has no crates.io publishing workflow. Nothing publishes on its own.

## Versions

One synchronized version across all nine workspace packages and their internal dependency requirements, following SemVer. The root `[package].version` is the release version. The first release is **1.0.0** (owner, 2026-11-19).
- Prereleases look like `1.1.0-beta.1`. Their tags have a `-` and become GitHub prereleases.
- A stable `1.1.0` ranks above every `1.1.0-...`.
- The tag name must match `^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$`; `release.yml` refuses anything else, including a `workflow_dispatch` input.

## Cutting a release

From a clean checkout of `main` that matches `origin/main`:

```powershell
./scripts/release.ps1 -Version 1.0.0 -DryRun   # reports what would stop it; changes nothing
./scripts/release.ps1 -Version 1.0.0
```

Set the public commit identity in the environment first (`GIT_AUTHOR_*` and `GIT_COMMITTER_*`; the script never writes Git config and refuses anything but a GitHub noreply address).

The script:
1. refuses a dirty tree, a branch other than `main`, a `main` that differs from `origin/main`, an existing tag, a version that does not go up, an empty `## Unreleased` section in `CHANGELOG.md`, an `origin` that is not `https://github.com/tanynguyen97/crabfarm`, and an author or committer identity (`git var GIT_AUTHOR_IDENT`, `GIT_COMMITTER_IDENT`) that is not a GitHub noreply address;
2. sets all nine manifest versions and exact internal dependency requirements, then regenerates the root `Cargo.lock` offline using Cargo metadata (without upgrading registry dependencies);
3. moves the Unreleased notes into a `## X.Y.Z` section;
4. runs `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` (`-SkipTests` skips the last; CI runs it again), and restores the edited files if a check fails;
5. commits `Release X.Y.Z` and creates the annotated tag `vX.Y.Z`;
6. pushes with explicit refs: `git push origin HEAD:refs/heads/main`, then `git push origin refs/tags/vX.Y.Z`.

The first release is 1.0.0, the version already in `Cargo.toml`, or a prerelease of it (`1.0.0-rc.1`, see the dry run below).

## Dry run before the first real release

Run the whole pipeline once with a release candidate tag, so the first public release is not also the first run of `release.yml`:

1. Add a line to `## Unreleased` in `CHANGELOG.md` if it is empty, then `./scripts/release.ps1 -Version 1.0.0-rc.1`. The tag has a `-`, so CI builds all six packages and creates a **draft prerelease** only; nothing is published.
2. Check the draft: six archives, `SHA256SUMS.txt`, the notes, and `gh attestation verify <archive> --repo tanynguyen97/crabfarm`. Unpack one and run `crabfarm --version` and `cargo-crabfarm crabfarm --version`.
3. Delete the draft (GitHub, Releases) and the tag (`git push origin :refs/tags/v1.0.0-rc.1`, then `git tag -d v1.0.0-rc.1`; the owner's yes, since it removes a remote ref). The `Release 1.0.0-rc.1` commit stays on `main`.
4. Put the fixes the candidate showed into `## Unreleased` and cut `1.0.0` as usual.

## What CI does ([`release.yml`](../.github/workflows/release.yml))

On the tag push:
- It checks that the tagged commit is on `main` (`git merge-base --is-ancestor`) and that the tag matches the `Cargo.toml` version.
- Before any build, it waits up to 30 minutes for the latest `ci.yml` push run on
  `main` for the exact resolved tag SHA. Failed, cancelled, or skipped CI blocks
  the release. If CI has not finished by the deadline, rerun the release workflow
  once CI succeeds. Main-push CI runs are retained rather than cancelled by a
  newer push.
- By default it builds, tests and packages natively on GitHub-hosted runners:

  | Target | Runner | Archive |
  |---|---|---|
  | `x86_64-pc-windows-msvc` | `windows-latest` | `.zip` |
  | `aarch64-pc-windows-msvc` | `windows-11-arm` | `.zip` |
  | `x86_64-unknown-linux-gnu` | `ubuntu-24.04` | `.tar.gz` |
  | `aarch64-unknown-linux-gnu` | `ubuntu-24.04-arm` | `.tar.gz` |
  | `x86_64-apple-darwin` | `macos-15-intel` | `.tar.gz` |
  | `aarch64-apple-darwin` | `macos-15` | `.tar.gz` |

  Each archive is named `crabfarm-<version>-<target>` and holds `crabfarm`,
  `crabfarmd`, `cargo-crabfarm`, `crabfarm-ui`, `LICENSE` and `README.md` (the four
  Windows executables have an `.exe` suffix). CI explicitly builds and unit-tests
  the non-default UI member on all six native runners. Linux runners install the
  X11/Wayland, keyboard and font development dependencies first. Windows releases
  also run the UI executable subsystem integration test. Keep all four
  executables together. Release checkouts include version tags so the UI can
  identify stable builds; prereleases still report `dev`.
- On macOS and Linux, `install.sh` installs all four executables from the archive
  into the selected bin directory, including the UI. Older archives without the
  UI remain installable. The macOS companion ships as a standalone executable in
  the tarball, not an `.app` bundle. Linux needs a graphical X11/Wayland session,
  the corresponding runtime libraries and fonts; folder picking uses the XDG
  desktop portal.
- The `installer` job (`windows-latest`) builds `crabfarm-<version>-setup.exe` with `scripts/package.ps1` (NSIS 3.13, fetched and hash-checked by `scripts/fetch-nsis.ps1`), runs the full lifecycle (`scripts/test-installer.ps1`: silent install, reinstall over a running node, uninstall with the node running, an upgrade while another process holds `crabfarm.exe` open, uninstall with and without `/DELETEDATA`, and the user PATH value and type identical before and after) and uploads the setup and `scripts/install.sh`. Both are attested and listed in `SHA256SUMS.txt`. The same lifecycle runs on every pull request (`ci.yml`, job `windows installer lifecycle`); it refuses to run anywhere but a GitHub-hosted runner (`GITHUB_ACTIONS=true` and `RUNNER_ENVIRONMENT=github-hosted`) and when crabfarm is already installed there.
- It attaches signed build provenance to every archive (GitHub artifact attestations, `actions/attest-build-provenance`; the `id-token` and `attestations` permissions exist only in that job). Verify a download with `gh attestation verify <archive> --repo tanynguyen97/crabfarm`.
- It writes one `SHA256SUMS.txt` over all archives and creates a **draft** release with the changelog section as notes.
- Before the draft is created the tag is resolved again and compared with the verified commit; a tag that moved in between stops the release.
- Rerunning it (Actions, release, Run workflow, with the tag) refreshes draft assets, title and notes and never touches a published release.

`macos-15-intel` is the last Intel Mac runner label GitHub offers on the free tier. When it is retired, build `x86_64-apple-darwin` on `macos-latest` after `rustup target add x86_64-apple-darwin`.

Runner labels were checked on 2026-12-09 against GitHub's "GitHub-hosted runners" reference (docs.github.com, Standard runners, free on public repositories). Recheck them before each release; the check date is also in a comment in `release.yml`.

For a runner or workflow failure, fix the workflow through review on `main`, then
run `release.yml` from `main` with the existing tag as its `tag` input. The jobs
still check out and package the verified tagged commit; the workflow changes do
not require moving the release tag. macOS ARM builds use the explicit `macos-15`
image to avoid relying on the moving `macos-latest` image during runner outages.
If native ARM runners still cannot acquire jobs, dispatch with
`macos_arm_cross_compile=true`: only the macOS ARM job uses `macos-15-intel`,
installs the ARM Rust target, and cross-compiles all four executables and their
test harnesses. Those ARM tests are compiled with `--no-run`; they are not executed
on Intel. The separate Intel macOS job still executes its tests. Symmetrically,
`macos_intel_cross_compile=true` builds `x86_64-apple-darwin` on `macos-15`
(ARM): that job installs the Intel Rust target and cross-compiles all four
executables and their test harnesses with `--no-run`; they are not executed on
ARM, while the ARM job still executes its tests. Either recovery mode is
disclosed in the draft release notes, does not claim native runtime validation
for the cross-built architecture, and is off by default.
Routine macOS CI is exactly one job - the `macos-15-intel` (Intel, 4 vCPU)
leg of the `test` matrix, which also runs the macOS-host mixed-compiler
compile. Since November 2026 GitHub's standard arm64 macOS pool (`macos-26`,
`macos-15`, `macos-latest`) cancels queued jobs it cannot acquire within
15 minutes ("The job was not acquired by Runner of type hosted even after
multiple attempts"), while the Intel pool remains usable; routine CI uses
the Intel label. Release builds stay pinned to `macos-15`/`macos-15-intel`;
the UI still runs on the Windows and Linux CI jobs and is built and tested
on macOS by every release build.
Normal release builds still build and test both macOS architectures natively
(ARM on `macos-15`, Intel on `macos-15-intel`); use the cross-compile
recovery above only when a pool cannot acquire jobs.

The owner reviews the draft and publishes it.

Release preparation uses offline dependency resolution to preserve locked registry
versions. Run `cargo fetch --locked` before cutting a release if this checkout has
not cached all lockfile dependencies yet. Failure restores the exact pre-release
contents of every edited manifest, the lockfile and changelog.

## Local release builds on the owner Windows PC

For a local version-bump release, use this order:

1. On `main`, synchronize all nine manifest versions and exact internal dependency
   requirements with `Get-ReleaseManifestPlan` from `scripts/release-versions.ps1`,
   regenerate `Cargo.lock` offline, and move the Unreleased changelog notes into
   the new version section. Do not run the full `scripts/release.ps1` for a
   local-only rebuild: it also tags and pushes.
2. Preview `scripts/verify.sh --dry-run`, then run `scripts/verify.sh` against the
   appropriate base. Resolve failures before preparing the final binaries.
3. Commit the reviewed release changes on `main` as `Release X.Y.Z`, then confirm
   the checkout is clean. A requested local release includes this local commit;
   if commit authorization is unclear, ask before building the final binaries.
   Tagging, pushing and publishing require separate authorization. For a stable
   UI build, create the matching `vX.Y.Z` tag only when authorized.
4. Build all four optimized executables from that clean release commit using the
   isolated output directory below, preserving the configured compiler wrappers.
   Pre-commit verification builds are checks, not the final release artifacts.
5. Confirm no destination executable is running, copy all four binaries together,
   compare source/destination hashes, and check the copied CLI's version. If a
   release input changes after the commit, verify and commit it before rebuilding
   the final artifacts; do not distribute an uncommitted rebuild as the release.

The current local release destination is **`O:\CodingRepos\crabfarm\release\`**
in the `main` checkout. `/release/` is gitignored. Keep these four executables
side by side: `crabfarm.exe`, `crabfarmd.exe`, `cargo-crabfarm.exe` and
`crabfarm-ui.exe`. This replaces the previous local release destinations under
`O:\CodingCache\cargo-target`; those paths in older field notes are historical,
not the destination for future release binaries. Debug builds and the configured
self-host compiler wrapper retain their separate machine-local paths.

Build in the worktree-isolated external Cargo target directory, preserving the
existing Crabfarm outer wrapper and inner cache wrapper, then refresh the four
executables in the destination above. Keep the external build cache for subsequent
builds; do not move it into the repository again. For the main checkout on this PC:

```powershell
./scripts/ui-worktree.ps1 Status # Must be stopped before building.
$target = 'O:/CodingCache/cargo-target/crabfarm-ui-worktrees/b406ac9600ac2f06'
cargo build --release --locked -p crabfarm -p crabfarm-ui --bins --jobs 8 --target-dir $target
$destination = 'O:/CodingRepos/crabfarm/release'
New-Item -ItemType Directory -Force -Path $destination | Out-Null
foreach ($name in 'crabfarm.exe', 'crabfarmd.exe', 'cargo-crabfarm.exe', 'crabfarm-ui.exe') {
    Copy-Item -LiteralPath (Join-Path "$target/release" $name) -Destination $destination -Force
}
```

Run Cargo with a bounded timeout. The lifecycle helper normally allows 30 minutes;
the first cold GUI release build exceeded that limit on this 16 GB PC. A one-off
60-minute limit and `--jobs 8` can be used without changing persistent settings.
The iced/tiny-skia UI does not compile HLSL shaders or require `fxc.exe`.
Do not overwrite running executables: arrange for the destination binaries to be
closed first, and never stop another worktree's UI or node automatically.

A successful `--release` build is optimized, not necessarily a stable release.
The UI reports `stable` only from a clean checkout tagged exactly `v<version>`
with no prerelease suffix; untagged `main` builds still report `dev`. Building or
copying these files does not install, publish, change autostart, or update the
configured compiler wrapper.

## Local test package

`./scripts/package.ps1 -Version 1.0.0-rc.1` compiles and runs `makensis` only (it needs `-MakeNsis <makensis.exe>` or the environment variable `CRABFARM_MAKENSIS`; without either it fetches the pinned NSIS into the git-ignored `artifacts/tools` cache); it installs nothing and changes no PATH, registry or autostart. `-Version` names the packages and the version the installer shows; `Cargo.toml` is untouched and the binaries keep reporting its version. Output: `artifacts/installer/` (git-ignored): the setup, the zip and `SHA256SUMS.txt`. Installing it is the tester's decision on the tester's machine.

## Distribution and website

Only `ci.yml` and `release.yml` are maintained as GitHub Actions workflows.
There is no crates.io publishing or GitHub Pages deployment workflow. The
`website/` sources remain in the repository; publishing them is a separate
owner decision. Release notes link to the tagged getting-started guide in GitHub,
so they do not depend on a deployed site or registry package.

The manifests retain synchronized package names and exact internal dependency
requirements. Any future crates.io publication needs separate authorization,
name/ownership checks and dependency-ordered verification for all eight backend
packages; the UI remains unpublished. `scripts/publish_plan.py` remains available
as a recovery-planning utility, but does not publish anything itself.

## What protects a download

- **The checksum protects integrity, not authenticity.** It comes from the same release as the archive.
- **The binaries are not code-signed.** Windows SmartScreen and macOS Gatekeeper may warn on the first run of a downloaded copy. Building from source avoids downloading an unsigned executable. Signing is a separate owner decision.
