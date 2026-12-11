#!/usr/bin/env bash
set -euo pipefail

project_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)
exec "${RS_INFRA_PYTHON:-python3}" "$project_root/.infra/lib/rs_infra_style_bootstrap.py" \
    project-cli "$project_root" "$@"
