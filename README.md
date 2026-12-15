# 灵犀 (lingxi)

> 心有灵犀一点通 ✨

A Rust Wayland compositor with silky animations and dynamic tiling.
Inspired by Hyprland's visual experience, built on Smithay for safety and performance.

## 目标

- 🎬 Hyprland 级丝滑动画 (贝塞尔曲线 + 弹簧物理)
- 🪟 动态平铺 (dwindle + master-stack)
- 🎨 视觉特效 (模糊/圆角/阴影)
- 🦀 纯 Rust，内存安全
- ⚡ 基于 Smithay，自主实现窗口管理和交互策略

当前仍是开发中的合成器。使用 Smithay 不等于协议和桌面功能已经完备。
本分支先修复窗口生命周期、工作区焦点、布局边界、动画采样、锁屏输入和
后端循环，参见 [N100 试用与验证记录](N100-TESTING.md) 与
[当前架构](ARCHITECTURE.md)。不包含从 niri 复制的实现。

本分支新增空间方向切换、MRU 切换、宽高调整模式、退出确认和按键帮助。
当前交互候选有 **208 个通过的测试**，三个已知 Smithay 0.7 锁屏排除项及本轮记录见 [CAPTURE-UX.md](CAPTURE-UX.md)，并在 N100 的 GPU 离屏后端实际运行了 Firefox 和
Alacritty。工作区持有浮动、全屏和焦点状态，布局树使用不可变的窗口 ID。

标准／自定义／隐藏光标与菜单定位、输入抓取和生命周期现在使用共享状态管理。
实际键盘焦点与所属主窗口分开，输入法转发也记录准确事件凭证。设计与实机验收见
[光标与菜单](CURSOR-POPUPS.md)。

跨进程文件选择对话框通过 xdg-foreign-v2 关联父窗口，沿用相同的工作区、屏幕与
叠放管理。普通菜单点击保持根窗口键盘焦点，避免 Firefox 提前关闭菜单。
新候选的验证、启动和回退方式见 [对话框与菜单](DIALOG-MENU.md)。

三个后端共享实际 EGL 设备与 DMA-BUF 导入能力的反馈发布，帮助客户端选择正确的
GPU。N100 已验证 Alacritty 在离屏和嵌套后端获得硬件加速，详见 [GPU.md](GPU.md)。

新运行时将客户端消息与宿主事件接入 Calloop，并按输出管理提交、回调与截止时间。
空闲时不再固定 16 ms 唤醒，设计与验证范围见 [RUNTIME.md](RUNTIME.md)。

本轮把逻辑输出身份与 DRM 资源分开，统一热插拔/VT 恢复和退避重试。显示器
移除保留应用与工作区，输出协议对象延迟回收；坐标查询使用实际输出拓扑。
架构、实现边界与 N100 试用步骤见 [OUTPUTS.md](OUTPUTS.md)。

多屏使用全局同步工作区：Super+1–5 同时切换全部屏幕，每屏独立平铺和全屏。
方向聚焦支持跨屏，Shift 方向移动可跨屏交换或送到空屏；Super+左键可跨屏拖动。
拔屏会迁移全部工作区中的窗口，重接后迁移的窗口留在承接屏。统一逻辑/像素坐标
和菜单、输入法位置，见 [多屏架构与验收](MULTI-OUTPUT.md)。完整输出排列和缩放配置仍待实现。
候选版本位于 `/home/jzy/code/lingxi-multi-output-20261203`，尚待实际双屏试用。


原生窗口行为现在由共享 WindowPolicy 管理：对话框/固定尺寸窗口默认浮动，父子窗口
有明确的归属和叠放，浮动与平铺往返恢复此前几何。客户端标题栏的 move/resize 请求
经过实际输入 serial 和 seat 校验后进入共享手势；最大化与全屏分别处理，发布平铺和
交互调整状态，未实现的最小化/系统窗口菜单不再宣称支持。

已接入 xdg-activation：合法请求可以聚焦已有窗口的工作区与屏幕，尚未映射窗口在
映射后兑现一次激活意图；凭证限制有效期与数量，锁屏/暂停后不能重放。新候选版本
位于 `/home/jzy/code/lingxi-window-behavior-20261204`，设计与试用见 [WINDOW-BEHAVIOR.md](WINDOW-BEHAVIOR.md)。

