# N100 stabilization milestones — 2026-11-28 / 2026-11-30

Test machine: Intel N100, Arch Linux x86_64, Rust 1.100.0, existing Mesa/GBM/EGL,
Wayland, libinput and libseat libraries. No system packages were installed or
upgraded. No company laptop files or desktop configuration were changed.

Original checkout `/home/jzy/code/lingxi` remains on `39b01e2`, with the user's
existing map-time focus edits and `.bak2` files intact. Development uses branch
`codex/stabilize-n100-20261128` and a separate N100 checkout at
`/home/jzy/code/lingxi-stabilize-20261128`.

## Verified

`cargo test --locked -- --include-ignored`: **39 passed, 0 failed**, including:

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
- Stable WindowId across unmap/remap and fresh IDs after destruction; mapping out
  of creation order; moving floating metadata and replacing target fullscreen intent.
- Thirty cycles of cross-workspace map/unmap/remap/floating/move/destruction, with
  model invariants checked at every dispatch boundary.
- Layer-shell reservations and restoration, exclusive layer focus, XDG activation,
  immediate floating moves during animation and one-pixel geometry updates.
- CLI option validation; strict configuration keys, actions, ranges and duplicate binds.
- Actual N100 GPU: GBM/EGL context on `/dev/dri/renderD128`, successful custom shader
  compilation, rendering a real wl_shm client's pixels to an offscreen framebuffer,
  reading them back, and confirming those pixels are absent from the lock scene.
  A repeated unchanged normal or locked scene produces no GPU output damage.

Clippy correctness and suspicious-use checks pass:

```sh
cargo clippy --locked --all-targets -- -D clippy::correctness -D clippy::suspicious
```

Clippy still reports style suggestions, such as collapsing nested conditionals;
these checks do not claim that every advisory style lint is resolved.

This GPU test uses only the render node. It does not modeset a display, replace the
active TTY, or start a desktop session. Real monitor behavior has not been tested.

## Real native applications

Firefox and Alacritty ran together against the headless backend for 30 seconds,
with separate runtime/config/cache directories and a fresh Firefox profile in
offline mode. Both clients remained mapped until capture. The test saved PPM/PNG,
logs and a machine-readable result, then stopped only its own process groups.

The corrected debug-build run in `/tmp/lingxi-smoke-liv1gx33` reported 1,816 loop
iterations and 66 damaged frames, with sampled compositor RSS around 124 MiB.
The static Firefox page and terminal text were inspected in the screenshot.
These numbers describe this short, mostly idle test; they are not a desktop
performance benchmark or a result for physical monitors.

Final release validation for source commit `8250c43` also passed. The 30-second
run in `/tmp/lingxi-smoke-p5h84epq` kept both clients mapped, produced 1,839 loop
iterations and 70 damaged frames, and sampled compositor RSS at 115,352 KiB
(about 113 MiB). Its screenshot was inspected after export to PNG. Version/help,
example-config checking, invalid-duration and missing-config exit paths passed.

Release binary: `target/release/lingxi`, 9,128,112 bytes.
SHA-256: `93baa5f7f4d00e99eafc9e39c706b44553fe5df096d890fdc7601c8c8ba45aea`.

## Trial commands

From the isolated checkout:

```sh
cargo test --locked
cargo test --locked n100_offscreen_gpu -- --ignored --nocapture
cargo build --locked --release
./target/release/lingxi --check-config --config lingxi.example.toml
python3 scripts/headless-smoke.py --seconds 30
```

The smoke script needs the already installed `firefox` and `alacritty`. It creates
its own artifact directory and prints its location. To choose a new directory:

```sh
python3 scripts/headless-smoke.py --artifact-dir /tmp/lingxi-my-trial --seconds 30
```

For a bare compositor capture, without launching applications:

```sh
./target/release/lingxi --headless --config test-config.toml --exit-after 10 --snapshot /tmp/lingxi.ppm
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

See [ARCHITECTURE.md](ARCHITECTURE.md) for the current model. Configuration parsing
now rejects unknown fields and invalid bindings rather than silently ignoring
them. Remove obsolete `layout.default_layout` and `layout.master_ratio` keys from
old configurations; the updated example is validated by tests. An invalid existing
default configuration now exits with an error instead of silently replacing the
user's key bindings with defaults.

## Reproducibility

Source hashes were compared across hosts. Their clocks differ, so source transfers
use N100's extraction time (`tar -m`) to avoid Cargo treating updated files as older
than previous build artifacts. The original review snapshot is unchanged.
The final integrity check matched all 16 original Rust source files against the
initial snapshot; the original checkout still points to `39b01e2`.
