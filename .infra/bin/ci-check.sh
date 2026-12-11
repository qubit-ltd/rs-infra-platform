#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)

# GitHub-hosted jobs have isolated workspaces, so they do not need a host
# lock. Keep the lock for local runs, where multiple checks may share a tree.
# flock supervises the common worker/bootstrap path and closes its lock FD in
# the child, so bootstrap cleanup and any descendants cannot retain the lock.
if [[ "${RUNNER_ENVIRONMENT:-}" != "github-hosted" && "${_RS_INFRA_CI_CHECK_LOCK_WRAPPED:-}" != "1" ]]; then
    # Keep the lock outside target/: CI cleanup removes build directories.
    # Leave the lock file in place so all waiters lock the same inode.
    command -v flock >/dev/null || {
        echo "error: flock is required to prevent concurrent local CI runs" >&2
        exit 1
    }
    lock_marker=$(mktemp "${TMPDIR:-/tmp}/ci-check-lock.XXXXXX") || {
        echo "error: could not create a temporary CI lock marker" >&2
        exit 1
    }
    lock_path="$project_root/.infra/ci-check.pid.lock"
    if flock -n -o "$lock_path" bash -c '
        printf started > "$1"
        shift
        export _RS_INFRA_CI_CHECK_LOCK_WRAPPED=1
        exec "$@"
    ' ci-check-lock "$lock_marker" "${BASH_SOURCE[0]}" "$@"
    then
        lock_status=0
    else
        lock_status=$?
    fi
    if [[ ! -s "$lock_marker" ]]; then
        rm -f "$lock_marker"
        if [[ "$lock_status" != 1 ]]; then
            exit 1
        fi
        echo "error: CI is already running for this crate: $project_root" >&2
        exit 1
    fi
    rm -f "$lock_marker"
    exit "$lock_status"
fi

# The wrapper marker authorizes only this re-entry; do not pass it to children.
unset _RS_INFRA_CI_CHECK_LOCK_WRAPPED

exec "$project_root/.infra/bootstrap.sh" .infra/bin/ci-check.sh "$@"
