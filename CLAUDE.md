Read this repository's `AGENTS.md` before work. `AGENTS.md` is the canonical project policy; do not duplicate or contradict it here.

For independent desktop UI instances/builds, follow **UI worktrees (Windows)** in `AGENTS.md`. It covers `scripts/ui-worktree.ps1`, per-worktree output and process ownership, Windows executable locks, the unit-only pre-commit gate, and explicit `CRABFARM_HOME` isolation. Command details are in `ui/README.md`; hook details are in `docs/CONTRIBUTING.md`.

Builds and test compilation must self-host through crabfarm as specified under **Build and test** in `AGENTS.md`; preserve the machine-local outer/inner wrapper configuration. Test execution stays local.
