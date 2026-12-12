#!/usr/bin/env bash
set -euo pipefail

usage() {
  printf 'Usage: %s install [--field build_toolchain|clippy_toolchain|nightly_toolchain] [--component NAME]... [--target TRIPLE]...\n' "$0" >&2
}

fail() {
  printf 'rust-toolchain: %s\n' "$1" >&2
  exit 2
}

[[ $# -ge 1 && $1 == install ]] || { usage; exit 2; }
shift
field=build_toolchain
components=()
targets=()
while (($#)); do
  case "$1" in
    --field)
      (($# >= 2)) || fail "--field requires a value"
      field=$2
      [[ -n $field ]] || fail "--field requires a value"
      shift 2
      ;;
    --component)
      (($# >= 2)) || fail "--component requires a value"
      [[ -n $2 && $2 != --* ]] || fail "--component requires a non-option value"
      components+=("$2")
      shift 2
      ;;
    --target)
      (($# >= 2)) || fail "--target requires a value"
      [[ -n $2 && $2 != --* ]] || fail "--target requires a non-option value"
      targets+=("$2")
      shift 2
      ;;
    *) fail "unknown argument: $1" ;;
  esac
done
case "$field" in
  build_toolchain|clippy_toolchain|nightly_toolchain) ;;
  *) fail "invalid field '$field' in .infra/tools/defaults.toml" ;;
esac

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
config="$project_root/.infra/tools/defaults.toml"
[[ -f $config ]] || fail "$config is missing; required field '$field'"
if command -v python3 >/dev/null 2>&1; then
  python_cmd=python3
elif command -v python >/dev/null 2>&1; then
  python_cmd=python
else
  fail 'Python 3.11 or later is required to read toolchain defaults'
fi
if ! toolchain=$("$python_cmd" - "$config" "$field" <<'PY'
import sys
import tomllib
from pathlib import Path

path, field = sys.argv[1:]
try:
    data = tomllib.loads(Path(path).read_text())
except (OSError, UnicodeError, tomllib.TOMLDecodeError) as error:
    print(f"cannot parse {path} for field '{field}': {error}", file=sys.stderr)
    raise SystemExit(1)
value = data.get(field)
if not isinstance(value, str) or not value or any(char.isspace() for char in value):
    print(f"{path}: field '{field}' must be one non-empty string without whitespace", file=sys.stderr)
    raise SystemExit(1)
print(value)
PY
); then
  exit 2
fi

command -v rustup >/dev/null 2>&1 || fail "rustup is not available on PATH"
args=(toolchain install "$toolchain" --profile minimal)
for component in "${components[@]}"; do args+=(--component "$component"); done
for target in "${targets[@]}"; do args+=(--target "$target"); done
if ! rustup "${args[@]}"; then
  fail "rustup failed to install toolchain '$toolchain'"
fi
if [[ -n ${GITHUB_ENV:-} ]]; then
  printf 'RUSTUP_TOOLCHAIN=%s\n' "$toolchain" >> "$GITHUB_ENV" || fail "could not write RUSTUP_TOOLCHAIN to GITHUB_ENV"
fi
