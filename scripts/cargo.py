"""Prepare Smithay, then run Cargo while holding a shared source lock."""
import fcntl
from pathlib import Path
import subprocess
import sys

from smithay_patch import PatchError, SmithayPatch


def main():
    try:
        root = Path(__file__).resolve().parents[1]
        patch = SmithayPatch(root, offline="--offline" in sys.argv[1:])
        with patch.lock() as handle:
            patch.prepare_locked()
            # Other builds and the build.rs verifier can read concurrently;
            # another preparation cannot replace source while Cargo compiles it.
            fcntl.flock(handle, fcntl.LOCK_SH)
            return subprocess.call(["cargo", *sys.argv[1:]], cwd=root)
    except (PatchError, OSError, ValueError) as error:
        print("Smithay patch: " + str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
