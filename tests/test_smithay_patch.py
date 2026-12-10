"""Integrity, failure and concurrency tests for the actual reviewed crate patch."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import tempfile
import threading
import unittest
from unittest import mock


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("smithay_patch", ROOT / "scripts/smithay_patch.py")
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class PatchTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        package = "smithay-0.7.0.crate"
        candidates = [ROOT / ".build-deps/downloads" / package]
        supplied = os.environ.get("LINGXI_SMITHAY_CRATE")
        if supplied:
            candidates.insert(0, Path(supplied))
        cargo_home = Path(os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")))
        candidates.extend((cargo_home / "registry/cache").glob("*/" + package))
        checksum = json.loads((ROOT / "patches/smithay-0.7.0/manifest.json").read_text())["crate"]["sha256"]
        cls.crate = next((p for p in candidates if p.is_file() and MODULE.digest(p.read_bytes()) == checksum), None)
        if cls.crate is None:
            raise RuntimeError("Prepare Smithay or provide LINGXI_SMITHAY_CRATE before running integrity tests")

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="lingxi-patch-test-")
        self.root = Path(self.temp.name)
        self.patch_dir = self.root / "patches/smithay-0.7.0"
        shutil.copytree(ROOT / "patches/smithay-0.7.0", self.patch_dir)

    def tearDown(self):
        self.temp.cleanup()

    def patch(self, **kwargs):
        return MODULE.SmithayPatch(self.root, offline=True, crate=kwargs.get("crate", self.crate))

    def prepare(self):
        patch = self.patch()
        with patch.lock():
            changed = patch.prepare_locked()
        return patch, changed

    def edit_diff(self, transform):
        path = self.patch_dir / "session-lock.patch"
        path.write_text(transform(path.read_text()))
        manifest_path = self.patch_dir / "manifest.json"
        manifest = json.loads(manifest_path.read_text())
        manifest["patches"][0]["sha256"] = MODULE.digest(path.read_bytes())
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")

    def test_official_archive_is_unchanged_and_preparation_is_idempotent(self):
        before = hashlib.sha256(self.crate.read_bytes()).hexdigest()
        patch, changed = self.prepare()
        self.assertTrue(changed)
        with patch.lock(shared=True):
            self.assertEqual(patch.verify(), patch.source)
        modified = patch.source / "src/wayland/session_lock/lock.rs"
        timestamp = modified.stat().st_mtime_ns
        with patch.lock():
            self.assertFalse(patch.prepare_locked())
        self.assertEqual(modified.stat().st_mtime_ns, timestamp)
        self.assertEqual(hashlib.sha256(self.crate.read_bytes()).hexdigest(), before)

    def test_wrong_archive_is_rejected_before_source_is_generated(self):
        fake = self.root / "wrong.crate"
        fake.write_bytes(b"not the checksum-pinned official crate")
        patch = self.patch(crate=fake)
        with patch.lock(), self.assertRaises(MODULE.PatchError):
            patch.prepare_locked()
        self.assertFalse(patch.source.exists())

    def test_cargo_offline_environment_prevents_archive_download(self):
        env = {"CARGO_HOME": str(self.root / "empty-cargo-cache"),
               "CARGO_NET_OFFLINE": "true", "LINGXI_SMITHAY_CRATE": ""}
        with mock.patch.dict(os.environ, env), mock.patch.object(MODULE.urllib.request, "urlopen") as download:
            patch = MODULE.SmithayPatch(self.root)
            with patch.lock(), self.assertRaisesRegex(MODULE.PatchError, "offline"):
                patch.prepare_locked()
            download.assert_not_called()

    def test_unreviewed_patch_edit_is_rejected(self):
        path = self.patch_dir / "session-lock.patch"
        path.write_bytes(path.read_bytes() + b"\nchanged without updating manifest\n")
        with self.assertRaisesRegex(MODULE.PatchError, "checksum"):
            self.patch()

    def test_path_escape_is_rejected_even_with_an_updated_patch_checksum(self):
        victim = self.root / "victim"
        victim.write_text("keep this file")
        self.edit_diff(lambda text: text.replace("a/src/wayland/session_lock/mod.rs", "a/../victim").replace("b/src/wayland/session_lock/mod.rs", "b/../victim"))
        with self.assertRaisesRegex(MODULE.PatchError, "source path"):
            self.patch()
        self.assertEqual(victim.read_text(), "keep this file")

    def test_apply_failure_preserves_the_previous_complete_source(self):
        old, _ = self.prepare()
        source = old.source / "src/wayland/session_lock/mod.rs"
        original = source.read_bytes()
        self.edit_diff(lambda text: text.replace(" use std::sync::atomic::{AtomicBool, Ordering};", " use this_context_does_not_exist;", 1))
        new = self.patch()
        with new.lock(), self.assertRaises(MODULE.PatchError):
            new.prepare_locked()
        self.assertEqual(source.read_bytes(), original)

    def test_result_hash_mismatch_prevents_publishing_source(self):
        self.edit_diff(lambda text: text.replace("+    Defunct,", "+    DefunctChanged,"))
        patch = self.patch()
        with patch.lock(), self.assertRaisesRegex(MODULE.PatchError, "differs"):
            patch.prepare_locked()
        self.assertFalse(patch.source.exists())

    def test_state_write_failure_restores_the_previous_complete_source(self):
        old, _ = self.prepare()
        source = old.source / "src/wayland/session_lock/lock.rs"
        original = source.read_bytes()
        old_state = old.state_path.read_bytes()
        edited = self.root / "edited"
        shutil.copytree(old.source, edited)
        (edited / "src/wayland/session_lock/lock.rs").write_bytes(original + b"\n// new reviewed patch\n")
        with old.lock():
            old.update_from(edited)
        new = self.patch()
        def write(path, data):
            if path == new.state_path:
                raise OSError("simulated state write failure")
            MODULE.SmithayPatch._atomic_write(path, data)
        with new.lock(), mock.patch.object(new, "_atomic_write", side_effect=write), self.assertRaises(OSError):
            new.prepare_locked()
        self.assertEqual(source.read_bytes(), original)
        self.assertEqual(old.state_path.read_bytes(), old_state)

    def test_generated_source_edits_are_detected_and_repaired(self):
        patch, _ = self.prepare()
        source = patch.source / "src/wayland/session_lock/lock.rs"
        good = source.read_bytes()
        source.write_bytes(good + b"\n// accidental local edit\n")
        with patch.lock(shared=True), self.assertRaisesRegex(MODULE.PatchError, "differs"):
            patch.verify()
        with patch.lock():
            self.assertTrue(patch.prepare_locked())
        self.assertEqual(source.read_bytes(), good)

    def test_extra_source_file_is_detected(self):
        patch, _ = self.prepare()
        (patch.source / "unexpected.rs").write_text("extra source")
        with patch.lock(shared=True), self.assertRaisesRegex(MODULE.PatchError, "differs"):
            patch.verify()

    def test_generated_source_symlink_cannot_escape(self):
        patch, _ = self.prepare()
        outside = self.root / "outside"
        outside.write_text("untouched")
        (patch.source / "escape").symlink_to(outside)
        with patch.lock(shared=True), self.assertRaisesRegex(MODULE.PatchError, "Symlink"):
            patch.verify()
        with patch.lock():
            patch.prepare_locked()
        self.assertEqual(outside.read_text(), "untouched")

    def test_missing_source_fails_verification(self):
        patch = self.patch()
        with patch.lock(shared=True), self.assertRaisesRegex(MODULE.PatchError, "missing"):
            patch.verify()

    def test_build_reader_blocks_source_replacement(self):
        patch, _ = self.prepare()
        started = threading.Event()
        acquired = threading.Event()
        def writer():
            started.set()
            with patch.lock():
                acquired.set()
        with patch.lock(shared=True):
            worker = threading.Thread(target=writer)
            worker.start()
            self.assertTrue(started.wait(2))
            self.assertFalse(acquired.wait(0.1))
        worker.join(2)
        self.assertFalse(worker.is_alive())
        self.assertTrue(acquired.is_set())

    def test_maintenance_command_updates_patch_and_hashes_together(self):
        patch, _ = self.prepare()
        edited = self.root / "edited"
        shutil.copytree(patch.source, edited)
        path = edited / "src/wayland/session_lock/lock.rs"
        path.write_bytes(path.read_bytes() + b"\n// reviewed maintenance change\n")
        with patch.lock():
            patch.update_from(edited)
        updated = self.patch()
        with updated.lock():
            updated.prepare_locked()
        self.assertEqual((updated.source / "src/wayland/session_lock/lock.rs").read_bytes(), path.read_bytes())
        with updated.lock(shared=True):
            updated.verify()


if __name__ == "__main__":
    unittest.main()
