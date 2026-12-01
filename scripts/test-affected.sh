#!/bin/sh
set -eu
ROOT=$(git rev-parse --show-toplevel)
if command -v python3 >/dev/null 2>&1 && python3 --version >/dev/null 2>&1; then
    exec python3 -B "$ROOT/scripts/test_affected.py" "$@"
fi
if command -v python >/dev/null 2>&1 && python --version >/dev/null 2>&1; then
    exec python -B "$ROOT/scripts/test_affected.py" "$@"
fi
echo "Python 3 is required for affected checks; install it and retry." >&2
exit 1
