# Runtime configuration and control architecture

当前版本核对：2026-12-16。IPC、配置热重载与完整输出规则已实现，静止窗口的装饰配置变化参与损伤跟踪；授权白名单修改需要重启。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

Based on `cfc85a7`, developed in `codex/runtime-config-20261204`. The compositor
main loop remains the sole owner of window, workspace, input and display state.
This change adds three related capabilities: queries over IPC, reliable config
reload, and persistent display configuration. It does not start a second window
manager, replace system graphics libraries, or restart a user's desktop.

## Ownership and event flow

```mermaid
flowchart TD
  CLI[lingxi msg / private Unix socket] --> IO[Bounded nonblocking I/O worker]
  File[Config parent directory / inotify] --> IO
  IO --> Parsed[Read regular bounded file / parse and compile]
  Parsed --> Channel[Calloop command channel]
  Keys[Existing shortcut actions] --> Commands[Typed command entry]
  Channel --> Commands
  Commands --> Snapshot[Consistent read-only state snapshot]
  Commands --> Prepare[Validate complete reload / output capabilities]
  Prepare --> Backend[Backend resource preparation]
  Backend --> Apply[Apply committed config and logical output topology]
  Apply --> Model[Existing WindowPolicy / workspaces / input / renderer]
  Snapshot --> IO
  Apply --> IO
```

IPC has a versioned JSON envelope and uses a per-instance socket in
XDG_RUNTIME_DIR, owned by the current UID and only accessible to that UID.
Child processes receive LINGXI_SOCKET; an SSH client can use `--socket PATH`.
Queries include windows (stable ID, app ID/title, parent, workspace, output,
mapping/visibility/floating/fullscreen/maximized/focus), workspaces, outputs,
focused window and reload status. Raw Wayland object IDs are not control IDs.

The worker owns listener/client sockets, inotify and wake/stop descriptors.
Reads/writes are nonblocking and bounded, with per-client deadlines and a bound
on connection/request queues. Slow or malformed clients cannot block the main
loop or grow buffers without bound. Calloop only wakes for actual commands;
neither IPC nor configuration watching introduces an idle polling timer.
The worker performs filesystem reads and TOML parsing. Replies are sent after
the main loop has actually accepted/rejected a complete candidate.

## Config reload transaction

The selected startup configuration path is retained separately from values.
Watching its parent directory covers writes and editor rename-over saves;
deletion/invalid/incomplete files leave the active configuration intact.
Explicit reload uses that same path. Input-method, clipboard and capture
executable authorization are startup settings; changing them at runtime is
rejected before touching state. Lock settings cannot change while locked;
the removed experimental lock switch is no longer a valid configuration field. Backend/session/autostart command-line choices
are preserved and cannot be changed by reloading TOML.

Validation and binding compilation happen before application. The backend
validates requested modes against current display capabilities. A failed
candidate leaves config, bindings, layout, output state and revision unchanged;
reload status records the error. Accepted candidates apply to all workspaces,
including hidden ones, and increment a revision. No application is launched
merely because the configuration is reloaded.

Changing gaps or default split ratio updates tree defaults, not existing split
nodes or stable window identity. Floating geometry/focus ownership survive.
Changed input settings cancel repeats/active gestures safely while preserving
the consumed press/release bookkeeping. Cursor style cache is invalidated only
when relevant settings change. Decoration caches already compare current style.
Disabling animations snaps to the existing target without destroying windows.

### Decoration damage

`general.border_size` sets the solid outside border width in logical pixels;
zero disables borders and focus glow. Active/inactive windows use their
respective configured border colors. Fullscreen windows have no border, and
these settings do not resize client content or change layout ownership.

Borders keep per-window/output identities and advance their commit only when
the effective width, color or focus style changes. Root surfaces keep one commit
namespace across rounding changes, including transitions through zero. A bounded
history translates decoration commits to client commits, retaining partial
client damage when the clip style is unchanged. Changed or expired clip state
damages the root surface. Window capture uses a separate history through the
same implementation. Accepted decoration-only reloads therefore redraw static
windows without resetting every output's damage tracker; identical styles have
no damage.

```sh
cargo test --locked decoration_gpu -- --ignored --test-threads=1
```

These regression tests use an existing GPU render node without acquiring a
physical output or input seat. They check actual pixels, hot reload, focus
stacking, window capture and zero damage on repeated scenes.

## Outputs: desired rules, resolved topology and resources

TOML output rules match connector names or the backend's stable output key. They
contain enablement, an offered mode (resolution and optional exact refresh),
scale, transform and optional desktop-logical position. Unknown/not-connected
names are valid so a laptop docking profile can be loaded before plugging in.
Duplicate/ambiguous rules, invalid scales, unsupported connected modes and
overlapping explicit outputs are reported rather than applied halfway.

