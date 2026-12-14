#!/usr/bin/env python3
"""Run the factory Photo TSX against synthetic data. No hardware, media or OS deps."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]


def check(engine: Path):
    rust = engine.resolve() / "rust"
    target = ROOT / "target/photo-host"
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as folder:
        project = Path(folder)
        # Keep compiler dependencies out of Cargo.lock and out of the firmware tree.
        shutil.copyfile(rust / "Cargo.lock", project / "Cargo.lock")
        (project / "Cargo.toml").write_text('''
[workspace]
[package]
name = "photo-host-test"
version = "0.0.0"
edition = "2024"
[build-dependencies]
embedts-builder = { path = %s, default-features = false }
[dev-dependencies]
embedts-runtime = { path = %s }
embedts-device = { path = %s }
serde_json = "1"
''' % tuple(json.dumps(str(rust / part), ensure_ascii=False) for part in ("builder", "runtime", "device")))
        (project / "build.rs").write_text('''
use std::{env,fs,path::PathBuf};
fn main(){
    let source = %s;
    let options=embedts_builder::BuildOptions { sdk:Some(%s.into()),..Default::default() };
    let generated=embedts_builder::check_with_options(source,&options).unwrap();
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("photo.rs"),generated).unwrap();
}
''' % tuple(json.dumps(str(p), ensure_ascii=False) for p in (
            ROOT / "apps/builtin/tools/photo/scripts/main.tsx", rust.parent / "typescript/packages/sdk")))
        (project / "src").mkdir()
        shutil.copyfile(ROOT / "tests/host/fixtures/photo_host.rs", project / "src/lib.rs")
        subprocess.run(["cargo", "test", "--offline", "--manifest-path", project / "Cargo.toml",
                        "--target-dir", target / "build"], cwd=rust, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", type=Path)
    check(parser.parse_args().engine)
