# N100 stabilization milestone — 2026-11-28

Test machine: Intel N100, Arch Linux x86_64, Rust 1.100.0, existing Mesa/GBM/EGL,
Wayland, libinput and libseat libraries. No system packages were installed or
upgraded. No company laptop files or desktop configuration were changed.

Original checkout `/home/jzy/code/lingxi` remains on `39b01e2`, with the user's
existing map-time focus edits and `.bak2` files intact. Development uses branch
`codex/stabilize-n100-20261128` and a separate N100 checkout at
`/home/jzy/code/lingxi-stabilize-20261128`.

## Verified

`cargo test --locked -- --include-ignored`: **26 passed, 0 failed**, including:

- Real Wayland clients: delayed mapping into a background workspace, background
  destruction, null-buffer unmap/remap, focus on empty workspaces, moving windows,
  floating raise/visibility/retile and committed fullscreen state.
- Production input router: lock-time key releases update XKB modifiers, locked
  pointer input cannot focus clients, ordinary floating clicks do not drag,
  Super + click starts dragging, quit sets the flag checked by both manual loops.
- Lock state: protocol unlock cannot clear an internal lock; new clients cannot
  receive focus; simulated authentication failure stays locked and success restores
  focus. **These simulations do not validate the machine's real PAM password policy.**
- Algorithms: normal/dense/tiny layout bounds, leaf counts, persistent ratio updates,
  CSS diagonal Bézier, underdamped spring response, linear/zero-duration endpoints,
  animation cancellation and immediate geometry when animations are disabled.
- PAM callback malformed-count and echo-on prompt rejection; invalid configuration.
- Actual N100 GPU: GBM/EGL context on `/dev/dri/renderD128`, successful custom shader
  compilation, rendering a real wl_shm client's pixels to an offscreen framebuffer,
  reading them back, and confirming those pixels are absent from the lock scene.

This GPU test uses only the render node. It does not modeset a display, replace the
active TTY, or start a desktop session. Real monitor behavior has not been tested.

## Trial commands

From the isolated checkout:

```sh
cargo test --locked
cargo test --locked n100_offscreen_gpu -- --ignored --nocapture
cargo build --locked --release
```

In an **existing graphical desktop**, run the nested backend first:

```sh
./target/release/lingxi --winit --config test-config.toml --no-autostart
```

To assess animation feel, use `lingxi.example.toml` instead. The test configuration
disables animation intentionally so geometry and pixel tests are deterministic.
The compositor logs its socket name. Start trial applications with that exact
`WAYLAND_DISPLAY`; shortcuts and autostart already pass its own socket to children.

Only for a later physical N100 trial, from an available local TTY:

```sh
./target/release/lingxi --drm --config test-config.toml --no-autostart
```

Exit with Super + Shift + Q. Establish TTY/SSH recovery before testing input,
VT transitions, reconnects or locking. No display-manager session entry is installed.

## Remaining acceptance work

- Physical DRM output and input; real VT pause/resume (code added, not exercised);
  GPU failure/retry, disconnect/reconnect and suspend/resume.
- Multi-monitor geometry, scale/HiDPI, connector allocation and hotplug.
- Window-size animation is not yet rendered as interpolation of client content.
  Close-animation settings remain reserved because closing snapshots are absent.
- External session-lock presentation/ownership and authorized input methods;
  XWayland, screencopy/portals, IPC and config reload.
- Browser/terminal/clipboard/menu interactions and several hours of continuous use.

The first milestone supplies a tested development baseline, not niri-level desktop
completeness. Laptop deployment is deferred and requires the user's explicit final
confirmation plus an Ubuntu 24.04-compatible build.

## Reproducibility

Source hashes were compared across hosts. Their clocks differ, so source transfers
use N100's extraction time (`tar -m`) to avoid Cargo treating updated files as older
than previous build artifacts. The original review snapshot is unchanged.
