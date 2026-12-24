#!/usr/bin/env python3
"""Build S31 application packages with the EmbedTS Rust CLI."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile

BUILDER_VERSION = "0.6.0-dev.6"
SDK_VERSION = "0.6.0-dev.6"
PROFILE = {"id": "s31", "cpu": "riscv32imafc", "rust_target": "riscv32imafc-unknown-none-elf",
           "abi": 4, "delivery": "etapp", "extension": ".etapp"}
SOURCE = Path(__file__).resolve().parents[1] / "apps/builtin"


def build(source, output, *, app=None, embedts="embedts", sdk, offline=False, check=False):
    output = output.absolute()
    if output.exists():
        raise ValueError(f"output already exists: {output}")
    manifests = [app / "launcher.json"] if app else sorted(source.glob("*/*/launcher.json"))
    if not manifests:
        raise ValueError("no application manifests found")

    seen = set()
    report = []
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=".build-apps-", dir=output.parent) as scratch:
        scratch = Path(scratch)
        packages = scratch / "packages"
        packages.mkdir()
        for manifest in manifests:
            folder = manifest.parent
            identity = json.loads(manifest.read_bytes())["id"]
            if identity != folder.name or identity in seen:
                raise ValueError(f"duplicate or mismatched application id: {folder}")
            seen.add(identity)
            staged = scratch / identity
            cmd = [embedts, "app", folder.resolve(), "--out", staged,
                   "--target", "s31", "--sdk", sdk.resolve(), "--locked"]
            if offline:
                cmd.append("--offline")
            subprocess.run(cmd, check=True)
            built = json.loads((staged / "build-report.json").read_bytes())
            (record,) = built["applications"]
            toolchain, selected = built.get("toolchain") or {}, built.get("sdk") or {}
            profile = toolchain.get("profile") or {}
            if (toolchain.get("version") != BUILDER_VERSION or built.get("target") != PROFILE["id"]
                    or selected.get("name") != "@embedts/sdk" or selected.get("version") != SDK_VERSION
                    or selected.get("contract", {}).get("abi") != PROFILE["abi"]
                    or any(profile.get(k) != v for k, v in PROFILE.items())):
                raise ValueError(f"factory apps require EmbedTS {BUILDER_VERSION} for S31 and @embedts/sdk {SDK_VERSION}")
            entry = Path(record["entry"])
            if entry.is_absolute() or ".." in entry.parts or entry.suffix != ".etapp" or record["id"] != identity:
                raise ValueError(f"invalid EmbedTS build report: {folder}")
            package = staged / identity
            binary = (package / entry).read_bytes()
            if (not binary.startswith(b"DGTSAOT\0\x04\0\0\0")
                    or record["bytes"] != len(binary)
                    or record["sha256"] != hashlib.sha256(binary).hexdigest()):
                raise ValueError(f"invalid EmbedTS image or build receipt: {folder}")
            if check:
                original = json.loads(manifest.read_bytes())
                staged_manifest = json.loads((package / "launcher.json").read_bytes())
                for key in ("requires", "optional"):
                    if original.get(key, {}) != staged_manifest.get(key, {}):
                        raise ValueError(f"factory launcher {key} differs from compiled services: {folder}")
            if check and binary != (folder / entry).read_bytes():
                raise ValueError(f"rebuild changed the checked-in image: {folder / entry}")
            relative = Path(identity) if app else folder.relative_to(source)
            destination = packages / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            package.rename(destination)
            report.append({**record, "source": relative.as_posix()})
        (packages / "build-report.json").write_text(
            json.dumps({"engine": "embedts", "abi": 4, "applications": report}, indent=2) + "\n"
        )
        os.rename(packages, output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--source", type=Path, default=SOURCE)
    selection.add_argument("--app", type=Path, help="build a single application")
    parser.add_argument("--embedts", default="embedts", help=f"path to the EmbedTS {BUILDER_VERSION} builder")
    parser.add_argument("--sdk", type=Path, required=True)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--check", action="store_true", help="verify the build matches checked-in .etapp files")
    options = parser.parse_args()
    build(options.source, options.output, app=options.app, embedts=options.embedts, sdk=options.sdk,
          offline=options.offline, check=options.check)