Super 鼠标手势与原生请求现在统一解析子表面的所属窗口，支持浏览器的渲染子表面。
TTY 原生会话可用 `--drm --session` 把实际 Wayland socket 导出到 D-Bus/systemd 用户
服务，帮助 portal 获得显示环境；嵌套/离屏不导出。见 [会话环境与手势修复](SESSION-ENV.md)。



运行时 IPC 可查询窗口、工作区、屏幕、焦点和父子关系；配置原子保存自动重载，错误保留旧值，手动调整的布局比例和窗口身份保留。输出规则支持启停、位置、缩放、旋转和显示器提供的精确刷新率模式；设备准备与输入恢复完成后才发布，失败恢复旧计划或明确进入设备恢复。设计、示例与候选验收见 [RUNTIME-CONFIG.md](RUNTIME-CONFIG.md)。

## 架构

区域截图松手显示小工具栏，Ctrl+C 复制后退出；只有选择标注才启动独立的 Rust Wayland
编辑器（箭头、矩形、中文文字、撤销/重做、PNG 保存）。交互与试用见 [CAPTURE-UX.md](CAPTURE-UX.md)。屏幕共享通过标准 ext 捕获协议接独立 Portal/PipeWire 服务，
支持整屏和单窗口；权限、源身份与 GPU 捕获由合成器统一管理。试用、边界和验证见
[CAPTURE.md](CAPTURE.md)。普通 Cargo 构建同时产出 `lingxi` 和 `lingxi-screenshot`，部署时放在同一目录。

```
src/
├── main.rs           # 入口，事件循环
├── backend/          # DRM/Winit/headless，共享客户端与 GPU 能力注册
├── compositor/       # 核心状态机，窗口管理
├── layout/           # 平铺布局算法 (dwindle, master-stack)
├── animation/        # 动画引擎 (贝塞尔, 弹簧)
├── renderer/         # 渲染特效 (模糊, 圆角, 阴影)
├── input/            # 输入处理，快捷键
└── config/           # TOML 配置
```

## 开发路线

- [x] M1: Smithay winit 后端 + 能显示窗口
- [x] M2: 基本 dwindle 平铺、工作区和浮动窗口
- [x] M3: 位置动画引擎接入渲染
- [x] M4: 圆角/阴影特效
- [ ] M4b: 模糊、客户内容尺寸动画和关闭快照
- [ ] M5: DRM 完整实机验收（单屏基础运行已试用；VT、挂起和设备恢复仍待验收）
- [ ] M6: 配置热重载 + IPC
- [ ] M7: XWayland 支持
- [ ] M8: 多显示器实机验收（同步工作区、各屏布局、跨屏移动已实现并通过自动验证）
- [x] M9: GPU 离屏后端、真实应用截图和回归测试
- [x] M10: 光标、菜单会话与输入法联动的协议／GPU 回归（真实交互待验收）

## 开发

Smithay 直接使用 crates.io 的 0.7 版本，由 Cargo.lock 固定具体版本。
使用普通 Cargo 构建，无额外源码准备步骤。锁屏协议的已知上游限制见 [SESSION-LOCK.md](SESSION-LOCK.md)。

```bash
# 在已有桌面中嵌套运行，使用隔离配置，不启动个人桌面服务
cargo run --locked -- --winit --config test-config.toml --no-autostart

# 回归测试；不接管桌面
cargo test --locked

# N100 GPU 离屏测试；需要访问 /dev/dri/renderD128
cargo test --locked n100_offscreen_gpu -- --ignored --nocapture

# 构建试用版本
cargo build --locked --release

# 检查配置，不启动图形会话
./target/release/lingxi --check-config --config lingxi.example.toml

# SSH 环境中的真正 Wayland 应用验证，不接管物理显示器
python3 scripts/headless-smoke.py --seconds 30

# 同时验证客户端硬件 EGL 和嵌套后端，目录须尚不存在
python3 scripts/gpu-smoke.py --artifact-dir /path/to/new-artifacts --nested

# 检查空闲唤醒与不改像素的真实客户端回调
python3 scripts/runtime-smoke.py --artifact-dir /path/to/new-runtime-artifacts
```

N100 主仓库是 `/home/jzy/code/lingxi`，main 包含光标/菜单、GPU 修复及本轮运行时重构。
运行时在独立 worktree `/home/jzy/code/lingxi-runtime-scheduling-20261203` 完成开发与验证，
分支为 `codex/runtime-scheduling-20261203`。用户已启动该版本并确认暂未发现问题；
源码合入 main 时不替换正在运行的可执行文件。详细记录见 [RUNTIME.md](RUNTIME.md)。

