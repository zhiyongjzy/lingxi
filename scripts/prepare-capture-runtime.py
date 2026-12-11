#!/usr/bin/env python3
"""Prepare an isolated Arch capture runtime. No system package/config changes.

Run on the build/test machine. The compositor itself only requires Cargo and its
normal system libraries; this helper prepares optional ScreenCast services.
"""
import json
import os
from pathlib import Path
import subprocess
import tarfile
import urllib.request
import urllib.error

ROOT = Path(__file__).resolve().parents[1]
RUNTIME = ROOT / ".runtime-deps"
PACKAGES = RUNTIME / "packages"
PREFIX = RUNTIME / "prefix"


def download(url, destination):
    if destination.exists():
        return
    request = urllib.request.Request(url, headers={"User-Agent": "Lingxi-capture-runtime"})
    with urllib.request.urlopen(request, timeout=40) as response:
        data = response.read(100_000_001)
    if len(data) > 100_000_000:
        raise RuntimeError("Download exceeds size limit")
    destination.write_bytes(data)


def package(name):
    manifest = PACKAGES / (name + ".json")
    if not manifest.exists():
        for repo, arch in [("extra", "x86_64"), ("extra", "any"), ("core", "x86_64"), ("core", "any")]:
            try:
                download(f"https://archlinux.org/packages/{repo}/{arch}/{name}/json/", manifest)
                break
            except urllib.error.HTTPError as error:
                if error.code != 404:
                    raise
        else:
            raise RuntimeError("Package not found: " + name)
    meta = json.loads(manifest.read_text())
    archive = PACKAGES / meta["filename"]
    download("https://geo.mirror.pkgbuild.com/" + meta["repo"] + "/os/x86_64/" + archive.name, archive)
    # Official packages contain only relative /usr paths and package metadata.
    names = subprocess.check_output(["tar", "-tf", str(archive)], text=True).splitlines()
    if any(Path(n).is_absolute() or ".." in Path(n).parts for n in names):
        raise RuntimeError("Unsafe package path")
    subprocess.run(["tar", "-xf", str(archive), "-C", str(PREFIX)], check=True)
    print(name, meta["pkgver"], flush=True)


def main():
    PACKAGES.mkdir(parents=True, exist_ok=True)
    PREFIX.mkdir(parents=True, exist_ok=True)
    for name in ["meson", "ninja", "wayland-protocols", "libinih", "xdg-desktop-portal", "lua", "libwireplumber", "wireplumber"]:
        package(name)
    env = os.environ.copy()
    env["PATH"] = str(PREFIX / "usr/bin") + os.pathsep + env["PATH"]
    env["PYTHONPATH"] = os.pathsep.join(str(p) for p in PREFIX.glob("usr/lib/python*/site-packages"))
    env["LD_LIBRARY_PATH"] = str(PREFIX / "usr/lib")
    # Only extracted .pc files get a private prefix; system dependencies retain theirs.
    pcdir = RUNTIME / "pkgconfig"
    pcdir.mkdir(exist_ok=True)
    for pc in PREFIX.glob("usr/**/pkgconfig/*.pc"):
        (pcdir / pc.name).write_text(pc.read_text().replace("prefix=/usr", "prefix=" + str(PREFIX / "usr")))
    env["PKG_CONFIG_PATH"] = str(pcdir)
    # Frontend runtime dependencies that may be absent on minimal installations.
    aliases = {"libjson-glib-1.0.so.0": "json-glib", "libfuse3.so.4": "fuse3", "libfuse3.so.3": "fuse3", "libflatpak.so.0": "flatpak", "libgusb.so.2": "libgusb", "libportal.so.1": "libportal"}
    frontend = PREFIX / "usr/lib/xdg-desktop-portal"
    for _ in range(3):
        output = subprocess.check_output(["ldd", str(frontend)], env=env, text=True)
        missing = [line.split()[0] for line in output.splitlines() if "not found" in line]
        if not missing:
            break
        for library in missing:
            if library not in aliases:
                raise RuntimeError("Missing library: " + library)
            package(aliases[library])
    else:
        raise RuntimeError("Unresolved Portal runtime dependencies")
    source_archive = PACKAGES / "xdg-desktop-portal-wlr-v0.9.0.tar.gz"
    download("https://api.github.com/repos/emersion/xdg-desktop-portal-wlr/tarball/v0.9.0", source_archive)
    sources = RUNTIME / "sources"
    sources.mkdir(exist_ok=True)
    with tarfile.open(source_archive) as archive:
        archive.extractall(sources, filter="data")
    source = next(sources.glob("emersion-xdg-desktop-portal-wlr-*"))
    build = RUNTIME / "wlr-build"
    if not (build / "build.ninja").exists():
        subprocess.run([str(PREFIX / "usr/bin/meson"), "setup", str(build), str(source), "--prefix=" + str(PREFIX), "--libexecdir=libexec", "-Dman-pages=disabled", "-Dsystemd=disabled", "-Dsd-bus-provider=libsystemd"], env=env, check=True)
    subprocess.run([str(PREFIX / "usr/bin/meson"), "compile", "-C", str(build), "-j", "2"], env=env, check=True)
    subprocess.run([str(PREFIX / "usr/bin/meson"), "install", "-C", str(build)], env=env, check=True)
    (RUNTIME / "environment.json").write_text(json.dumps({k: env[k] for k in ["PATH", "PYTHONPATH", "LD_LIBRARY_PATH", "PKG_CONFIG_PATH"]}, indent=2) + "\n")
    print("Prepared:", PREFIX / "libexec/xdg-desktop-portal-wlr", flush=True)


if __name__ == "__main__":
    main()