The common output planner consumes capability snapshots and produces a complete
resolved topology. Scaled/transformed logical sizes determine placement; an
unspecified position places displays deterministically to the right. Negative
origins and independent refresh rates remain supported. No GPU vendor is
identified by name, and physical dimensions are not assumed to be reliable.

Position/scale/transform-only updates retain KMS surfaces and existing output
objects, update the logical topology, recover floating positions and invalidate
only affected display damage state. Mode/enablement changes require backend
resource preparation. Resolve the enabled subset before assigning compatible
CRTCs, and retain complete connected capability information even for displays
that cannot currently obtain a CRTC. Mode rates are calculated from modeline
clock/totals and scan flags in millihertz; integer `vrefresh()` would lose 59.94 Hz.

Resource allocation and libinput device resume both complete before publishing
any candidate output objects. A same-CRTC transition needs the old surface
released, so mode failures rebuild the previous ScanoutPlan and logical geometry.
If restoring hardware/input also fails (for example, the display was physically
unplugged or seat access disappeared), keep the old configuration/revision,
withdraw invalid outputs, and enter the existing recovery/backoff path. IPC
reports recovery pending. Physical hardware generations cannot be promised to
remain available merely because configuration parsing was transactional.
Hotplug/VT recovery uses the same desired rules, while disappeared devices retain
the existing window migration rules. A rule for a newly attached display with an
unavailable mode uses an explicitly reported preferred-mode fallback so another
display is not disabled by a bad future docking rule.

Nested/headless backends expose the modes their host/offscreen framebuffer offers;
they reject a different unavailable mode before applying values. Use headless
`--size` to create another offscreen capability at startup. Position/scale/rotation
and enable/disable remain reloadable through the common logical output planner.

wl_output, xdg-output, wl_surface preferred buffer scale/transform and
fractional-scale-v1 are kept consistent for toplevels, subsurfaces, popups,
layers, cursors and input-method surfaces. Announcing a fractional-scale global
alone is insufficient: each surface needs the preferred scale for its owner.
The SDK default compositor global is v5, so this implementation explicitly uses
`CompositorState::new_v6` and sends preferences on role/commit/ownership changes.
Creating fractional-scale objects after mapping also receives the correct scale.
Nested framebuffer flip correction is removed from client buffer preferences.

## Verification boundary

Use real isolated Wayland clients and virtual outputs for transactions, window
identity/layout preservation, key release pairing and scale notifications.
Exercise actual IPC sockets (malformed/slow clients, concurrent queries,
reload failure/success, atomic file replacement and cleanup) in an isolated
runtime directory, plus GPU pixel/coordinate regressions and existing Feibai
tests on N100. Physical mode changes, dual displays and NVIDIA behavior remain
explicit later acceptance steps. Compile only in the existing N100 environment;
do not install a compiler or compositor packages on the company laptop.

## 使用

在灵犀内启动的终端会得到本实例的 `LINGXI_SOCKET`。SSH 下需要明确指定日志中
`Lingxi control IPC ready` 所列的 socket，避免连接到别的会话。

N100 使用 fish 时，也可只在当前 SSH 终端设置环境变量：

```fish
set -gx LINGXI_SOCKET /run/user/1000/lingxi-PID-NONCE.sock
./target/release/lingxi msg config
./target/release/lingxi msg windows
```

路径须换成当前实例启动日志中的实际值。重启后路径变化，不用 universal 变量
持久化这个临时 socket；通过 Super+Enter 直接在灵犀里启动的终端会自动继承。

```sh
lingxi msg --json state
lingxi msg --json windows
lingxi msg --json outputs
lingxi msg config
lingxi msg reload
# SSH 示例；PATH 替换为本实例的实际路径
lingxi msg --socket /run/user/1000/lingxi-PID-NONCE.sock --json outputs
```

支持 `state`、`windows`、`workspaces`、`outputs`、`focused-window`、`config`、
`version`、`reload`、`lock`、`show-desktop` 和 `screenshot`。`config` 返回已应用修订号、选定配置路径和最近错误；
未映射/隐藏窗口的实际屏幕几何为 null。输出列表保留已连接但未启用/未获 CRTC
的屏幕能力。模式的 `refresh_millihz` 是毫赫兹，不把 59.94 Hz 写成整数 60 Hz。

