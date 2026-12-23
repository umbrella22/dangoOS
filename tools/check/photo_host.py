#!/usr/bin/env python3
"""Run the factory Photo TSX against synthetic data. No hardware, media or OS deps."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def check(sdk: Path, offline: bool):
    sdk = sdk.resolve(strict=True)
    target = ROOT / "target/photo-host"
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as folder:
        project = Path(folder)
        # Keep compiler dependencies out of Cargo.lock and out of the firmware tree.
        (project / "Cargo.toml").write_text('''
[workspace]
[package]
name = "photo-host-test"
version = "0.0.0"
edition = "2024"
publish = false
[build-dependencies]
embedts-builder = { version = "=0.6.0-dev.5", default-features = false }
[dev-dependencies]
embedts-runtime = "=0.6.0-dev.5"
embedts-device = "=0.1.2"
serde_json = "1"
''')
        (project / "build.rs").write_text('''
use std::{env,fs,path::PathBuf};
fn main(){
    let source = %s;
    let options=embedts_builder::BuildOptions { sdk:Some(%s.into()),..Default::default() };
    let generated=embedts_builder::check_with_options(source,&options).unwrap();
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("photo.rs"),generated).unwrap();
}
''' % tuple(json.dumps(str(p), ensure_ascii=False) for p in (
            ROOT / "apps/builtin/tools/photo/scripts/main.tsx", sdk)))
        (project / "src").mkdir()
        shutil.copyfile(ROOT / "tests/host/fixtures/photo_host.rs", project / "src/lib.rs")
        cmd = ["cargo", "test", "--manifest-path", project / "Cargo.toml", "--target-dir", target / "build"]
        if offline:
            cmd.append("--offline")
        subprocess.run(cmd, cwd=project, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path, required=True, help="unpacked @embedts/sdk directory")
    parser.add_argument("--offline", action="store_true", help="use only cached Cargo packages")
    args = parser.parse_args()
    check(args.sdk, args.offline)
