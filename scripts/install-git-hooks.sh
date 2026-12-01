#!/bin/sh
# Explicit, clone-local opt-in; linked worktrees inherit this configuration.
set -eu
ROOT=$(git rev-parse --show-toplevel)
CURRENT=$(git -C "$ROOT" config --get core.hooksPath || true)
if [ -n "$CURRENT" ] && [ "$CURRENT" != .githooks ]; then
    echo "Refusing to replace existing core.hooksPath: $CURRENT" >&2
    exit 1
fi
chmod +x "$ROOT/.githooks/pre-commit"
git -C "$ROOT" config --local core.hooksPath .githooks
echo "Git hooks now use tracked .githooks/ for this clone."
