#!/usr/bin/env python3
"""Cross-repository verification, only at integration time; firmware stays offline."""
import argparse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def check(engine: Path):
    for component in ("device", "ui-rslvgl"):
        source = engine / "rust" / component
        copy = ROOT / "vendor" / f"embedts-{component}"
        def files(path):
            return {p.relative_to(path) for p in (path / "src").rglob("*.rs")}
        if files(source) != files(copy):
            raise ValueError(f"{component}: vendored source list differs")
        for relative in sorted(files(source) | {Path("Cargo.toml")}):
            data = (source / relative).read_bytes()
            if relative.name == "Cargo.toml":
                data = data.replace(b'path = "../device"', b'path = "../embedts-device"')
            if data != (copy / relative).read_bytes():
                raise ValueError(f"vendored {component}/{relative} differs from engine")
        print(f"{component}: manifest and {len(files(source))} Rust files match")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    check(parser.parse_args().engine)
