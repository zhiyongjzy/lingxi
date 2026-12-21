# 灵犀

灵犀是用 Rust 开发的 Wayland 合成器，使用 Smithay 处理协议、输入和图形设备接口，
自主实现窗口管理、布局、工作区、焦点和桌面交互。项目保持独立，没有移植 niri 的实现。

当前 main 在 N100 上已达到个人日常试用阶段：Firefox、Alacritty、飞白、截图和
原生锁屏已有使用反馈。物理多屏、恢复场景和长期稳定性仍需逐项验收。
完整能力、限制、验证证据和开发顺序见 [实现状态](docs/implementation-status.md)。

## 当前功能

- 二叉分割平铺、浮动、最大化/全屏、方向聚焦/交换、MRU 切换、窗口父子关系与应用激活。
- 5 个全局同步工作区，各屏独立布局；跨屏移动、拔屏迁移和输出模式/刷新率、位置、缩放、旋转配置。
- 原生光标与 popup 菜单、跨进程文件对话框、飞白 Wayland 输入法授权与自启动。
- GLES 合成、DMA-BUF 设备/格式反馈，事件驱动运行时和各输出独立帧调度。
- 有界 IPC 查询与配置热重载；错误配置保留已应用状态。
- 区域/窗口/屏幕截图、按需启动的 Rust 标注编辑器、剪贴板最后一项内容保留。
- 原生 PNG/JPEG 壁纸、每屏覆盖、显示桌面/恢复；原生锁屏与按次启动的 PAM 认证进程。
- 原生标准 D-Bus 通知、中文卡片、点击动作与悬停暂停；多屏迁移、内存历史、勿扰和共享过滤。
- 原生音量/麦克风静音键与瞬时 OSD；有界后台控制、长按调节和实际状态反馈。
- 标准 ext 捕获协议及 Portal/PipeWire 整屏/单窗口共享；标准用户会话服务、一次性安装与运行状态检查。
- 自研系统登录管理器与原生登录界面，可换壁纸/纯色/头像；独立 TTY 和冷启动验收后再启用开机入口。

当前不提供 XWayland、最小化、系统窗口菜单、自动空闲锁屏/熄屏。
圆角、阴影和位置动画已有；背景模糊、客户内容尺寸插值与关闭快照动画尚未完成。
只有二叉分割布局，没有独立的 master-stack 模式。详见 [实现状态与边界](docs/implementation-status.md)。

## 构建与启动

在已有编译环境中使用普通 Cargo。Smithay 直接来自 crates.io 0.7，由 Cargo.lock 固定，
不需要维护补丁、fork 或 vendored 源码。构建产出 `lingxi`、`lingxi-screenshot` 和独立系统组件 `lingxi-login`；前两者
应放在同一目录；截图客户端使用 eframe/egui 的 Wayland/GLES 后端。

```sh
cargo build --workspace --release --locked
./target/release/lingxi --check-config --config lingxi.example.toml
./target/release/lingxi --list-keybinds --config lingxi.example.toml
```

