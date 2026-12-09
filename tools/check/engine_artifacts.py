#!/usr/bin/env python3
"""Verify firmware dependencies and linked application runtimes."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess


def check_artifacts(root: Path, nm: str) -> dict:
    for selection in ("both", "neither"):
        assert "os requires exactly one script engine" in (root / f"{selection}.log").read_text(), selection

    evidence = {"device_execution": "not_run", "profiles": {}}
    for engine in ("ts", "lua"):
        elf = root / f"{engine}.elf"
        symbols = subprocess.check_output([nm, "--defined-only", str(elf)], text=True)
        (root / f"{engine}-symbols.txt").write_text(symbols)
        names = {line.split()[-1] for line in symbols.splitlines() if line.split()}
        leaked = sorted(name for name in names if re.match(r"(?:JS_|__JS_|embedts_)", name))
        assert not leaked, (engine, leaked)
        binary = elf.read_bytes()
        native = b"native app start id=" in binary
        assert native == (engine == "ts"), (engine, "native app loader")
        assert (b"DANGO_S31_EMBEDTS_ABI3\0" in binary) == native, (engine, "EmbedTS release marker")
        assert ("lua_newstate" in names) == (engine == "lua"), (engine, "Lua VM")
        tree = (root / f"{engine}-dependencies.txt").read_text()
        assert bool(re.search(r"^lua-engine v", tree, re.MULTILINE)) == (engine == "lua"), tree
        assert not any(name in tree.lower() for name in ("embedts-engine", "quickjs", "embedts-builder", "tsrs_"))
        evidence["profiles"][engine] = {
            "elf": str(elf), "sha256": hashlib.sha256(binary).hexdigest(),
            "elf_bytes": len(binary), "native_loader": native, "lua_vm": engine == "lua",
        }
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--nm", required=True)
    args = parser.parse_args()
    evidence = check_artifacts(args.out, args.nm)
    (args.out / "evidence.json").write_text(json.dumps(evidence, indent=2) + "\n")
    print(json.dumps(evidence, indent=2))


if __name__ == "__main__":
    main()
