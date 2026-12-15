# Show desktop

当前版本核对：2026-12-15 main `c46c9e5`。Super+A 是启动器，Super+D 按一次显示桌面、再按恢复。
完整功能和验收范围见 [实现状态](implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

`Super+D` toggles the current workspace's ordinary windows on all outputs.
`Super+A` opens the application launcher. Press D once to show the desktop and
again to restore; Escape has no desktop action. Holding D does not repeat it.
Panels, desktop layer surfaces and wallpapers remain visible.

D follows the Windows/KDE show-desktop convention. A is a mnemonic for Applications,
matching GNOME's application-list shortcut. Both are accessible with the left hand
on a typical QWERTY keyboard. Previous launcher bindings to Super+D should be
removed from custom configurations so they cannot override the new default.

`DesktopView` is transient compositor presentation state, separate from input
modes and window ownership. It retains a stable window ID and output ID for focus
restoration. Window layouts, floating geometry, fullscreen state and Space
mappings are preserved. `is_presented` / `presented_windows` add a visibility
filter over structural workspace visibility. Rendering, pointer hit testing,
popup ownership, window capture and frame callbacks use this filter.

Entering dismisses popup grabs, cancels input gestures/modes, deactivates the input
method, clears keyboard/pointer focus and invalidates stale activation credentials.
Returning restores the original live window, or falls back to workspace focus if
that window was destroyed. Existing layer surfaces may continue to accept input.
Hidden window capture is unavailable; output/region capture and screen sharing
show the same desktop as the screen. No wallpaper or capture protocol is duplicated.

Launching an application, Alt+Tab, selecting a workspace, mapping a new visible
window, or accepting a legitimate activation exits this state. Config reload and
output hotplug retain it. Locking remains an independent protection state and
keeps ordinary content hidden. There is no dedicated timer, animation or redraw
loop for showing the desktop.

## Commands

```sh
lingxi msg show-desktop
lingxi msg state
```

The state snapshot includes `showing_desktop`. Window `mapped` remains true while
`visible` becomes false; the preserved geometry remains available for diagnostics.
The configurable action is `show-desktop`, with no argument.

## Change wallpaper

Edit the configuration passed to the compositor's `--config` option:

```toml
[wallpaper]
path = "/home/you/Pictures/Wallpapers/car.jpg"
mode = "fill"
color = [0.15, 0.15, 0.15]
```

Saving hot reloads the configuration; replacing image contents at the same path
needs an explicit `lingxi msg reload`. Use `lingxi msg outputs` to check desired
and active paths and loading errors. See [native wallpaper](native-wallpaper.md).
The first version uses this configuration interface; an interactive picker is a
separate optional UI that can later use the same configuration/model interface.

## View pictures

An existing native Wayland browser can open a local picture immediately:

```sh
firefox /home/you/Pictures/Wallpapers/car.jpg
```

A separate native Wayland image viewer can be selected according to personal
preferences for browsing folders. The compositor does not
install a viewer or register file associations. Viewing pictures belongs to a
regular client application, while wallpaper presentation belongs to the compositor.
Personal photographs and machine-specific configuration stay outside Git.

## Validation

```sh
cargo test --workspace --locked
cargo test --locked show_desktop_gpu -- --ignored --nocapture
cargo build --release --locked --bin lingxi
python3 scripts/desktop-smoke.py --binary target/release/lingxi
```

The GPU test checks output pixels, shared capture content, zero damage for the
unchanged desktop and pixel-identical restoration. The smoke test runs a native
Alacritty on a private socket and exercises the public command, focus/geometry
restoration, wallpaper reload while showing the desktop and the final GPU image.
