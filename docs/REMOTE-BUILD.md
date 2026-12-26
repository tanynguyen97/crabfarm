# Retired Remote Build Cargo verification (historical)

> This document preserves the old bounded verification contract and links for
> technical recordkeeping. Whole-project Remote Build is retired in milestone
> 1. Existing routes refuse before Cargo starts; use `crabfarm route install`,
> `crabfarm route migrate`, then explicit `--yes` confirmation to move to
> wrapper routing. Do not use the commands below as current setup instructions.

Repository-scoped Remote Build routing remains opt-in and has two independent
controls: the route registration and an explicit `remote_workspaces` approval
listing the exact inputs that may be uploaded. A missing approval is not
replaced by local execution and is reported separately from an unsupported
command.

The dispatcher accepts the bounded verification commands used by CCM:

* `cargo check` and `cargo clippy`, including `-p/--package`, workspace and
  exclusion selection, `--all-targets`, `--lib`, feature flags, `--locked`, and
  `--profile`;
* `cargo test` with package/target/profile selection and bounded libtest
  filters; and
* `cargo nextest run`, including `--test` and `--cargo-profile`.

Arguments are parsed as a closed grammar and validated once before upload and
again by the authenticated coordinator. Unknown flags, arbitrary Cargo
subcommands, shell syntax, unbounded test options, and dangerous values are
rejected. Clippy trailing lint levels (for example `-- -D warnings`) are
preserved. The coordinator always adds offline/locked policy, a non-colour
bounded job setting, and its own target directory.

Nextest is never silently changed to `cargo test`. Coordinators must install
`cargo-nextest.exe` beside the Crabfarm coordinator executable; otherwise the
request fails with an actionable prerequisite error. The approved snapshot
must include the repository's `rust-toolchain.toml`, Cargo manifests/lockfile,
profile definitions, path dependencies, and (when used) `.config/nextest.toml`.
The snapshot limits and protected-path checks still apply.
