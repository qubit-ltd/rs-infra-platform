#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)
project_root=${RS_INFRA_PROJECT_ROOT:-$project_root}
[[ $# -ge 1 ]] || { echo "usage: bootstrap.sh <upstream-script> [ARGS...]" >&2; exit 2; }
entrypoint=$1
shift
case "$entrypoint" in
    .infra/bin/*.sh) ;;
    *) echo "error: unsupported infrastructure entrypoint '$entrypoint'" >&2; exit 2 ;;
esac

if [[ -n "${RS_INFRA_CACHE_DIR:-}" ]]; then
    cache_home=$RS_INFRA_CACHE_DIR
elif [[ "${RUNNER_OS:-}" == "Windows" && -n "${RUNNER_TEMP:-}" ]]; then
    cache_home="$RUNNER_TEMP/qubit"
else
    cache_home=${XDG_CACHE_HOME:-${HOME:?HOME is not set}/.cache}/qubit
fi
cache_root="$cache_home/rs-infra"
mkdir -p "$cache_root/sources" "$cache_root/tools" "$cache_root/locks" "$cache_root/build/manager"
manager_repo=${RS_INFRA_TOOLS_REPOSITORY:-https://github.com/qubit-ltd/rs-infra-tools.git}

github_repository_path() {
    local source="$1" path
    case "$source" in
        https://github.com/*) path=${source#https://github.com/} ;;
        git@github.com:*) path=${source#git@github.com:} ;;
        ssh://git@github.com/*) path=${source#ssh://git@github.com/} ;;
        *) return 1 ;;
    esac
    path=${path%.git}
    [[ "$path" == */* && "${path#*/}" != */* && "$path" != /* ]] || return 1
    printf '%s\n' "$path"
}

same_github_repository() {
    local expected_path actual_path
    expected_path=$(github_repository_path "$1") || return 1
    actual_path=$(github_repository_path "$2") || return 1
    [[ "$expected_path" == "$actual_path" ]]
}

same_github_repository "$manager_repo" https://github.com/qubit-ltd/rs-infra-tools.git || {
    echo "error: RS_INFRA_TOOLS_REPOSITORY must identify qubit-ltd/rs-infra-tools using HTTPS or SSH" >&2
    exit 2
}

bootstrap_update=false
if [[ "$entrypoint" == ".infra/bin/bootstrap-update.sh" ]]; then
    bootstrap_update=true
fi

if [[ "$bootstrap_update" == false && ( -n "${RS_INFRA_SHARED_ROOT:-}" || -n "${RS_INFRA_TOOLS_BIN:-}" ) ]]; then
    [[ -n "${RS_INFRA_SHARED_ROOT:-}" ]] || { echo "error: RS_INFRA_SHARED_ROOT is required when RS_INFRA_TOOLS_BIN is set" >&2; exit 2; }
    [[ -d "$RS_INFRA_SHARED_ROOT" && -r "$RS_INFRA_SHARED_ROOT" && -x "$RS_INFRA_SHARED_ROOT" ]] || { echo "error: RS_INFRA_SHARED_ROOT must be an accessible directory: $RS_INFRA_SHARED_ROOT" >&2; exit 2; }
    [[ -n "${RS_INFRA_TOOLS_BIN:-}" && -f "$RS_INFRA_TOOLS_BIN" && -x "$RS_INFRA_TOOLS_BIN" ]] || { echo "error: RS_INFRA_TOOLS_BIN must be an executable file: ${RS_INFRA_TOOLS_BIN-<unset>}" >&2; exit 2; }
fi

manager_bin=
if [[ "$bootstrap_update" == false && -n "${RS_INFRA_SHARED_ROOT:-}" && -x "${RS_INFRA_TOOLS_BIN:-}" ]]; then
    shared_root=$RS_INFRA_SHARED_ROOT
    manager_bin=$RS_INFRA_TOOLS_BIN
else
    infra_retry() {
        local description="$1" attempt=1 max_attempts="${RS_INFRA_NETWORK_MAX_ATTEMPTS:-6}" delay="${RS_INFRA_NETWORK_RETRY_DELAY_SECONDS:-2}" status=0
        shift
        [[ "$max_attempts" =~ ^[0-9]+$ ]] && (( max_attempts > 0 )) || { echo "error: invalid retry count" >&2; return 2; }
        [[ "$delay" =~ ^[0-9]+$ ]] || { echo "error: invalid retry delay" >&2; return 2; }
        while (( attempt <= max_attempts )); do
            if "$@"; then return 0; else status=$?; fi
            if (( attempt == max_attempts )); then echo "error: $description failed after $attempt attempt(s)" >&2; return "$status"; fi
            echo "warning: $description failed (attempt $attempt/$max_attempts); retrying in ${delay}s" >&2
            sleep "$delay"
            delay=$((delay * 2)); attempt=$((attempt + 1))
        done
    }
    manager_revision=$(infra_retry "resolve rs-infra-tools main revision" git ls-remote "$manager_repo" refs/heads/main | awk 'NR == 1 { print $1 }')
    [[ "$manager_revision" =~ ^[0-9a-f]{40}$ ]] || {
        echo "error: unable to resolve rs-infra-tools main revision" >&2; exit 1;
    }
    shared_root="$cache_root/sources/rs-infra-tools/$manager_revision"
    lock="$cache_root/locks/manager-$manager_revision.lock"
    lock_timeout_seconds=${RS_INFRA_BOOTSTRAP_LOCK_TIMEOUT_SECONDS-600}
    [[ "$lock_timeout_seconds" =~ ^[0-9]+$ ]] || {
        echo "error: invalid bootstrap lock timeout '$lock_timeout_seconds' (expected 1-86400 seconds); lock: $lock" >&2
        exit 2
    }
    while [[ ${#lock_timeout_seconds} -gt 1 && ${lock_timeout_seconds:0:1} == 0 ]]; do
        lock_timeout_seconds=${lock_timeout_seconds:1}
    done
    (( ${#lock_timeout_seconds} <= 5 )) || {
        echo "error: invalid bootstrap lock timeout '$lock_timeout_seconds' (expected 1-86400 seconds); lock: $lock" >&2
        exit 2
    }
    lock_timeout_seconds=$((10#$lock_timeout_seconds))
    (( lock_timeout_seconds >= 1 && lock_timeout_seconds <= 86400 )) || {
        echo "error: invalid bootstrap lock timeout '$lock_timeout_seconds' (expected 1-86400 seconds); lock: $lock" >&2
        exit 2
    }
    handle_lock_signal() {
        local signal_name=$1 exit_status=$2
        trap - EXIT
        trap '' TERM INT HUP
        echo "error: bootstrap received $signal_name; preserving manager lock at $lock. Confirm this bootstrap and its cache-writing child processes have stopped before removing the lock directory and retrying." >&2
        exit "$exit_status"
    }
    lock_started_at=$SECONDS
    while true; do
        if lock_error=$(mkdir "$lock" 2>&1); then
            cleanup_lock() { rm -rf -- "$lock"; }
            trap cleanup_lock EXIT
            trap 'handle_lock_signal TERM 143' TERM
            trap 'handle_lock_signal INT 130' INT
            trap 'handle_lock_signal HUP 129' HUP
            if ! printf '%s\n' "$$" > "$lock/pid"; then
                echo "error: unable to write bootstrap lock owner; lock: $lock" >&2
                exit 1
            fi
            break
        fi
        if [[ -e "$lock" || -L "$lock" ]] && [[ ! -d "$lock" ]]; then
            echo "error: bootstrap lock path exists and is not a directory; lock: $lock" >&2
            exit 1
        fi
        if (( SECONDS - lock_started_at >= lock_timeout_seconds )); then
            if [[ -f "$lock/pid" && ! -L "$lock/pid" ]]; then
                lock_owner=$(cat "$lock/pid" 2>/dev/null || true)
                lock_owner=${lock_owner:-<empty>}
            else
                lock_owner='<unavailable: pid is not a regular file>'
            fi
            echo "error: timed out waiting for bootstrap lock; lock: $lock; owner: $lock_owner. Before removing this lock and retrying, confirm that the original bootstrap and its cache-writing child processes have stopped." >&2
            [[ -z "$lock_error" ]] || echo "last mkdir error: $lock_error" >&2
            exit 1
        fi
        sleep 1
    done

    if [[ ! -e "$shared_root" ]]; then
        mkdir -p "$(dirname "$shared_root")"
        git init "$shared_root" >/dev/null
        git -C "$shared_root" remote add origin "$manager_repo"
    elif [[ ! -d "$shared_root/.git" ]]; then
        echo "error: cached rs-infra-tools source is not a Git repository at $shared_root" >&2
        exit 1
    fi
    cached_source=$(git -C "$shared_root" remote get-url origin 2>/dev/null) || {
        echo "error: cannot read cached rs-infra-tools origin at $shared_root" >&2
        exit 1
    }
    same_github_repository "$cached_source" "$manager_repo" || {
        echo "error: cached rs-infra-tools origin mismatch: expected $manager_repo, got $cached_source" >&2
        exit 1
    }
    cached_status=$(git -C "$shared_root" status --porcelain --untracked-files=all 2>/dev/null) || {
        echo "error: cannot inspect cached rs-infra-tools checkout at $shared_root" >&2
        exit 1
    }
    [[ -z "$cached_status" ]] || {
        echo "error: cached rs-infra-tools checkout is dirty at $shared_root:" >&2
        printf '%s\n' "$cached_status" >&2
        exit 1
    }
    if ! git -C "$shared_root" cat-file -e "$manager_revision^{commit}" 2>/dev/null; then
        infra_retry "fetch rs-infra-tools revision" git -C "$shared_root" fetch --force --depth 1 origin "$manager_revision"
    fi
    git -C "$shared_root" checkout --force --detach "$manager_revision" >/dev/null
    [[ "$(git -C "$shared_root" rev-parse HEAD)" == "$manager_revision" ]] || {
        echo "error: cached rs-infra-tools checkout does not match $manager_revision" >&2; exit 1;
    }
    if [[ "$bootstrap_update" == false ]]; then
        manager_bin="$cache_root/tools/rs-infra-tools/$manager_revision/$(rustc -vV | awk '/^host:/ { print $2 }')/$(rustc --version | tr ' /' '__')/bin/rs-infra-tools"
    fi
    if [[ "$bootstrap_update" == false && ! -x "$manager_bin" ]]; then
        mkdir -p "$(dirname "$manager_bin")"
        manager_target_dir=${CARGO_TARGET_DIR:-"$cache_root/build/manager/$manager_revision/$(rustc -vV | awk '/^host:/ { print $2 }')/$(rustc --version | tr ' /' '__')"}
        infra_retry "fetch rs-infra-tools dependencies" env CARGO_TARGET_DIR="$manager_target_dir" cargo fetch --locked --manifest-path "$shared_root/Cargo.toml"
        env CARGO_TARGET_DIR="$manager_target_dir" cargo build --release --locked --offline --manifest-path "$shared_root/Cargo.toml" \
            --package qubit-infra-tools --bin rs-infra-tools
        mkdir -p "$(dirname "$manager_bin")"
        cp "$manager_target_dir/release/rs-infra-tools" "$manager_bin.tmp"
        mv "$manager_bin.tmp" "$manager_bin"
    fi
    cleanup_lock
    trap - EXIT TERM INT HUP
fi

export RS_INFRA_PROJECT_ROOT="$project_root"
export RS_INFRA_SHARED_ROOT="$shared_root"
export RS_INFRA_TOOLS_BIN="$manager_bin"
export RS_INFRA_CACHE_DIR="$cache_home"

prepare_dependencies() {
    local helper="$shared_root/.infra/lib/prepare-local-path-dependencies.sh"
    if [[ -x "$helper" ]]; then
        "$helper"
    fi
}

run_latest() {
    local tool="$1"
    shift
    "$manager_bin" latest --project "$project_root" --tool "$tool" -- "$@"
}

coverage_check_project_files=false
coverage_args=()
if [[ "$entrypoint" == ".infra/bin/coverage.sh" ]]; then
    for arg in "$@"; do
        if [[ "$arg" == --check-project-files ]]; then
            coverage_check_project_files=true
        else
            coverage_args+=("$arg")
        fi
    done
fi

coverage_hook="$project_root/.infra/project-coverage-check.local.sh"
coverage_report="$project_root/coverage.json"
coverage_lock="$project_root/target/infra/coverage-run.lock"
coverage_lock_owned=false
coverage_transaction_published=false
coverage_lock_requested=false
coverage_backup_dir=
coverage_backup=
coverage_preserve_lock=false
coverage_cleanup_needed=false
coverage_child_owned=false
coverage_child_published=false
coverage_child_backup_dir=
coverage_child_backup=
coverage_parent_owner=
coverage_transaction_dir=
coverage_transaction_id=
coverage_child_lock=
coverage_acquiring=false
coverage_pending_signal=
coverage_pending_status=0
if [[ "$coverage_check_project_files" == true ]]; then
    [[ -x "$coverage_hook" ]] || {
        echo "error: --check-project-files requires executable project hook $coverage_hook" >&2
        exit 2
    }
fi
if [[ "$entrypoint" == ".infra/bin/coverage.sh" ]]; then
    coverage_lock_requested=true
elif [[ "$entrypoint" == ".infra/bin/ci-check.sh" && -x "$coverage_hook" ]]; then
    coverage_lock_requested=true
    coverage_cleanup_needed=true
fi

coverage_finish_report_backup() {
    local backup_path=$1 lock_path=$2
    [[ -f "$backup_path" || -L "$backup_path" ]] || return 0
    if [[ ! -e "$coverage_report" && ! -L "$coverage_report" ]]; then
        mv -- "$backup_path" "$coverage_report" || {
            echo "error: unable to restore prior coverage report; backup: $backup_path; lock: $lock_path" >&2
            return 1
        }
    else
        rm -f -- "$backup_path" || {
            echo "error: unable to remove prior coverage report backup; backup: $backup_path; lock: $lock_path" >&2
            return 1
        }
    fi
}

coverage_transaction_finish() {
    local task_status=$? cleanup_status=0 rollback_failed=false rollback_transaction
    trap - EXIT TERM INT HUP
    if [[ "$coverage_lock_owned" == true && "$coverage_transaction_published" != true ]]; then
        if [[ -n "$coverage_transaction_dir" && -d "$coverage_transaction_dir" ]]; then
            if [[ -d "$coverage_transaction_dir/parent-pid" ]]; then
                rmdir "$coverage_transaction_dir/parent-pid" 2>/dev/null || rollback_failed=true
            else
                rm -f -- "$coverage_transaction_dir/parent-pid" || rollback_failed=true
            fi
            if [[ "$rollback_failed" == false ]] && ! rmdir "$coverage_transaction_dir"; then
                echo "error: unable to remove unpublished coverage transaction; residual path: $coverage_transaction_dir" >&2
                rollback_failed=true
            elif [[ -d "$coverage_transaction_dir" ]]; then
                echo "error: unable to remove unpublished coverage transaction; residual path: $coverage_transaction_dir" >&2
            fi
        fi
        if [[ -d "$coverage_lock" ]]; then
            if [[ "$coverage_lock_owned" == true ]]; then
                if [[ -d "$coverage_lock/pid" ]]; then
                    rmdir "$coverage_lock/pid" 2>/dev/null || rollback_failed=true
                else
                    rm -f -- "$coverage_lock/pid" || rollback_failed=true
                fi
                if [[ "$rollback_failed" == false ]] && ! rmdir "$coverage_lock"; then
                    echo "error: unable to release unpublished coverage lock; residual path: $coverage_lock" >&2
                    rollback_failed=true
                elif [[ -d "$coverage_lock" ]]; then
                    echo "error: unable to release unpublished coverage lock; residual path: $coverage_lock" >&2
                fi
            else
                echo "error: unable to release unpublished coverage lock; ownership changed, residual path: $coverage_lock" >&2
                rollback_failed=true
            fi
        fi
        if [[ "$rollback_failed" == true && "$task_status" == 0 ]]; then
            task_status=1
        fi
        exit "$task_status"
    fi
    if [[ "$coverage_child_owned" == true && "$coverage_child_published" != true ]]; then
        if [[ -d "$coverage_child_lock" && -d "$coverage_transaction_dir" &&
            -f "$coverage_transaction_dir/parent-pid" &&
            "$(cat "$coverage_transaction_dir/parent-pid" 2>/dev/null || true)" == "$coverage_parent_owner" ]]; then
            if [[ -d "$coverage_child_lock/pid" ]]; then
                rmdir "$coverage_child_lock/pid" 2>/dev/null || rollback_failed=true
            else
                rm -f -- "$coverage_child_lock/pid" || rollback_failed=true
            fi
            if [[ "$rollback_failed" == false ]]; then
                rmdir "$coverage_child_lock" || rollback_failed=true
            fi
        fi
        if [[ "$rollback_failed" == true && "$task_status" == 0 ]]; then task_status=1; fi
        exit "$task_status"
    fi
    if [[ "$coverage_lock_owned" == true ]]; then
        if [[ -z "$coverage_transaction_dir" || ! -d "$coverage_transaction_dir" ]] ||
            ! mkdir "$coverage_transaction_dir/child-run.lock" 2>/dev/null; then
            echo "error: unable to close nested coverage admission; preserving coverage lock at $coverage_lock, child slot at ${coverage_transaction_dir:-$coverage_lock}/child-run.lock, and report backup at ${coverage_backup:-<none>}" >&2
            exit 1
        fi
        printf '%s\n' "$$" > "$coverage_transaction_dir/child-run.lock/pid" || {
            echo "error: unable to record coverage admission lock owner; preserving coverage lock at $coverage_lock and child slot at $coverage_transaction_dir/child-run.lock" >&2
            exit 1
        }
    fi
    if [[ "$coverage_cleanup_needed" == true ]]; then
        set +e
        ( exit "$task_status" )
        cleanup_build_artifacts
        cleanup_status=$?
        set -e
        if (( task_status == 0 && cleanup_status != 0 )); then
            task_status=$cleanup_status
        fi
    fi
    if [[ "$coverage_child_owned" == true && "$coverage_child_published" == true ]]; then
        if ! coverage_finish_report_backup "$coverage_child_backup" "$coverage_child_lock"; then
            task_status=1
            coverage_preserve_lock=true
        fi
        if [[ -n "$coverage_child_backup_dir" && -d "$coverage_child_backup_dir" && "$coverage_preserve_lock" == false ]]; then
            rmdir "$coverage_child_backup_dir" || { task_status=1; coverage_preserve_lock=true; }
        fi
        if [[ "$coverage_preserve_lock" == false ]]; then
            rm -f -- "$coverage_child_lock/pid" "$coverage_child_lock/backup-path" || {
                task_status=1
                coverage_preserve_lock=true
            }
        fi
        if [[ "$coverage_preserve_lock" == false ]]; then
            rmdir "$coverage_child_lock" || {
                echo "error: unable to release nested coverage lock; lock: $coverage_child_lock" >&2
                task_status=1
            }
        fi
    fi
    if [[ "$coverage_lock_owned" == true ]]; then
        if ! coverage_finish_report_backup "$coverage_backup" "$coverage_lock"; then
            task_status=1
            coverage_preserve_lock=true
        fi
        if [[ -n "$coverage_backup_dir" && -d "$coverage_backup_dir" && "$coverage_preserve_lock" == false ]]; then
            rmdir "$coverage_backup_dir" || {
                echo "error: unable to remove coverage backup directory; backup: $coverage_backup_dir; lock: $coverage_lock" >&2
                task_status=1
                coverage_preserve_lock=true
            }
        fi
        if [[ -d "$coverage_lock" && "$coverage_preserve_lock" == false ]]; then
            rm -rf -- "$coverage_lock" || {
                echo "error: unable to release coverage lock; lock: $coverage_lock" >&2
                task_status=1
            }
        fi
        if [[ "$coverage_preserve_lock" == true && "$task_status" == 0 ]]; then
            task_status=1
        fi
    fi
    exit "$task_status"
}

coverage_transaction_signal() {
    local signal_name=$1 exit_status=$2
    if [[ "$coverage_acquiring" == true ]]; then
        if [[ -z "$coverage_pending_signal" ]]; then
            coverage_pending_signal=$signal_name
            coverage_pending_status=$exit_status
        fi
        return 0
    fi
    if [[ "$coverage_child_owned" == true && "$coverage_child_published" != true ]]; then
        echo "error: bootstrap received $signal_name before publishing nested coverage lock; rolling back owned child slot at $coverage_child_lock." >&2
        exit "$exit_status"
    fi
    # An allocated backup directory is registered before a pending signal is
    # consumed. If the report has not moved, remove only that exact empty dir.
    if [[ -n "$coverage_child_backup_dir" && -d "$coverage_child_backup_dir" &&
        ( -e "$coverage_report" || -L "$coverage_report" ) &&
        ! -e "$coverage_child_backup_dir/coverage.json.before" &&
        ! -L "$coverage_child_backup_dir/coverage.json.before" ]]; then
        if ! rmdir "$coverage_child_backup_dir"; then
            echo "error: unable to remove empty nested coverage backup directory; residual path: $coverage_child_backup_dir" >&2
        else
            if [[ -f "$coverage_child_lock/backup-path" ]] &&
                [[ "$(cat "$coverage_child_lock/backup-path" 2>/dev/null || true)" == "$coverage_child_backup" ]]; then
                rm -f -- "$coverage_child_lock/backup-path"
            fi
            coverage_child_backup_dir=
        fi
    fi
    if [[ -n "$coverage_backup_dir" && -d "$coverage_backup_dir" &&
        ( -e "$coverage_report" || -L "$coverage_report" ) &&
        ! -e "$coverage_backup_dir/coverage.json.before" &&
        ! -L "$coverage_backup_dir/coverage.json.before" ]]; then
        if ! rmdir "$coverage_backup_dir"; then
            echo "error: unable to remove empty coverage backup directory; residual path: $coverage_backup_dir" >&2
        else
            if [[ -f "$coverage_lock/backup-path" ]] &&
                [[ "$(cat "$coverage_lock/backup-path" 2>/dev/null || true)" == "$coverage_backup" ]]; then
                rm -f -- "$coverage_lock/backup-path"
            fi
            coverage_backup_dir=
        fi
    fi
    trap - TERM INT HUP
    trap '' TERM INT HUP
    if [[ "$coverage_child_owned" == true ]]; then
        trap - EXIT
        echo "error: bootstrap received $signal_name; preserving nested coverage lock at $coverage_child_lock, parent lock at $coverage_lock, child report backup at ${coverage_child_backup:-<none>}, and parent report backup marker at $coverage_lock/backup-path. Confirm this bootstrap and its report-writing child processes have stopped before recovering the marked backups and removing the lock directory." >&2
    elif [[ "$coverage_lock_owned" == true && "$coverage_transaction_published" != true ]]; then
        echo "error: bootstrap received $signal_name before publishing coverage transaction; rolling back owned parent lock at $coverage_lock and transaction at ${coverage_transaction_dir:-<none>}." >&2
    else
        trap - EXIT
        echo "error: bootstrap received $signal_name; preserving coverage lock at $coverage_lock, child slot at ${coverage_transaction_dir:-$coverage_lock}/child-run.lock, and report backup at ${coverage_backup:-<none>}. Confirm this bootstrap and its report-writing child processes have stopped before recovering the marked backup and removing the lock directory." >&2
    fi
    exit "$exit_status"
}

coverage_mkdir_atomic() {
    ( trap '' TERM INT HUP; exec mkdir "$1" )
}

coverage_finish_pending_signal() {
    if [[ -n "$coverage_pending_signal" ]]; then
        local signal_name=$coverage_pending_signal exit_status=$coverage_pending_status
        coverage_pending_signal=
        coverage_transaction_signal "$signal_name" "$exit_status"
    fi
}

# mktemp creates the directory before it prints the path. Keep the signal
# handler in this shell, and defer it until both the path and status are known.
coverage_allocate_directory() {
    local template=$1 output_name=$2 allocation_output allocation_status
    coverage_acquiring=true
    if allocation_output=$( ( trap '' TERM INT HUP; exec mktemp -d "$template" ) ); then
        allocation_status=0
    else
        allocation_status=$?
    fi
    printf -v "$output_name" '%s' "$allocation_output"
    coverage_acquiring=false
    coverage_finish_pending_signal
    return "$allocation_status"
}

coverage_acquire_directory() {
    local path=$1 owner_kind=$2 mkdir_status
    coverage_acquiring=true
    if coverage_mkdir_atomic "$path"; then
        mkdir_status=0
    else
        mkdir_status=$?
    fi
    if (( mkdir_status == 0 )); then
        case "$owner_kind" in
            parent) coverage_lock_owned=true ;;
            child) coverage_child_owned=true ;;
        esac
    fi
    coverage_acquiring=false
    coverage_finish_pending_signal
    return "$mkdir_status"
}

if [[ "$coverage_lock_requested" == true ]]; then
    inherited_owner=${RS_INFRA_COVERAGE_LOCK_OWNER_PID:-}
    inherited_transaction_id=${RS_INFRA_COVERAGE_TRANSACTION_ID:-}
    if [[ -n "$inherited_owner" && "$inherited_transaction_id" =~ ^transaction\.[A-Za-z0-9]+$ &&
        -d "$coverage_lock" && -f "$coverage_lock/pid" ]] &&
        [[ "$(cat "$coverage_lock/pid" 2>/dev/null || true)" == "$inherited_owner" ]]; then
        if [[ "$entrypoint" == ".infra/bin/coverage.sh" ]]; then
            coverage_parent_owner=$inherited_owner
            coverage_transaction_id=$inherited_transaction_id
            coverage_transaction_dir="$coverage_lock/$coverage_transaction_id"
            coverage_child_lock="$coverage_transaction_dir/child-run.lock"
            if [[ ! -d "$coverage_transaction_dir" || ! -f "$coverage_transaction_dir/parent-pid" ]] ||
                [[ "$(cat "$coverage_transaction_dir/parent-pid" 2>/dev/null || true)" != "$coverage_parent_owner" ]]; then
                echo "error: nested coverage parent transaction is no longer active; lock: $coverage_lock; transaction: $coverage_transaction_dir" >&2
                exit 1
            fi
            trap coverage_transaction_finish EXIT
            trap 'coverage_transaction_signal TERM 143' TERM
            trap 'coverage_transaction_signal INT 130' INT
            trap 'coverage_transaction_signal HUP 129' HUP
            if ! coverage_acquire_directory "$coverage_child_lock" child 2>/dev/null; then
                echo "error: nested coverage is already running or parent is closing; lock: $coverage_child_lock" >&2
                exit 1
            fi
            if ! printf '%s\n' "$$" > "$coverage_child_lock/pid"; then
                echo "error: unable to write nested coverage lock owner; lock: $coverage_child_lock" >&2
                exit 1
            fi
            if [[ ! -d "$coverage_lock" || ! -f "$coverage_lock/pid" ]] ||
                [[ "$(cat "$coverage_lock/pid" 2>/dev/null || true)" != "$coverage_parent_owner" ]]; then
                echo "error: parent coverage owner changed while acquiring nested lock; lock: $coverage_lock; child lock: $coverage_child_lock" >&2
                exit 1
            fi
            coverage_child_published=true
            if [[ -f "$coverage_report" || -L "$coverage_report" ]]; then
                coverage_allocate_directory "$project_root/.coverage-run.XXXXXX" coverage_child_backup_dir || {
                    echo "error: unable to create same-filesystem nested coverage backup directory under $project_root" >&2
                    exit 1
                }
                coverage_child_backup="$coverage_child_backup_dir/coverage.json.before"
                if ! printf '%s\n' "$coverage_child_backup" > "$coverage_child_lock/backup-path" ||
                    ! mv -- "$coverage_report" "$coverage_child_backup"; then
                    echo "error: unable to preserve nested coverage report; report: $coverage_report; backup: $coverage_child_backup; lock: $coverage_child_lock" >&2
                    exit 1
                fi
            fi
        fi
    else
        mkdir -p "$(dirname "$coverage_lock")"
        trap coverage_transaction_finish EXIT
        trap 'coverage_transaction_signal TERM 143' TERM
        trap 'coverage_transaction_signal INT 130' INT
        trap 'coverage_transaction_signal HUP 129' HUP
        if ! coverage_acquire_directory "$coverage_lock" parent 2>/dev/null; then
            coverage_cleanup_needed=false
            echo "error: coverage is already running for this project; lock: $coverage_lock" >&2
            exit 1
        fi
        if ! printf '%s\n' "$$" > "$coverage_lock/pid"; then
            echo "error: unable to write coverage lock owner; lock: $coverage_lock" >&2
            exit 1
        fi
        coverage_allocate_directory "$coverage_lock/transaction.XXXXXX" coverage_transaction_dir || {
            echo "error: unable to create coverage transaction directory; lock: $coverage_lock" >&2
            exit 1
        }
        coverage_transaction_id=${coverage_transaction_dir##*/}
        if ! printf '%s\n' "$$" > "$coverage_transaction_dir/parent-pid"; then
            echo "error: unable to record coverage transaction owner; transaction: $coverage_transaction_dir; lock: $coverage_lock" >&2
            exit 1
        fi
        coverage_transaction_published=true
        export RS_INFRA_COVERAGE_LOCK_OWNER_PID=$$
        export RS_INFRA_COVERAGE_TRANSACTION_ID=$coverage_transaction_id
        if [[ -f "$coverage_report" || -L "$coverage_report" ]]; then
            coverage_allocate_directory "$project_root/.coverage-run.XXXXXX" coverage_backup_dir || {
                echo "error: unable to create same-filesystem coverage report backup directory under $project_root" >&2
                exit 1
            }
            coverage_backup="$coverage_backup_dir/coverage.json.before"
            if ! printf '%s\n' "$coverage_backup" > "$coverage_lock/backup-path"; then
                echo "error: unable to record coverage report backup location; lock: $coverage_lock" >&2
                rmdir "$coverage_backup_dir" 2>/dev/null || true
                coverage_backup_dir=
                exit 1
            fi
            if ! mv -- "$coverage_report" "$coverage_backup"; then
                echo "error: unable to preserve prior coverage report; report: $coverage_report; lock: $coverage_lock" >&2
                exit 1
            fi
        fi
    fi
fi

case "$entrypoint" in
    .infra/bin/bootstrap-update.sh)
        python_cmd=${RS_INFRA_PYTHON:-python3}
        command -v "$python_cmd" >/dev/null 2>&1 || {
            echo "error: Python 3 is required to update infrastructure files" >&2
            exit 2
        }
        if ! "$python_cmd" -c 'import sys; raise SystemExit(sys.version_info < (3, 10))'; then
            echo "error: Python 3.10 or later is required to update infrastructure files" >&2
            exit 2
        fi
        RS_INFRA_SOURCE_REVISION="$manager_revision" "$python_cmd" "$shared_root/assets/project-bootstrap/sync.py" \
            --project-root "$project_root" \
            --package-root "$shared_root/assets/project-bootstrap" \
            --defer-style-analyzer-install \
            "$@"
        prewarm_args=(prewarm --project "$project_root" --install-style-analyzer)
        for arg in "$@"; do
            case "$arg" in
                --dry-run|--status) exit 0 ;;
                --configs-only) prewarm_args=(prewarm --project "$project_root") ;;
            esac
        done
        manager_target_dir=${CARGO_TARGET_DIR:-"$cache_root/build/bootstrap-update/$manager_revision"}
        if env -u RUSTC -u RUSTC_WRAPPER -u RUSTC_WORKSPACE_WRAPPER -u RUSTUP_TOOLCHAIN \
            -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS -u RUSTDOC CARGO_TARGET_DIR="$manager_target_dir" cargo run --locked \
            --manifest-path "$shared_root/Cargo.toml" \
            --package qubit-infra-tools --bin rs-infra-tools -- "${prewarm_args[@]}"; then
            :
        else
            prewarm_status=$?
            exit "$prewarm_status"
        fi
        ;;
    .infra/bin/align-ci.sh)
        prepare_dependencies
        run_latest rs-infra-style --project "$project_root" fix "$@"
        alignment_preview=false
        for arg in "$@"; do
            case "$arg" in --dry-run|-h|--help) alignment_preview=true ;; esac
        done
        if [[ "$alignment_preview" == false ]]; then
            run_latest rs-infra-ci --project "$project_root" --only clippy check
        fi
        ;;
    .infra/bin/ci-check.sh)
        if [[ "$coverage_lock_requested" == true ]]; then
            export RS_INFRA_CLEANUP_OWNER_PID=$$
        fi
        source "$shared_root/.infra/lib/cleanup-build-artifacts.sh"
        prepare_dependencies
        run_latest rs-infra-ci --project "$project_root" "$@" check
        ;;
    .infra/bin/coverage.sh)
        prepare_dependencies
        run_latest rs-infra-coverage --project "$project_root" collect "${coverage_args[@]}"
        "$shared_root/.infra/lib/coverage-report.sh"
        if [[ "$coverage_check_project_files" == true ]]; then
            [[ -f "$coverage_report" ]] || {
                echo "error: coverage report was not generated at $coverage_report" >&2
                exit 1
            }
            "$coverage_hook" "$coverage_report"
        fi
        ;;
    .infra/bin/dependency-update.sh)
        prepare_dependencies
        mode=update
        for arg in "$@"; do
            case "$arg" in
                --check) mode=check ;;
                --update) mode=update ;;
                -h|--help) echo "Usage: ./.infra/bin/dependency-update.sh [--check|--update]"; exit 0 ;;
                *) echo "error: unknown dependency-update option '$arg'" >&2; exit 2 ;;
            esac
        done
        if [[ "$mode" == update ]]; then
            "$manager_bin" latest --project "$project_root" --tool rs-infra-dependency -- --project "$project_root" --recursive sync
        fi
        run_latest rs-infra-dependency --project "$project_root" --recursive check
        ;;
    .infra/bin/update-dependencies-by-prefix.sh)
        prepare_dependencies
        run_latest rs-infra-dependency --project "$project_root" update-prefix "$@"
        ;;
    .infra/bin/infra-tool.sh)
        exec "$shared_root/.infra/lib/infra-tool.sh" "$@"
        ;;
    .infra/bin/prepare-local-path-dependencies.sh)
        exec "$shared_root/.infra/lib/prepare-local-path-dependencies.sh" "$@"
        ;;
    .infra/bin/project-ci-check.sh)
        project_hook="$project_root/.infra/project-ci-check.local.sh"
        if [[ -x "$project_hook" ]]; then
            exec "$project_hook" "$@"
        fi
        exit 0
        ;;
    .infra/bin/style-check.sh)
        prepare_dependencies
        run_latest rs-infra-style --project "$project_root" check "$@"
        ;;
    *)
        echo "error: unsupported infrastructure entrypoint '$entrypoint'" >&2
        exit 2
        ;;
esac