N100 日常入口是 `/home/jzy/code/lingxi` 的 main。保存工作并结束旧会话后，在本地 TTY 启动：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --check-config --config lingxi.toml
./target/release/lingxi install --config /home/jzy/code/lingxi/lingxi.toml
~/.local/bin/lingxi session start
```

[正式配置](lingxi.toml) 使用 N100 的 `jzy` 路径，包含飞白、wl-clipboard 授权、壁纸与原生锁屏。
换机器需修改实际程序/图片路径。图片保存在 Pictures 中，不提交 Git。
会话入口使用 systemd 用户服务管理 Portal，依赖安装、预览和诊断见
[标准会话与屏幕共享服务](docs/session-services.md)。`lingxi session check` 核对正在运行的授权和共享前置条件。
`lingxi install` 一次部署两个已编译程序并登记用户会话，默认安装到 `~/.local/bin`；
后续执行可省略 `--config`，沿用已安装会话的配置和 Portal 后端。预览使用 `--dry-run`，
应用安装前需退出正在运行的灵犀。完整用法及失败恢复见 [安装与升级](INSTALL.md)。
现有 `~/.config/lingxi/autostart.sh` 启动飞白；不加 `--no-autostart`。

在已有桌面中隔离调试：

```sh
./target/release/lingxi --winit --config test-config.toml --no-autostart
```

`--headless` 使用 GPU render node，可以限时运行并导出画面，不接管物理显示器或 TTY。
各后端参数见 `lingxi --help`。自研登录组件的预览、系统安装与开机验收见
[系统登录](LOGIN.md)。安装不会启用开机登录；公司笔记本部署等待最终确认。

## 常用键位

`Super` 通常是键盘上的 Windows 键。完整定义见 [KEYBINDINGS.md](KEYBINDINGS.md)。

| 操作 | 默认键位 |
| --- | --- |
| 终端 / 启动器 | Super+Enter / Super+A |
| 显示桌面 / 恢复 | Super+D，再按恢复 |
| 左、下、上、右聚焦 | Super+H/J/K/L 或方向键 |
| 向对应方向移动/交换 | Super+Shift+H/J/K/L 或方向键 |
| 宽高调整模式 | Super+R；H/L 调宽，K/J 调高，Enter/Esc 完成 |
| 最近窗口切换 | Alt+Tab / Alt+Shift+Tab，松开 Alt 选定 |
| 关闭 / 全屏 / 浮动 | Super+Q 或 Alt+F4 / Super+F / Super+V |
| 工作区 / 移到工作区 | Super+1–5 / Super+Shift+1–5 |
| 原生 DRM 会话切换 TTY | Ctrl+Alt+F1–F12 |
| 合成器拖动 / 缩放 | Super+鼠标左键 / Super+鼠标右键 |
| 锁屏 | Super+Alt+L；输入密码后 Enter |
| 区域 / 窗口 / 屏幕截图 | Print / Alt+Print / Ctrl+Print |
| 音量 / 输出静音 / 麦克风静音 | 键盘对应媒体键；音量增减支持长按 |
| 帮助 | Super+F1 |
| 退出 | Super+Shift+E，松开修饰键，再按 Enter |

部分键盘需要 Fn+Print 才发送 Print。区域拖选松手显示小工具栏，Ctrl+C 复制退出，
E 才进入标注编辑器。普通客户端标题栏的拖动/边缘缩放不要求按 Super。
原生 DRM 会话支持 Ctrl+Alt+F1–F12 切换 TTY，锁屏和菜单抓取中也可使用；
Winit/headless 不执行系统切换。先记录当前 TTY 编号，切走后用对应组合键返回，
测试方法见 [OUTPUTS.md](OUTPUTS.md)。

## 配置与 IPC

未显式指定路径时读取 XDG_CONFIG_HOME 下的 `lingxi/lingxi.toml`，通常为
`~/.config/lingxi/lingxi.toml`。完整通用例子见 [lingxi.example.toml](lingxi.example.toml)。
配置文件保存后自动重载，失败保留旧状态；程序授权白名单修改需重启。

```sh
lingxi msg state
lingxi msg windows
lingxi msg outputs
lingxi msg config
lingxi msg media
lingxi msg notifications
lingxi msg dismiss-notifications
lingxi msg toggle-do-not-disturb
lingxi msg reload
lingxi msg lock
lingxi msg show-desktop
```

灵犀启动的终端继承本实例 `LINGXI_SOCKET`。SSH 终端要使用日志中的实际路径：

```sh
lingxi msg --socket /run/user/1000/lingxi-PID-NONCE.sock --json state
```

PID/NONCE 只是占位示例，重启后路径改变。更多命令与输出规则见 [RUNTIME-CONFIG.md](RUNTIME-CONFIG.md)。
当前锁屏只有原生实现；旧客户端选择、启动参数和实验开关已移除，迁移见 [NATIVE-LOCK.md](NATIVE-LOCK.md)。

原生 DRM 后端通过 `wpctl` 调节系统默认输出和麦克风，短暂提示显示在操作时的活动屏幕。
锁屏和应用菜单中也可调节，提示不进入截图或屏幕共享。音频服务前提、配置、IPC 与
验收方法见 [MEDIA.md](MEDIA.md)。Winit/headless 不控制宿主音量。

原生通知随 `--drm --session` 会话启动，不需要额外通知程序，也不会替换其他桌面的通知服务。
在新会话内运行 `notify-send "灵犀" "中文与 English 通知测试"`，右上角出现卡片；悬停暂停，
右键关闭，左键执行应用提供的默认动作。没有动作的卡片点击关闭。全屏普通通知隐藏，
锁屏全部隐藏；原生截图包含通知，整屏共享排除通知层。详细配置和验收见 [NOTIFICATIONS.md](NOTIFICATIONS.md)。

## 验证与下一步

最近代码验证的测试数量、默认忽略项和实机验收边界统一记录在
[实现状态](docs/implementation-status.md#验证记录如何阅读)。过去的日志、hash 与 worktree 保留在
[N100 历史验证记录](N100-TESTING.md)，不应把旧版本结果当成当前完整覆盖。

```sh
cargo test --workspace --locked
cargo test --locked native_wallpaper_gpu -- --ignored --nocapture
python3 scripts/native-lock-smoke.py --binary target/release/lingxi \
  --artifact-dir /tmp/lingxi-native-lock-new
python3 scripts/clipboard-smoke.py --binary target/release/lingxi \
  --artifact-dir /tmp/lingxi-clipboard-new
```

GPU/应用测试需要对应设备和程序，产物目录应尚不存在。隔离脚本不验证真实用户密码、
物理多屏或挂起恢复。下一步优先验收原生系统登录、物理恢复与长期日常使用；标准入口与基本会议共享已有用户反馈，
组合共享场景继续验收；
自动空闲功能、XWayland 和额外视觉效果后置，详见 [稳定化计划](STABILIZATION.md)。

## 文档导航

| 内容 | 文档 |
| --- | --- |
| 实现状态 / 架构 / 验证记录 | [状态](docs/implementation-status.md)、[架构](ARCHITECTURE.md)、[N100](N100-TESTING.md) |
| 窗口、菜单、输入法 | [窗口行为](WINDOW-BEHAVIOR.md)、[光标与菜单](CURSOR-POPUPS.md)、[对话框](DIALOG-MENU.md)、[飞白](INPUT-METHOD.md) |
| 多屏、配置、GPU、会话 | [多屏](MULTI-OUTPUT.md)、[输出生命周期](OUTPUTS.md)、[配置](RUNTIME-CONFIG.md)、[GPU](GPU.md)、[运行时](RUNTIME.md)、[会话](SESSION-ENV.md) |
| 截图、共享、剪贴板、锁屏 | [截图交互](CAPTURE-UX.md)、[捕获与共享](CAPTURE.md)、[剪贴板](CLIPBOARD.md)、[锁屏](NATIVE-LOCK.md) |
| 系统登录 | [原生登录界面、外观、安装与验收](LOGIN.md) |
| 原生通知 | [通知协议、交互和验证](NOTIFICATIONS.md) |
| 壁纸和显示桌面 | [壁纸](docs/native-wallpaper.md)、[显示桌面](docs/show-desktop.md) |
| 标准会话、Portal 和共享诊断 | [会话服务](docs/session-services.md) |

## License

MIT
