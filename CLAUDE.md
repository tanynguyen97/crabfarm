Read this repository's `AGENTS.md` before work. `AGENTS.md` is the canonical project policy; do not duplicate or contradict it here.

Publication stays local-only: never push, create remote branches, or open PRs/MRs without an explicit request in the current task. `merge`, `integrate`, `finish`, and `ship` mean local-only work (see **Project** in `AGENTS.md`).

For the nine-package workspace, follow **Workspace architecture** in `AGENTS.md` and **Crate architecture** in `docs/DESIGN.md`. Edit owning libraries under `crates/`, preserve root compatibility re-exports, and keep the UI on shared management rather than the node runtime. Package-aware checks and release preparation are documented in `docs/CONTRIBUTING.md` and `docs/RELEASING.md`; for local releases also follow the running-release rule in `AGENTS.md` (do not replace the local `release\` binaries while they are running).

For independent desktop UI instances/builds, follow **UI worktrees (Windows)** in `AGENTS.md`. It covers `scripts/ui-worktree.ps1`, per-worktree output and process ownership, Windows executable locks, the unit-only pre-commit gate, and explicit `CRABFARM_HOME` isolation. Command details are in `ui/README.md`; hook details are in `docs/CONTRIBUTING.md`.

Builds and test compilation must self-host through crabfarm as specified under **Build and test** in `AGENTS.md`; preserve the machine-local outer/inner wrapper configuration. Test execution stays local.
