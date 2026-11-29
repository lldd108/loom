#!/usr/bin/env bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
LOOM_BIN="${LOOM_BIN:-$HOME/.local/bin/loom}"
if [[ ! -x "$LOOM_BIN" && -x "$REPO_DIR/target/release/loom" ]]; then
  LOOM_BIN="$REPO_DIR/target/release/loom"
fi

if [[ ! -x "$LOOM_BIN" ]]; then
  echo "error: loom binary not found (build with \`cargo build --release --bin loom\`)" >&2
  exit 1
fi

exec "$LOOM_BIN" service "${@:-status}"
