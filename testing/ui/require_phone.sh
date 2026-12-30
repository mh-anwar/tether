#!/usr/bin/env bash
# Fail before creating a display, replacing test data or starting the service.
set -euo pipefail
if [ ! -x "$1/examples/fake_phone" ]; then
  echo "Missing $1/examples/fake_phone. Run cargo build -p tether-core --example fake_phone with the same CARGO_TARGET_DIR." >&2
  exit 1
fi
