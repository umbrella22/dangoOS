"""Check the repository wrapper around the native EmbedTS builder."""
import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from support import ROOT

SPEC = importlib.util.spec_from_file_location("build_apps", ROOT / "tools/build_apps.py")
API = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(API)


def build_fixture(cmd, *, check):
    _, operation, source, out_flag, output, sdk_flag, _, locked, offline = cmd
    assert (operation, out_flag, sdk_flag, locked, offline) == ("app", "--out", "--sdk", "--locked", "--offline")
    assert check
    manifest = json.loads((source / "launcher.json").read_bytes())
    manifest["entry"] = Path(manifest["entry"]).with_suffix(".etapp").as_posix()
    destination = output / manifest["id"]
    entry = destination / manifest["entry"]
    entry.parent.mkdir(parents=True)
    data = (source / manifest["entry"]).read_bytes()
    entry.write_bytes(data)
    (destination / "launcher.json").write_text(json.dumps(manifest))
    (output / "build-report.json").write_text(json.dumps({
        "applications": [{"id": manifest["id"], "entry": manifest["entry"], "bytes": len(data),
                          "sha256": hashlib.sha256(data).hexdigest()}],
        "toolchain": {"version": "0.5.0"},
        "sdk": {"version": "0.5.0", "s31": {"abi": 4}},
    }))


class BuildAppsTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    @patch.object(API.subprocess, "run", side_effect=build_fixture)
    def test_factory_export_preserves_categories_ids_and_native_bytes(self, builder):
        output = self.root / "builtin"
        API.build(API.SOURCE, output, sdk=self.root / "sdk", offline=True, check=True)
        report = json.loads((output / "build-report.json").read_bytes())
        self.assertEqual((report["engine"], report["abi"]), ("embedts", 4))
        self.assertEqual({app["id"] for app in report["applications"]}, {"2048", "dino", "flappy", "photo", "snake"})
        self.assertEqual(builder.call_count, 5)
        for app in report["applications"]:
            native = Path(app["source"]) / app["entry"]
            self.assertEqual((output / native).read_bytes(), (API.SOURCE / native).read_bytes())

    @patch.object(API.subprocess, "run", side_effect=build_fixture)
    def test_single_application_uses_its_launcher_id(self, builder):
        output = self.root / "single"
        API.build(API.SOURCE, output, app=API.SOURCE / "games/snake", sdk=self.root / "sdk", offline=True)
        builder.assert_called_once()
        report = json.loads((output / "build-report.json").read_bytes())
        self.assertEqual([app["id"] for app in report["applications"]], ["snake"])
        self.assertTrue((output / "snake/scripts/main.etapp").is_file())