显示器生命周期在 `/home/jzy/code/lingxi-output-lifecycle-20261203` 完成开发，分支
`codex/output-lifecycle-20261203`。用户已启动新版本并确认初步使用正常，随后授权
合入 main 并推送；真实拔屏/重接与 VT 恢复仍分别记录验收结果，见 [OUTPUTS.md](OUTPUTS.md)。

新默认键位见 [KEYBINDINGS.md](KEYBINDINGS.md)。方向切焦点使用 **Super + H/J/K/L 或方向键**；
**Super + R** 进入宽高调整模式；**Super + Shift + E** 弹出退出确认，松开修饰键后
按 Enter 确认，Esc 或点击取消。**Super + F1** 查看帮助。

浮动窗口使用 **Super + 鼠标左键** 拖动，**Super + 右键** 调整大小；普通点击交给应用。
`--list-keybinds --config PATH` 在启动图形环境之前打印有效键位。

Super+Alt+L 默认打开 [灵犀内置锁屏](NATIVE-LOCK.md)，复用壁纸，提交密码时才启动
同一个程序的认证子进程。系统 PAM 服务和超时可配置，认证失败、崩溃或过期结果保持锁定。
可显式选择外部标准锁屏客户端。协议仅对
控制器拥有的连接开放，灵犀负责全部输出覆盖、输入隔离和客户端崩溃后的保护与恢复。
原版 Smithay 0.7 下已完成 192 项回归与真实 hyprlock/swaylock 发布版离屏试验，另有三项已知上游限制保留为 ignored；用户密码、多屏热插拔、TTY/挂起及
笔记本仍需实机验收，详见 [标准锁屏](SESSION-LOCK.md)。
旧 `input.experimental_internal_lock = true` 作为兼容配置识别，新的配置使用 `lock.backend`。
`input-method-v2` 和虚拟键盘已增加明确程序授权，参见 [飞白接入说明](INPUT-METHOD.md)。
默认白名单为空；输入法保持独立进程，可通过用户自启动脚本随灵犀启动，见
[飞白自动启动](INPUT-METHOD.md#随灵犀自动启动)。飞白代码及 GNOME/IBus 逻辑保持原样。
DMA-BUF 只在渲染器成功导入后接受。

剪贴板统一保留最后一项文字/图片内容，来源退出后仍可粘贴；后台工具可通过
配置授权使用 ext/wlr data-control。使用方式、限制和锁屏行为见 [剪贴板](CLIPBOARD.md)。

## 配置

`~/.config/lingxi/lingxi.toml`:

N100 日常启动使用仓库中的 [正式配置 lingxi.toml](lingxi.toml)，包含飞白授权、
后台剪贴板工具授权、当前壁纸和内置锁屏：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --check-config --config lingxi.toml
./target/release/lingxi --drm --session --config lingxi.toml
```

该配置按 N100 的 `jzy` 用户路径填写；换机器时修改相应绝对路径。飞白沿用
`~/.config/lingxi/autostart.sh` 自启动，启动命令不加 `--no-autostart`。
默认内置锁屏无需准备 Hyprlock 运行文件，参见 [内置锁屏说明](NATIVE-LOCK.md)。
图片保留在 Pictures 中，仓库只记录路径。直接指定 `--config` 不覆盖现有用户配置；
也可以自行复制为 `~/.config/lingxi/lingxi.toml`，之后省略 `--config`。

未知字段、错误的快捷键和参数现在会报错。旧配置中尚未实现的
`layout.default_layout` 和 `layout.master_ratio` 应删除；更新后的完整例子是
[lingxi.example.toml](lingxi.example.toml)。

```toml
[general]
border_size = 2
gaps_inner = 5
gaps_outer = 10

[animations]
enabled = true
window_open_ms = 200
workspace_switch_ms = 300

[layout]
split_ratio = 0.5

[decoration]
rounding = 10
blur_enabled = false # 模糊 shader 尚未接入场景
blur_size = 8
shadow_enabled = true
```

内置静态壁纸支持 PNG/JPEG、四种显示方式、每屏覆盖和配置热重载，无需额外壁纸进程。
壁纸绑定屏幕，跨工作区保持不变；加载失败保留上一张正常图片。配置与验证见
[内置壁纸](docs/native-wallpaper.md)。
Super+D 按一次显示桌面、再按一次恢复窗口；多屏一起生效，保留窗口布局。
换壁纸与查看图片的用法见 [显示桌面与壁纸操作](docs/show-desktop.md)。

## License

MIT
