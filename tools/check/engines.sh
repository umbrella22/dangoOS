#!/usr/bin/env bash
# Build the production EmbedTS firmware and inspect its linked runtime.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
TARGET_DIR=${CARGO_TARGET_DIR:-target}
OUT="$TARGET_DIR/engine-checks"
mkdir -p "$OUT"
python3 tools/check/compiled_apps.py
cargo fw --locked --offline
cargo tree -p os --features firmware --target riscv32imafc-unknown-none-elf --edges normal --prefix none --format '{p} features=[{f}]' --locked --offline > "$OUT/dependencies.txt"
ENGINE_NM=${NM:-$(command -v riscv32-esp-elf-nm || echo ~/esp-tools/riscv32-esp-elf/bin/riscv32-esp-elf-nm)}
python3 tools/check/engine_artifacts.py --out "$OUT" --elf "$TARGET_DIR/riscv32imafc-unknown-none-elf/release/os-fw" --nm "$ENGINE_NM"
