#!/usr/bin/env python3
"""Verify firmware dependencies and linked application runtimes."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess


def check_artifacts(root: Path, elf: Path, nm: str) -> dict:
    symbols = subprocess.check_output([nm, "--defined-only", str(elf)], text=True)
    (root / "symbols.txt").write_text(symbols)
    names = {line.split()[-1] for line in symbols.splitlines() if line.split()}
    leaked = sorted(name for name in names if re.match(r"(?:JS_|__JS_|lua_|luaL_)", name))
    assert not leaked, leaked
    binary = elf.read_bytes()
    assert b"native app start id=" in binary, "native app loader"
    assert b"DANGO_S31_EMBEDTS_ABI4\0" in binary, "EmbedTS ABI marker"
    tree = (root / "dependencies.txt").read_text().lower()
    assert not any(name in tree for name in ("lua-engine", "mlua", "embedts-engine", "quickjs", "embedts-builder", "embedts-runtime", "tsrs_"))
    for line in tree.splitlines():
        if line.startswith("embedts-"):
            assert "codegen" not in line, line
    return {"elf": str(elf), "sha256": hashlib.sha256(binary).hexdigest(),
            "elf_bytes": len(binary), "runtime": "embedts", "abi": 4}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--elf", type=Path, required=True)
    parser.add_argument("--nm", required=True)
    args = parser.parse_args()
    evidence = check_artifacts(args.out, args.elf, args.nm)
    (args.out / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence, indent=2))


if __name__ == "__main__":
    main()
