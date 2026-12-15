# Native static wallpapers

当前版本核对：2026-12-15 main `c46c9e5`。静态壁纸、每屏覆盖与原生锁屏复用已实现，个人图片不进入 Git。
完整功能和验收范围见 [实现状态](implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

Wallpapers are output background content, independent of workspaces, window
management and input. Output rules use the existing connector/backend-key match.
The shared scene draws native wallpapers below Background layer surfaces and
above an opaque fallback. Output/region capture and screen sharing therefore see
the same background; window capture and locked scenes do not include it.

Configuration owns desired paths/styles. A lazy, single background worker opens
regular files, checks signatures and decodes PNG/JPEG into premultiplied RGBA.
Pending jobs and results are coalesced by path and generation. Only the main loop
accepts results. No filesystem operations or decoding run on the render thread.
The worker wakes the existing event loop only when a result is ready; no wallpaper
timer, watcher, shell command or external wallpaper process is used.

Output bindings retain the last working decoded asset. GPU textures belong to a
renderer-context cache, shared across outputs. A candidate becomes active only
after successful upload. Errors retain the previous image, or use the fallback
if none exists. Superseded generations cannot become active. Retained CPU data
can rebuild textures after context replacement. Stable element identities avoid
damage for unchanged images. Crop/scale happen on the GPU, without per-output
CPU resizing.

Limits: at most 8 distinct desired paths; compressed files at most 32 MiB;
dimensions at most 16384; decoded images at most 128 MiB each; retained decoded
data at most 256 MiB total, including candidates and in-flight data. One decoder
may use additional bounded working memory. GPU caches retain only active or
candidate assets. Failed uploads retry on explicit reload or context replacement.

Paths must be absolute. Reload rechecks file identity, size, nanosecond mtime and
ctime in the worker, so normal same-path overwrites are detected. Unchanged files
reuse decoded assets and textures. A file changed during a read is rejected;
another explicit reload retries. There is no automatic file watcher in this version.

No animated images, transition effects, GUI picker or private sample photographs
are included. Tests generate their own images. Personal test images and machine
configuration live outside Git.

## Configuration

```toml
[wallpaper]
path = "/home/you/Pictures/wallpaper.jpg"
mode = "fill"
color = [0.15, 0.15, 0.15]

[[outputs]]
name = "HDMI-A-1"
[outputs.wallpaper]
mode = "fit"

[[outputs]]
name = "DP-1"
[outputs.wallpaper]
path = "/home/you/Pictures/second.png"

[[outputs]]
name = "DP-2"
[outputs.wallpaper]
enabled = false
```

Every omitted per-output field inherits the global value. `enabled = false`
disables the image while retaining the fallback color. With no path configured,
the background is a solid color. Paths are absolute, without shell/tilde expansion.

| Mode | Appearance |
| --- | --- |
| `fill` (default) | Keep aspect ratio, center and crop to fill the screen |
| `fit` | Keep the entire image visible; center with colored margins |
| `center` | Original physical pixels, centered; crop if larger than the screen |
| `stretch` | Stretch independently in both directions to fill the screen |

The existing configuration watcher reloads changed settings. After replacing an
image at the same path, request `lingxi msg reload` explicitly. `lingxi msg outputs`
shows each output's `wallpaper.desired_path`, `active_path`, `active_size`,
`loading` and `last_error`. The compositor's environment exports `LINGXI_SOCKET`;
for a different SSH session, supply `--socket PATH` for the intended instance.

## Validation

Run builds and tests on the development machine, in the isolated worktree:

```sh
cargo test --workspace --locked
cargo test --locked native_wallpaper_gpu -- --ignored --nocapture
cargo build --release --locked
python3 scripts/wallpaper-smoke.py --binary target/release/lingxi
```

The GPU test uses `LINGXI_TEST_RENDER_NODE` or `/dev/dri/renderD128`. It checks
all modes, premultiplied transparency, fractional scale, negative desktop origins,
rotations, zero damage on an unchanged scene, output capture, workspace stability,
window capture exclusion, native lock wallpaper dimming and opaque coverage, and context re-upload.
The smoke script generates its own temporary fixtures; optional `--image PATH`
tests an existing private JPEG/PNG without adding it to the repository. Artifacts
are outside Git. Do not use `git add .` to include personal images or runtime configs.
