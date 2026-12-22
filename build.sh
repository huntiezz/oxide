#!/usr/bin/env bash
# Build, test and package a native Linux or macOS release.
set -euo pipefail
cd "$(dirname "$0")"

if (( $# > 1 )) || [[ $# -eq 1 && "$1" != --offline ]]; then
    echo "Usage: bash build.sh [--offline]" >&2
    exit 2
fi
case "$(uname -s)" in
    Darwin|Linux) ;;
    *) echo "Use build.ps1 on Windows." >&2; exit 2 ;;
esac
host=$(rustc -vV | awk '$1 == "host:" {print $2}')
target=${CARGO_TARGET_DIR:-"$PWD/target"}
flags=(--release --locked --target "$host" --target-dir "$target")
if [[ $# -eq 1 ]]; then
    export CARGO_NET_OFFLINE=true
fi
cargo test "${flags[@]}"
cargo build "${flags[@]}"

python3 -B release/package.py "$host" "$target/$host/release/oxide"
