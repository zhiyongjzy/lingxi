"""Prepare or verify the checksum-pinned official crate plus reviewed patch."""
import argparse
import json
from pathlib import Path
import sys

from smithay_patch import PatchError, SmithayPatch


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--crate", type=Path, help="Existing original smithay-0.7.0.crate")
    operation = parser.add_mutually_exclusive_group()
    operation.add_argument("--verify", action="store_true", help="Read-only source verification")
    operation.add_argument("--update-from", type=Path, help="Maintain the diff from an edited source copy")
    args = parser.parse_args()
    try:
        patch = SmithayPatch(Path(__file__).resolve().parents[1], offline=args.offline, crate=args.crate)
        with patch.lock(shared=args.verify):
            if args.verify:
                patch.verify()
            elif args.update_from:
                patch.update_from(args.update_from)
            else:
                patch.prepare_locked()
        if not args.verify:
            print(json.dumps({"source": str(patch.source), "crate": "smithay 0.7.0", "patch": str(patch.patch_files[0])}))
        return 0
    except (PatchError, OSError, ValueError) as error:
        print("Smithay patch: " + str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
