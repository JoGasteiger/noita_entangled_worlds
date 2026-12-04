#!/usr/bin/env bash
# Run a command inside the ew-rust build container with the repo mounted at /repo.
# Usage: dev_notes/dock.sh <subdir> <cmd...>   e.g. dev_notes/dock.sh noita_proxy cargo test
set -e
REPO="${REPO:-$(cd "$(dirname "$0")/.." && pwd)}"
SUB="$1"; shift
docker run --rm --user "$(id -u):$(id -g)" -e CARGO_HOME=/cargo -e HOME=/tmp \
  -v "$HOME/.cache/ew-cargo:/cargo" -v "$REPO:/repo" -w "/repo/$SUB" ew-rust "$@"
