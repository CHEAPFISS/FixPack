#!/usr/bin/env bash
# Builds fixpack-mcp and stages it under the target-triple name Tauri expects
# for bundle.externalBin. Usage: scripts/stage-mcp-sidecar.sh [debug|release]
set -euo pipefail

cd "$(dirname "$0")/.."
requested="${1:-debug}"
if [[ "$requested" == "auto" ]]; then
  if [[ "${TAURI_ENV_DEBUG:-false}" == "true" ]]; then
    profile="debug"
  else
    profile="release"
  fi
else
  profile="$requested"
fi

case "$profile" in
  debug)
    cargo_args=(build -p fixpack-mcp)
    profile_dir="debug"
    ;;
  release)
    cargo_args=(build -p fixpack-mcp --release)
    profile_dir="release"
    ;;
  *)
    echo "Unknown profile: $profile (expected debug, release or auto)" >&2
    exit 1
    ;;
esac

triple="${TAURI_ENV_TARGET_TRIPLE:-${CARGO_BUILD_TARGET:-}}"
if [[ -n "$triple" ]]; then
  cargo_args+=(--target "$triple")
  source_dir="target/${triple}/${profile_dir}"
else
  triple="$(rustc -vV | awk '/^host: / { print $2 }')"
  source_dir="target/${profile_dir}"
fi

cargo "${cargo_args[@]}"
extension=""
case "$triple" in
  *windows*) extension=".exe" ;;
esac

mkdir -p src-tauri/binaries
cp "${source_dir}/fixpack-mcp${extension}" "src-tauri/binaries/fixpack-mcp-${triple}${extension}"
echo "Staged src-tauri/binaries/fixpack-mcp-${triple}${extension}"
