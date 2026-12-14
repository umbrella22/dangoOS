#!/usr/bin/env python3
"""Verify the OS dependency boundary and checked-in factory apps."""
import json
from pathlib import Path
import tomllib

ROOT = Path(__file__).resolve().parents[2]


def check():
    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    leaked = [p["name"] for p in lock["package"]
              if p["name"].startswith(("embedts-", "tsrs_", "quickjs", "lua-engine", "mlua"))
              and p["name"] not in {"embedts-ui-rslvgl", "embedts-device"}]
    assert not leaked, leaked
    sources = [ROOT / p for p in ("firmware", "tools", "tests")]
    assert not [p for folder in sources for pattern in ("*.ts", "*.tsx", "*.mts", "*.cts")
                for p in folder.rglob(pattern)], "TypeScript source outside the apps tree"
    builtin = ROOT / "apps/builtin"
    for path in sorted(builtin.glob("*/*/launcher.json")):
        manifest = json.loads(path.read_bytes())
        source = path.parent / manifest["entry"]
        assert source.is_file() and source.suffix in (".ts", ".tsx") and not source.stem.endswith(".d"), source
        image = source.with_suffix(".etapp").read_bytes()
        assert image.startswith(b"DGTSAOT\0\x04\0\0\0"), source
    assert not list((ROOT / "apps").rglob("*.lua")), "legacy Lua source in the app tree"
    print("Factory images use ABI 4. Interpreter and compiler dependencies are absent from the OS workspace.")



if __name__ == "__main__":
    check()
