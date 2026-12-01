#!/bin/sh
# Recheck the actual combined result, not each merge parent separately.
set -eu
ROOT=$(git rev-parse --show-toplevel)
BASE=${CRABFARM_VERIFY_BASE_REF:-main}
exec sh "$ROOT/scripts/test-affected.sh" --changed-from "$BASE" --verify "$@"
