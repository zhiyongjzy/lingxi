#!/usr/bin/env python3
"""Stage Lingxi capture configuration. Writes only the explicitly selected directory."""
import argparse
import json
from pathlib import Path
import re
import shlex
import shutil
import tomllib


def main():
    root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base-config", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, default=root / ".runtime-deps/capture-config")
    parser.add_argument("--editor", type=Path, default=root / "target/release/lingxi-screenshot")
    parser.add_argument("--runtime-prefix", type=Path, default=root / ".runtime-deps/prefix")
    args = parser.parse_args()
    prefix, output, editor = args.runtime_prefix.resolve(), args.output_dir.resolve(), args.editor.resolve()
    backend, frontend = prefix / "libexec/xdg-desktop-portal-wlr", prefix / "usr/lib/xdg-desktop-portal"
    for binary in [editor, backend, frontend]:
        if not binary.is_file():
            raise RuntimeError("Build/prepare the runtime first: " + str(binary))
    text = args.base_config.read_text()
    tomllib.loads(text)
    text = re.sub(r"(?ms)^\[capture\]\s*\n.*?(?=^\[|\Z)", "", text)
    text += "\n[capture]\ntrusted_executables = [" + json.dumps(str(backend)) + "]\neditor = [" + json.dumps(str(editor)) + "]\n"
    parsed = tomllib.loads(text)
    assert parsed["capture"]["trusted_executables"] == [str(backend)]
    output.mkdir(mode=0o700, parents=True, exist_ok=True)
    (output / "lingxi.toml").write_text(text)
    (output / "wlr.ini").write_text("[screencast]\nchooser_type=dmenu\nchooser_cmd=" + shlex.join([str(editor), "--choose-source"]) + "\nmax_fps=60\n")
    definitions = output / "portals"
    definitions.mkdir(exist_ok=True)
    shutil.copy(prefix / "share/xdg-desktop-portal/portals/wlr.portal", definitions)
    # Reuse installed general-purpose GTK portals when available; ScreenCast is explicit.
    for directory in [Path("/usr/share/xdg-desktop-portal/portals"), prefix / "usr/share/xdg-desktop-portal/portals"]:
        if (directory / "gtk.portal").is_file():
            shutil.copy(directory / "gtk.portal", definitions)
            break
    (definitions / "lingxi-portals.conf").write_text("[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.ScreenCast=wlr\n")
    (output / "services.json").write_text(json.dumps({"prefix": str(prefix), "backend": str(backend), "frontend": str(frontend), "wlr_config": str(output / "wlr.ini"), "definitions": str(definitions)}, indent=2) + "\n")
    print("Prepared config:", output / "lingxi.toml")
    print("Start Lingxi manually with this config; then run capture-services.py in its terminal.")


if __name__ == "__main__":
    main()
