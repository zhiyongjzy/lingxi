"""Verified, reproducible generation of Lingxi's patched Smithay 0.7.0 source.

Cargo's path override is intentionally mandatory: a missing preparation step
must fail, rather than silently compile the unpatched registry implementation.
Only generated files under .build-deps are replaced; Cargo's cache is read only.
"""
import contextlib
import difflib
import fcntl
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request


VERSION = "0.7.0"
PACKAGE = "smithay-" + VERSION
ORDERED_FILES = (
    "src/wayland/session_lock/mod.rs",
    "src/wayland/session_lock/lock.rs",
    "src/wayland/session_lock/surface.rs",
)
FILES = set(ORDERED_FILES)


class PatchError(RuntimeError):
    pass


def digest(data):
    return hashlib.sha256(data).hexdigest()


class SmithayPatch:
    def __init__(self, root, *, offline=False, crate=None):
        self.root = Path(root).resolve()
        self.patch_dir = self.root / "patches" / PACKAGE
        self.manifest_path = self.patch_dir / "manifest.json"
        raw = self.manifest_path.read_bytes()
        self.manifest = json.loads(raw)
        if not isinstance(self.manifest, dict):
            raise PatchError("Invalid patch manifest")
        self.cache = self.root / ".build-deps"
        self.source = self.cache / PACKAGE
        self.archive_path = self.cache / "downloads" / (PACKAGE + ".crate")
        self.state_path = self.cache / (PACKAGE + ".state.json")
        self.offline = offline or os.environ.get("CARGO_NET_OFFLINE", "").lower() in {"true", "1"}
        supplied = crate or os.environ.get("LINGXI_SMITHAY_CRATE")
        self.supplied_crate = Path(supplied).expanduser() if supplied else None
        expected = self.manifest.get("crate", {})
        if not isinstance(expected, dict) or not isinstance(self.manifest.get("patched_files"), dict):
            raise PatchError("Invalid crate or source manifest")
        if (self.manifest.get("schema") != 1 or expected.get("name") != "smithay"
                or expected.get("version") != VERSION
                or set(self.manifest.get("patched_files", {})) != FILES):
            raise PatchError("Unsupported Smithay patch manifest")
        hashes = [expected.get("sha256"), *self.manifest["patched_files"].values()]
        if any(not isinstance(h, str) or not re.fullmatch(r"[0-9a-f]{64}", h) for h in hashes):
            raise PatchError("Invalid source checksum in patch manifest")
        if expected.get("url") != "https://static.crates.io/crates/smithay/" + PACKAGE + ".crate":
            raise PatchError("Unexpected crate download URL")
        self.patch_files = []
        touched = set()
        for entry in self.manifest.get("patches", []):
            if not isinstance(entry, dict):
                raise PatchError("Invalid patch entry")
            name = entry.get("file", "")
            if not re.fullmatch(r"[A-Za-z0-9_-]+\.patch", name):
                raise PatchError("Invalid patch filename")
            patch = self.patch_dir / name
            data = patch.read_bytes()
            if digest(data) != entry.get("sha256"):
                raise PatchError("Patch checksum mismatch: " + name)
            old = [line[6:] for line in data.decode().splitlines() if line.startswith("--- a/")]
            new = [line[6:] for line in data.decode().splitlines() if line.startswith("+++ b/")]
            headers = [line for line in data.decode().splitlines() if line.startswith(("--- ", "+++ "))]
            if not old or old != new or len(headers) != 2 * len(old) or not set(old) <= FILES:
                raise PatchError("Patch contains an unexpected source path")
            touched.update(old)
            self.patch_files.append(patch)
        if touched != FILES:
            raise PatchError("Patch series must cover the three reviewed session-lock files")
        self.fingerprint = digest(raw)

    def _safe_cache(self):
        for path in (self.cache, self.source, self.archive_path.parent, self.archive_path,
                     self.state_path, self.cache / ".smithay.lock"):
            if path.is_symlink():
                raise PatchError("Generated dependency path is a symlink: " + str(path))
        for path in (self.cache, self.source, self.archive_path.parent):
            if path.exists() and not path.is_dir():
                raise PatchError("Generated dependency directory is not a directory: " + str(path))

    @contextlib.contextmanager
    def lock(self, *, shared=False):
        self._safe_cache()
        self.cache.mkdir(mode=0o700, parents=True, exist_ok=True)
        with (self.cache / ".smithay.lock").open("a+b") as handle:
            fcntl.flock(handle, fcntl.LOCK_SH if shared else fcntl.LOCK_EX)
            try:
                yield handle
            finally:
                fcntl.flock(handle, fcntl.LOCK_UN)

    def _archive(self, *, preparing):
        self._safe_cache()
        expected = self.manifest["crate"]["sha256"]
        if self.supplied_crate:
            if not self.supplied_crate.is_file() or digest(self.supplied_crate.read_bytes()) != expected:
                raise PatchError("Supplied crate does not match the official 0.7.0 checksum")
            chosen = self.supplied_crate
        elif self.archive_path.exists():
            if digest(self.archive_path.read_bytes()) != expected:
                raise PatchError("Generated crate archive is corrupt: " + str(self.archive_path))
            chosen = self.archive_path
        else:
            cargo_home = Path(os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")))
            chosen = next((p for p in (cargo_home / "registry/cache").glob("*/" + PACKAGE + ".crate")
                           if digest(p.read_bytes()) == expected), None)
        if chosen is None:
            if not preparing or self.offline:
                raise PatchError("Verified Smithay crate is unavailable offline; set LINGXI_SMITHAY_CRATE")
            request = urllib.request.Request(self.manifest["crate"]["url"], headers={
                "User-Agent": "lingxi-smithay-patch/1.0",
            })
            with urllib.request.urlopen(request, timeout=30) as response:
                data = response.read(8 * 1024 * 1024 + 1)
            if len(data) > 8 * 1024 * 1024 or digest(data) != expected:
                raise PatchError("Downloaded crate checksum mismatch")
        else:
            data = chosen.read_bytes()
        if preparing and (chosen is None or chosen != self.archive_path):
            self.archive_path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            self._atomic_write(self.archive_path, data)
            return self.archive_path
        return chosen

    @staticmethod
    def _atomic_write(path, data):
        fd, temporary = tempfile.mkstemp(prefix=".write-", dir=path.parent)
        temporary = Path(temporary)
        try:
            with os.fdopen(fd, "wb") as stream:
                stream.write(data)
                stream.flush()
                os.fsync(stream.fileno())
            os.replace(temporary, path)
        finally:
            temporary.unlink(missing_ok=True)

    def _base_files(self, archive_path):
        files = {}
        with tarfile.open(archive_path, "r:gz") as archive:
            for member in archive.getmembers():
                path = PurePosixPath(member.name)
                if (path.is_absolute() or ".." in path.parts or not path.parts
                        or path.parts[0] != PACKAGE or not (member.isdir() or member.isfile())):
                    raise PatchError("Unsafe entry in original crate archive")
                if member.isfile():
                    relative = str(PurePosixPath(*path.parts[1:]))
                    if relative in files:
                        raise PatchError("Duplicate file in crate archive")
                    files[relative] = (archive.extractfile(member).read(), member.mode & 0o755)
        if not FILES <= files.keys():
            raise PatchError("Crate archive lacks the session-lock source")
        return files

    def _expected_hashes(self, base):
        expected = {p: digest(data) for p, (data, _) in base.items()}
        expected.update(self.manifest["patched_files"])
        return expected

    @staticmethod
    def _verify_tree(source, expected):
        if not source.is_dir() or source.is_symlink():
            raise PatchError("Patched Smithay source is missing")
        actual = {}
        for path in source.rglob("*"):
            if path.is_symlink():
                raise PatchError("Symlink inside generated Smithay source")
            if path.is_file():
                actual[str(path.relative_to(source))] = digest(path.read_bytes())
        if actual != expected:
            changed = sorted(p for p in actual.keys() | expected.keys() if actual.get(p) != expected.get(p))
            raise PatchError("Generated Smithay source differs from the reviewed patch: " + ", ".join(changed[:5]))

    def verify(self):
        base = self._base_files(self._archive(preparing=False))
        self._verify_tree(self.source, self._expected_hashes(base))
        try:
            state = json.loads(self.state_path.read_text())
        except (OSError, ValueError) as error:
            raise PatchError("Preparation state is missing; run scripts/prepare-smithay.py") from error
        if state.get("fingerprint") != self.fingerprint:
            raise PatchError("Preparation state is stale; run scripts/prepare-smithay.py")
        return self.source

    def prepare_locked(self):
        """Called with the dependency lock held exclusively."""
        base = self._base_files(self._archive(preparing=True))
        expected = self._expected_hashes(base)
        try:
            self._verify_tree(self.source, expected)
            changed = False
        except PatchError:
            changed = True
        state = json.dumps({"fingerprint": self.fingerprint, "crate_sha256": self.manifest["crate"]["sha256"]}, indent=2).encode() + b"\n"
        if not changed and self.state_path.is_file() and self.state_path.read_bytes() == state:
            return False
        # A new patch fingerprint must be tested against the original archive,
        # even when an existing generated tree already has the expected bytes.
        # Otherwise a broken patch could work only with a warm local cache.
        patch_tool = shutil.which("patch")
        if not patch_tool:
            raise PatchError("GNU patch is required in the existing build environment")
        staging = Path(tempfile.mkdtemp(prefix=".smithay-stage-", dir=self.cache))
        backup = None
        published = False
        try:
            for relative, (data, mode) in base.items():
                path = staging / relative
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
                path.chmod(mode)
            for patch in self.patch_files:
                command = [patch_tool, "-p1", "--fuzz=0", "--batch", "--forward",
                           "--no-backup-if-mismatch", "--reject-file=-", "--input", str(patch)]
                result = subprocess.run(command, cwd=staging, capture_output=True, text=True)
                if result.returncode:
                    raise PatchError("Cannot apply reviewed patch:\n" + result.stdout + result.stderr)
            self._verify_tree(staging, expected)
            if self.source.exists():
                backup = Path(tempfile.mkdtemp(prefix=".smithay-old-", dir=self.cache))
                backup.rmdir()
                self.source.rename(backup)
            try:
                staging.rename(self.source)
                published = True
                self._atomic_write(self.state_path, state)
            except BaseException:
                if published:
                    shutil.rmtree(self.source)
                if backup:
                    backup.rename(self.source)
                    backup = None
                raise
        finally:
            if staging.exists():
                shutil.rmtree(staging)
            if backup and backup.exists():
                shutil.rmtree(backup)
        return True

    def update_from(self, source):
        """Explicit maintenance command; never used during a normal build."""
        source = Path(source).resolve()
        base = self._base_files(self._archive(preparing=True))
        expected = {p: digest(data) for p, (data, _) in base.items()}
        updated = {p: (source / p).read_bytes() for p in FILES}
        expected.update({p: digest(data) for p, data in updated.items()})
        self._verify_tree(source, expected)
        if len(self.patch_files) != 1:
            raise PatchError("Update helper expects one consolidated patch")
        lines = []
        for path in ORDERED_FILES:
            old = base[path][0]
            new = updated[path]
            if not new.endswith(b"\n") or old == new:
                raise PatchError("Maintain all three reviewed files with final newlines")
            lines.extend(difflib.unified_diff(old.decode().splitlines(keepends=True), new.decode().splitlines(keepends=True), fromfile="a/" + path, tofile="b/" + path, n=3))
        data = "".join(lines).encode()
        manifest = dict(self.manifest)
        manifest["patches"] = [{"file": self.patch_files[0].name, "sha256": digest(data)}]
        manifest["patched_files"] = {p: digest(updated[p]) for p in ORDERED_FILES}
        self._atomic_write(self.patch_files[0], data)
        self._atomic_write(self.manifest_path, json.dumps(manifest, indent=2).encode() + b"\n")