IPC 请求为单行 JSON：`{"version":1,"command":"outputs"}`；每条连接一条请求，
响应是单行 `{"version":1,"ok":true,"data":...}` 或含 `error` 的失败对象。
请求上限 4 KiB，响应上限 1 MiB；最多 16 个连接和 16 个尚未完成的主线程命令。
客户端断开或 5 秒超时不会提前释放已提交命令的预算；只有实际 reply/shutdown
才结束这笔预算。IPC socket 权限 0600，正常退出会移除本实例创建的 socket。

配置编辑会自动重载，支持编辑器的 rename-over 原子保存；也可显式执行 reload。
配置文件必须为常规文件、UTF-8 TOML，最大 64 KiB。默认路径遵守 XDG_CONFIG_HOME，
否则使用 `~/.config/lingxi/lingxi.toml`。删除、语法错误、重复规则、不支持的当前
输出模式和需重启的字段变化都会保留当前配置与修订号，并可从 IPC 查询错误。

输出配置示例（名字从 outputs 查询取得；未插入的屏幕规则可预先保存）：

```toml
[[outputs]]
name = "DP-1"
mode = "3840x2160@59.94"
scale = 2.0
transform = "normal"
position = [0, 0]

[[outputs]]
name = "HDMI-A-1"
scale = 1.25
position = [1920, 0]

# 可选：给重载动作绑定一个自选组合键，默认键位保持原样。
[[binds]]
keys = "Super+Shift+R"
action = "reload"
```

position 为缩放/旋转后的桌面逻辑坐标；4K、2倍缩放的宽度是1920。
transform 支持 normal、90、180、270、flipped 及 flipped-90/180/270。
scale 支持 0.25–8 的有限值；模式必须是设备实际提供的模式，省略刷新率选同分辨率
中的最高值。`enabled = false` 关闭该屏幕且在 CRTC 分配前让出资源。
省略 position 的屏幕按稳定键排序，自动放在已配置屏幕右侧。

不重建应用或重置手动分割比例。改变 split_ratio 只影响后续新增分割；新的 gaps
应用到所有工作区。启停动画会明确结束已有目标，输入绑定变化保留原有按键释放
账本。输入法、剪贴板和捕获白名单属于启动期字段，修改后需要自行重启灵犀。
旧实验锁屏开关已删除；锁屏期间拒绝修改锁屏设置。

物理模式变更可能短暂黑屏；失败会尝试重建之前已应用的显示计划。如果硬件已拔除
或 seat 失权导致恢复也失败，旧配置仍保留，输出进入待恢复状态，IPC 明确报错。
物理双屏和 NVIDIA 模式切换仍需用户最后确认后单独实测。

N100 当前 main 试用（先保存工作并自行退出当前会话）：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

启动后先查询 windows/outputs；编辑间距或绑定，确认即时生效；改坏 TOML，确认窗口
继续使用、修订号不变、config 查询有错误；改回有效配置恢复正常。单屏可先验证
缩放，真实双屏与 VT/拔插保持独立验收，不由自动测试代替。


## 验证记录（2026-12-04）

完整 N100 回归通过：162 个 main/protocol/GPU/IME/Firefox 测试和 15 个布局/动画算法测试，合计 **177 passed，0 failed，0 ignored**。格式与 all-target Clippy correctness/suspicious 检查通过，样式建议仍保留。优化发布版与 N100 配置检查通过。

发布 SHA-256：`b91f772c93c4bfa572ef9a4dd4d0851d7a32df9bca272d46183c5a6a4d93dccf`。

在隔离 headless 后端运行真实 Alacritty，通过公开 IPC 和配置文件验证：原子保存自动重载、1.25 缩放和负输出位置、窗口身份/工作区保留、坏语法与不支持模式拒绝、CLI JSON 查询、恢复原配置、正常退出 socket 清理。初版与最终 wl_compositor-v6 发布版分别通过 app-smoke-01 和 app-smoke-02。新增协议回归发现默认 wl_compositor v5 不会发送 preferred-buffer-scale/transform，现已采用 SDK new_v6 并验证晚创建对象、popup/cursor/IME 及宿主 flip 校正。

验证目录：`/home/jzy/code/lingxi-runtime-config-review-20261204`，包含 full-tests-root.log、clippy-root.log、release-root.log、config-root.log 与两轮应用验收状态/画面。

自动验证期间代码位于独立 `codex/runtime-config-20261204` 分支，main 保持 cfc85a7，未替换当前物理桌面，不修改飞白源码。2026-12-08 用户启动新候选并确认 IPC 查询正常（SSH 终端显式设置 socket 后），随后授权提交并合入 main。实际双屏、模式切换/设备恢复和 NVIDIA 验收仍后置；配置与协议测试不能代替物理验收。
