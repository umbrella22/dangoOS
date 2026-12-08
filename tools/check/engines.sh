#!/usr/bin/env bash
# The OS consumes precompiled EmbedTS inputs; all source compilation is external.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
TARGET_DIR=${CARGO_TARGET_DIR:-target}
OUT="$TARGET_DIR/engine-checks"
mkdir -p "$OUT"
python3 tools/check/compiled_apps.py
cargo test -p os --no-default-features --features ts-native-app --locked --offline
cargo test -p app-pack --no-default-features --features ts-native-app --locked --offline
for selection in neither both; do
    ENGINE_FEATURES=''
    if [ "$selection" = both ]; then ENGINE_FEATURES=lua-engine,ts-native-app; fi
    if cargo check -p os --no-default-features --features "$ENGINE_FEATURES" --locked --offline > "$OUT/$selection.log" 2>&1; then
        echo "invalid engine selection succeeded: $selection" >&2
        exit 1
    fi
done
for engine in ts lua; do
    feature=lua-engine
    if [ "$engine" = ts ]; then feature=ts-native-app; fi
    cargo build -p os --bin os-fw --no-default-features --features "firmware,dual-core-ui,$feature" --release --target riscv32imafc-unknown-none-elf --locked --offline
    cp "$TARGET_DIR"/riscv32imafc-unknown-none-elf/release/os-fw "$OUT/$engine.elf"
    cargo tree -p os --no-default-features --features "firmware,dual-core-ui,$feature" --target riscv32imafc-unknown-none-elf --edges normal --prefix none --format '{p} features=[{f}]' --locked --offline > "$OUT/$engine-dependencies.txt"
done
ENGINE_NM=${NM:-$(command -v riscv32-esp-elf-nm || echo ~/esp-tools/riscv32-esp-elf/bin/riscv32-esp-elf-nm)}
python3 tools/check/resource_budget.py --elf "$OUT/ts.elf" --output "$OUT/ts-resource-budget.json"
python3 tools/check/engine_artifacts.py --out "$OUT" --nm "$ENGINE_NM"
