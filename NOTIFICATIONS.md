# Native notifications

Lingxi implements the freedesktop `org.freedesktop.Notifications` interface
inside its managed desktop session. Notification state, D-Bus transport, and
card rendering are separate modules. No notification daemon, GTK, Qt, extra
Wayland client, or Python supervisor is required.

## Architecture

- `notifications`: bounded notification state, IDs, replacement, expiry,
  hover pause, actions and a small text-only history. The compositor owns this
  state; transport callbacks do not modify it from another thread.
- `notifications/bus`: the standard D-Bus interface. A worker connects to the
  existing session bus and forwards bounded requests to the compositor's
  calloop channel. Replies and signals use the same owning connection.
- `compositor/notifications`: output assignment, visibility, activation,
  input routing and the shared logical layout.
- `renderer/notifications`: cached native cards. Font discovery and image
  loading happen outside the frame loop. Layout coordinates are also used for
  pointer hit testing. Unchanged cards retain their buffer identities. Bounded
  image workers update matching notification generations without resetting
  timeouts or reordering cards.

The interface owns `org.freedesktop.Notifications` only in a managed Lingxi
session. It never replaces another notification server. Notification failure
is reported separately from compositor readiness. Exit releases the D-Bus
connection; no independently activated service is installed for other desktops.

## Initial scope

The interface supports Notify, CloseNotification, GetCapabilities,
GetServerInformation, NotificationClosed, ActionInvoked and ActivationToken.
Only implemented capabilities are advertised. Notification text is normalized
to plain text. Static local images and standard raw image hints are bounded;
unsupported hints are ignored. No remote image fetching is performed.

Cards display an app name, title, body, icon and generic application actions.
Clicking the card invokes the default action; a card without one is dismissed.
Right click dismisses. Pointer press and release are consumed as a pair, and
cards never take keyboard focus. Hover pauses the visible notification's timer.

Defaults: top right, 360 logical pixels, 16 pixel edge margin, at most three
cards per output; normal timeout 6 seconds, low timeout 3 seconds, critical
notifications remain until dismissed or withdrawn. Explicit application
timeouts are respected. Recent closed notifications retain only bounded text
history, not image buffers or callable stale actions.

Each new notification is assigned to the active output and stays there. Output
removal migrates it to an active output. Locking hides all cards. Fullscreen
hides ordinary cards on that output while critical cards remain visible.
Manual do-not-disturb is an independent state and is not reset by fullscreen
or locking. Notifications that expire while hidden are not replayed.

Display, local screenshot, and externally shared capture have explicit scene
purposes. Native notification elements are included in display and local
screenshots, and excluded from screen-sharing captures. Application-rendered
banners remain application content.

## Validation

Tests cover replacement across short-lived D-Bus connections, ID lifecycle,
close reasons, timeout/hover,
bounded input and history, generic actions, output migration, fullscreen/lock
visibility, consumed pointer releases, cross-workspace activation, cached
rendering and screenshot versus sharing scenes. A private session bus smoke
test exercises the real interface without owning the user's notification name.
Real Feishu and browser notifications remain an interactive acceptance test.

## 本轮验证

2026-12-18 在 N100 上通过完整 workspace 回归：292 passed / 0 failed / 20 ignored。
本轮新增 23 项默认回归，覆盖通知状态、图像/文本、真实 Wayland 输入、跨工作区激活、
私有 D-Bus 协议、退出释放和已有通知服务冲突。

另行运行的真实 GPU 测试通过：负输出原点与 150% 缩放、静态图标像素、重复画面不重新
栅格化、原生截图包含通知、共享画面排除通知，以及锁屏隐藏。预览仅使用生成的测试消息，
没有读取或提交个人图片。具体飞书/浏览器消息与物理多屏仍需用户交互式验收。

发布版 workspace 构建通过，无编译警告。使用新版发布程序的私有会话验证通过 18 个场景：
正常退出/崩溃/重启 3、启动 CLI 5、清理 CLI 8、排队 Portal 退出冲突 2。
测试保留实际用户会话环境与正在运行的桌面，产物位于 N100
`/tmp/lingxi-native-notifications-session-20261218-final/`。
示例 TOML 与 N100 的现有个人配置均通过发布程序检查；安装预览确认配置及会话文件
无需改动。Rust 格式检查通过。

## 使用与配置

正常使用既有 `lingxi install` / `lingxi session start` 入口。没有新的启动参数或辅助程序。
`--winit` / `--headless` 调试实例不接管当前桌面的通知名。

```sh
notify-send "灵犀" "中文与 English 通知测试"
notify-send -u critical "紧急通知测试" "右键关闭这张卡片"
lingxi msg notifications
lingxi msg dismiss-notifications
lingxi msg toggle-do-not-disturb
lingxi session check
```

`msg notifications` 给出活动消息、实际卡片/按钮坐标、最近的纯文本历史和服务状态。
历史不保留图片和已经失效的点击动作。勿扰开关只改变通知，不改变全屏或锁屏状态。
`session check` 同时核对 D-Bus 通知名的进程归属；通知状态独立于屏幕共享的就绪判断。
应用必须开启系统通知并提供动作，点击才能打开对应聊天或窗口。应用内横幅仍由应用绘制。

通用配置见 `lingxi.example.toml` 的 `[notifications]`。默认启用，旧配置不需要新增字段。
`enabled` 改变需重启；宽度、边距、数量、默认超时和历史上限可热重载，已有超时不重置。
普通消息首次显示开始计时，悬停暂停；未显示的非永久消息有独立保留期限，过期直接关闭，
避免解锁或解除勿扰后重放大量旧消息。应用明确请求永久消息时仍保留。

### 开发验证

```sh
cargo test --workspace --locked
cargo test --locked native_notifications_gpu_scaling_cache_screenshot_and_sharing \
  -- --ignored --nocapture
```

私有 D-Bus 测试只启动自己拥有的临时总线，不占用用户的通知服务。GPU 测试使用 render node，
不接管物理输出或输入座席。实际使用验收应覆盖飞书新消息、浏览器系统通知、点击激活其他
工作区的窗口、鼠标移入/移出、锁屏、TTY 返回，以及 Teams 共享画面中的通知过滤。

Animations, sounds, markup rendering, inline reply, disk history, graphical
notification center and a general theme/rule system are outside this version.
