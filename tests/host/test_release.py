"""Release-boundary tests use synthetic images; no device or network access."""
import copy
import hashlib
import importlib.util
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile
import zlib

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("firmware_release", ROOT / "tools/release/package.py")
API = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(API)


def application(version="0.3.0", marker=True, project="mosaico-s31", embedts_abi=None):
    header = bytearray(24)
    header[:4] = bytes([0xE9, 1, 2, 0x40])
    header[23] = 1
    struct.pack_into("<I", header, 4, 0x40000020)
    struct.pack_into("<H", header, 12, 32)
    segment = bytearray(512)
    struct.pack_into("<I", segment, 0, 0xABCD5432)
    segment[16:16 + len(version)] = version.encode()
    segment[48:48+len(project)] = project.encode()
    if marker:
        value = b"DANGO_S31_SINGLE_MAIN_S31ONE03\0"
        segment[256:256 + len(value)] = value
    if embedts_abi is not None:
        value = f"DANGO_S31_EMBEDTS_ABI{embedts_abi}\0".encode("ascii")
        segment[320:320 + len(value)] = value
    data = header + struct.pack("<II", 0x40000020, len(segment)) + segment
    checksum = 0xEF
    for value in segment:
        checksum ^= value
    data.extend(b"\0" * ((len(data) // 16 + 1) * 16 - 1 - len(data)))
    data.append(checksum)
    return bytes(data) + hashlib.sha256(data).digest()


def encode_table(rows):
    data = b"".join(struct.pack("<HBBII16sI", 0x50AA, row["kind"], row["subtype"],
                                row["offset"], row["size"], row["name"].encode(), 0) for row in rows)
    data += b"\xeb\xeb" + b"\xff" * 14 + hashlib.md5(data).digest()
    return data.ljust(4096, b"\xff")


class ReleaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.table = API.partition_table()
        cls.bootloader = bytearray(64)
        cls.bootloader[:4] = bytes([0xe9, 3, 2, 0x4f])
        struct.pack_into("<H", cls.bootloader, 12, 32)
        cls.bootloader = bytes(cls.bootloader)
        cls.recovery = application(marker=False, project="dango-recovery")
        cls.loader_receipt = {"sha256": API.sha(cls.bootloader), "layout": "S31ONE03",
                              "idf_revision": (ROOT / "firmware/boot/loader/idf-revision.txt").read_text().strip()}
        cls.app = application(embedts_abi=3)
        cls.system = b"synthetic-system".ljust(API.SYSTEM_BYTES, b"\xff")
        cls.full, cls.components, cls.rows, cls.info = API.assemble(
            cls.bootloader, cls.recovery, cls.app, cls.system, cls.table, "0.3.0")

    def bundle(self, directory, *, full=None, mutate=None, skins=False, mutate_zip=None):
        full = self.full if full is None else full
        stem = "dangoOS-v0.3.0-esp32s31"
        manifest = {"schema": 2, "project": "dangoOS", "tag": "v0.3.0", "version": "0.3.0",
                    "source_commit": "1" * 40, "source_dirty": False, "chip": "esp32s31",
                    "flash_bytes": API.FLASH_BYTES, "layout": "S31ONE03",
                    "bootloader_build": self.loader_receipt, "partitions": self.rows, "components": copy.deepcopy(self.components),
                    "application": self.info,
                    "images": {"main": {"file": stem + "-main.bin", "bytes": len(self.app), "sha256": API.sha(self.app)},
                               "full": {"file": stem + "-full.bin", "bytes": len(full), "sha256": API.sha(full), "flash_offset": 0}}}
        alias = API.embedts_artifact(self.app, "0.3.0", stem)
        manifest["images"]["embedts"] = alias
        resources = {}
        if skins:
            binary = b"synthetic independent NAND skin"
            metadata = {"schema_version": 1, "id": "eclipse", "name": "月蚀", "version": "test",
                        "canvas": [352, 336], "binary_bytes": len(binary), "binary_crc32": zlib.crc32(binary)}
            resources = {"dango-skin/eclipse/fox.bin": binary,
                         "dango-skin/eclipse/skin.json": API.json_bytes(metadata)}
            manifest["nand_skins"] = [{"id": "eclipse", "name": "月蚀", "version": "test", "files": {
                name: {"bytes": len(resources[f"dango-skin/eclipse/{name}"]),
                       "sha256": API.sha(resources[f"dango-skin/eclipse/{name}"])} for name in ("fox.bin", "skin.json")}}]
            resources.update({"install.py": b"# installer", "tools/console.py": b"# transport",
                              "tools/main_image.py": b"# image validator", "tools/recovery.py": b"# rescue", "requirements.txt": b"pyserial==3.5\n"})
        if mutate:
            mutate(manifest)
        files = {alias["file"]: self.app, stem + "-main.bin": self.app, stem + "-full.bin": full, "manifest.json": API.json_bytes(manifest),
                 "INSTALL.md": b"Synthetic install instructions\n"}
        for mode in ("main", "full"):
            name = stem + f"-{mode}.bin"
            payload = {name: files[name], "manifest.json": files["manifest.json"], "INSTALL.md": files["INSTALL.md"], **resources}
            if mutate_zip:
                mutate_zip(mode, payload)
            payload["SHA256SUMS"] = API.checksums(payload)
            archive = directory / (stem + f"-{mode}.zip")
            API.write_zip(archive, payload)
            files[archive.name] = archive.read_bytes()
        files["SHA256SUMS"] = API.checksums(files)
        for name, payload in files.items():
            (directory / name).write_bytes(payload)

    def verify(self, directory):
        with patch.object(API, "partition_table", return_value=self.table):
            return API.verify(directory)

    def test_full_install_has_one_main_trial_and_independent_recovery(self):
        self.assertEqual(len(self.full), 16 * 1024 * 1024)
        self.assertEqual(self.full[0x210000:0x210000+len(self.app)], self.app)
        self.assertEqual(self.full[0x20000:0x20000+len(self.recovery)], self.recovery)
        records = API.layout.inspect_journal(self.full[0x9000:0xb000])
        self.assertEqual(len(records),1)
        self.assertEqual(records[0]["state"],2)
        self.assertEqual(records[0]["sha256"],API.sha(self.app))
        for start,end in [(0,0x2000),(0xb000,0x20000),(0x1e0000,0x210000),(0x810000,0xe10000)]:
            self.assertEqual(self.full[start:end], b"\xff"*(end-start))

    def test_main_rejects_wrong_version_chip_marker_and_corruption(self):
        with self.assertRaisesRegex(ValueError, "version"):
            API.checked_application(self.app, "0.3.1")
        with self.assertRaisesRegex(ValueError, "contract"):
            API.checked_application(application(marker=False), "0.3.0")
        for offset in [12, 350, len(self.app) - 1]:
            damaged = bytearray(self.app)
            damaged[offset] ^= 1
            with self.subTest(offset=offset), self.assertRaises(ValueError):
                API.checked_application(damaged, "0.3.0")

    def test_embedts_artifact_binds_abi_to_image(self):
        stem = "dangoOS-v0.3.0-esp32s31"
        payload = application(embedts_abi=3)
        item = API.embedts_artifact(payload, "0.3.0", stem)
        self.assertEqual(item["file"], stem + "-embedts-main.bin")
        self.assertEqual(item["sha256"], API.sha(payload))
        self.assertEqual(item["abi"], 3)
        for payload in (application(), application(embedts_abi=2)):
            with self.assertRaisesRegex(ValueError, "ABI marker"):
                API.embedts_artifact(payload, "0.3.0", stem)

    def test_full_install_rejects_another_table_and_wrong_system_size(self):
        rows=API.layout.parse_table(self.table)
        rows[6]["size"]=0x600000
        with self.assertRaisesRegex(ValueError,"S31ONE03"):
            API.assemble(self.bootloader,self.recovery,self.app,self.system,encode_table(rows),"0.3.0")
        with self.assertRaisesRegex(ValueError,"partition size"):
            API.assemble(self.bootloader,self.recovery,self.app,self.system[:-1],self.table,"0.3.0")
        with self.assertRaises(ValueError):
            API.assemble(self.bootloader,self.app,self.app,self.system,self.table,"0.3.0")

    def test_overlap_and_flash_overflow_are_rejected(self):
        for parts in [{"boot": (0x2000, b"1234"), "table": (0x2002, b"56")},
                      {"overflow": (API.FLASH_BYTES - 1, b"12")}]:
            with self.assertRaisesRegex(ValueError, "overlapping or out-of-range"):
                API.merge_parts(parts)

    def test_full_install_rejects_bootloader_with_slow_flash_clock(self):
        bootloader = bytearray(self.bootloader)
        bootloader[3] = 0x40
        with self.assertRaisesRegex(ValueError, "80 MHz"):
            API.assemble(bytes(bootloader), self.recovery, self.app,
                         self.system, self.table, "0.3.0")

    def test_bundle_roundtrip_and_zip_reproducibility(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            self.bundle(directory)
            self.assertEqual(self.verify(directory)["version"], "0.3.0")
            archive = directory / "dangoOS-v0.3.0-esp32s31-full.zip"
            before = archive.read_bytes()
            self.bundle(directory)
            self.assertEqual(archive.read_bytes(), before)

    def test_nonblank_user_data_rejected_despite_updated_outer_checksums(self):
        data = bytearray(self.full)
        data[0x810000] = 0x42
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            self.bundle(directory, full=bytes(data))
            with self.assertRaisesRegex(ValueError, "non-erased gaps"):
                self.verify(directory)

    def test_main_and_full_archives_both_include_checked_nand_skins(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            self.bundle(directory, skins=True)
            manifest = self.verify(directory)
            for mode in ("main", "full"):
                with zipfile.ZipFile(directory / f"dangoOS-v0.3.0-esp32s31-{mode}.zip") as archive:
                    binary = archive.read("dango-skin/eclipse/fox.bin")
                    self.assertEqual(API.sha(binary), manifest["nand_skins"][0]["files"]["fox.bin"]["sha256"])
                    self.assertIn("install.py", archive.namelist())
                    self.assertIn("tools/console.py", archive.namelist())

    def test_nand_payload_and_tools_fail_verification_even_with_fresh_checksums(self):
        mutations = [
            (lambda payload: payload.pop("dango-skin/eclipse/fox.bin"), "missing or changed"),
            (lambda payload: payload.update({"dango-skin/eclipse/source.png": b"private"}), "inventory"),
            (lambda payload: payload.update({"dango-skin/eclipse/fox.bin": b"damaged"}), "missing or changed"),
            (lambda payload: payload.pop("install.py"), "tools missing"),
        ]
        for mode in ("main", "full"):
            for mutation, message in mutations:
                with self.subTest(mode=mode, message=message), tempfile.TemporaryDirectory() as temporary:
                    directory = Path(temporary)
                    self.bundle(directory, skins=True, mutate_zip=lambda current, payload: mutation(payload) if current == mode else None)
                    with self.assertRaisesRegex(ValueError, message):
                        self.verify(directory)

    def test_nand_catalog_checks_metadata_after_hashes_match(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            self.bundle(directory, skins=True)
            manifest = json.loads((directory / "manifest.json").read_bytes())
            with zipfile.ZipFile(directory / "dangoOS-v0.3.0-esp32s31-main.zip") as archive:
                resources = {name: archive.read(name) for name in archive.namelist() if name.startswith("dango-skin/")}
            path = "dango-skin/eclipse/skin.json"
            metadata = json.loads(resources[path])
            metadata["binary_crc32"] ^= 1
            resources[path] = API.json_bytes(metadata)
            manifest["nand_skins"][0]["files"]["skin.json"] = {"bytes": len(resources[path]), "sha256": API.sha(resources[path])}
            with self.assertRaisesRegex(ValueError, "manifest mismatch"):
                API.verify_nand_skins(manifest["nand_skins"], resources)

    def test_component_offset_and_dirty_manifest_are_rejected(self):
        mutations = [(lambda manifest: manifest["components"]["application"].update(offset=0), "component map"),
                     (lambda manifest: manifest.update(source_dirty=True), "dirty source")]
        for mutate, message in mutations:
            with self.subTest(message=message), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                self.bundle(directory, mutate=mutate)
                with self.assertRaisesRegex(ValueError, message):
                    self.verify(directory)

    def test_checksums_cover_all_files_and_reject_duplicates(self):
        for files in [{"a": b"payload", "SHA256SUMS": b""},
                      {"a": b"payload", "SHA256SUMS": API.checksums({"a": b"payload"}) * 2},
                      {"a": b"changed", "SHA256SUMS": API.checksums({"a": b"payload"})}]:
            with self.assertRaises(ValueError):
                API.verify_checksums(files)

    def test_release_inventory_rejects_missing_instructions_and_extra_files(self):
        for add_extra in (False, True):
            with self.subTest(add_extra=add_extra), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                self.bundle(directory)
                if add_extra:
                    (directory / "unexpected.bin").write_bytes(b"not a release asset")
                else:
                    (directory / "INSTALL.md").unlink()
                files = {path.name: path.read_bytes() for path in directory.iterdir() if path.name != "SHA256SUMS"}
                (directory / "SHA256SUMS").write_bytes(API.checksums(files))
                with self.assertRaisesRegex(ValueError, "asset inventory"):
                    self.verify(directory)


if __name__ == "__main__":
    unittest.main()
