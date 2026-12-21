# 灵犀实现状态

核对日期：2026-12-21。本轮实现自研系统登录管理器和原生登录界面；既有窗口、媒体、通知与会话功能保留。
本文是当前功能、限制和下一步计划的统一入口；专题文档中标明日期的旧测试数量、
二进制 hash 和 worktree 路径是历史记录，不代表当前发布状态。

灵犀在 N100 上已达到个人日常试用的阶段。Firefox、Alacritty、飞白、窗口操作、
截图和原生锁屏已有用户试用反馈。长期稳定性、物理多屏和恢复场景仍需逐项验收，
公司笔记本部署继续等待用户最终明确确认。

## 已实现的功能

下表中的“已实现”表示当前代码已有完整入口与相关验证，不等于所有硬件、应用和
恢复场景均已人工验收。

| 功能 | 当前范围 | 证据与边界 |
| --- | --- | --- |
| 平铺与浮动 | 二叉分割布局、局部宽高比例调整、浮动几何恢复、方向交换和移动 | [窗口行为](../WINDOW-BEHAVIOR.md)、[键位](../KEYBINDINGS.md)；没有独立的 master-stack 布局模式 |
| 窗口生命周期 | buffer 映射/隐藏/销毁、父子归属、叠放、焦点恢复 | 登记表使用不可变 WindowId，协议回归覆盖生命周期与重复操作 |
| 最大化与全屏 | 最大化占可用区、全屏占所属输出，退出后恢复布局 | 两种状态分别处理；最小化和系统窗口菜单未实现 |
| 工作区 | 5 个工作区，全局同步切换，每屏独立布局和全屏 | [多屏](../MULTI-OUTPUT.md)；没有每屏独立工作区切换 |
| 多屏与输出规则 | 跨屏聚焦/移动、拔屏迁移；启停、位置、模式/刷新率、缩放、旋转配置 | [输出配置](../RUNTIME-CONFIG.md)；模拟输出与 GPU 回归已做，实际双屏仍待接线验收 |
| 输出恢复 | libseat 暂停/恢复、udev 热插拔、重建与退避重试 | [输出生命周期](../OUTPUTS.md)；物理拔插、VT/挂起恢复仍待验收，跨 GPU 迁移未实现 |
| 光标与菜单 | 标准/自定义/隐藏/动画光标、popup 定位、抓取、实际子表面输入 | [光标与菜单](../CURSOR-POPUPS.md)；当前使用软件光标 |
| 文件对话框与激活 | xdg-foreign-v2 父子关系、xdg-activation 凭证与工作区/屏幕聚焦 | [对话框](../DIALOG-MENU.md)；用户已确认 Firefox Ctrl+O 和菜单操作正常 |
| 原生输入法 | text-input-v3、input-method-v2、virtual-keyboard-v1，程序身份授权与候选框定位 | [飞白接入](../INPUT-METHOD.md)；飞白独立进程，支持随会话启动；旧 text-input 协议与 XWayland 桥接未接入 |
| 原生通知 | 标准 D-Bus 接口、中文卡片、静态图标、默认/通用动作、悬停暂停、内存历史与勿扰 | [通知](../NOTIFICATIONS.md)；卡片不参与平铺，不抢键盘；共享过滤和多屏迁移已有入口，真实飞书/浏览器消息仍需人工验收 |
| 媒体键与音量提示 | 内置音量增减、输出/麦克风静音、有界 wpctl 后台控制和瞬时 OSD；长按、锁屏、菜单/模式保持、配置重载与捕获过滤 | [媒体](../MEDIA.md)；原生 DRM 后端启用，音频依赖系统 PipeWire/WirePlumber；N100 USB 耳机出声与系统音量调节已有用户反馈；麦克风和其他设备按需验收 |
| GPU 合成与客户端反馈 | GLES、DMA-BUF default/surface feedback、实际缓冲导入检查 | [GPU](../GPU.md)；按实际 EGL 设备与格式发现能力，没有厂商特判；不保证所有应用都选择硬件加速 |
| 事件驱动运行时 | Wayland FD、进程退出、后台结果与截止时间接入 Calloop；各输出独立调度 | [运行时](../RUNTIME.md)；空闲不固定 16 ms 轮询，短时回归不等于全天性能基准 |
| IPC 与热重载 | 查询状态/窗口/工作区/输出、配置检查、原子保存重载和错误保留旧值 | [运行时配置](../RUNTIME-CONFIG.md)；授权白名单属于启动期配置，修改需重启 |
| 窗口装饰 | 配置边框宽度、活动/非活动颜色、圆角和阴影；静止窗口响应装饰热重载 | [架构](../ARCHITECTURE.md)；装饰保留客户端局部损伤，GPU 回归覆盖零宽度/零圆角、捕获和对话框叠放 |
| 截图与标注 | 区域/窗口/屏幕截图；区域松手显示工具栏、Ctrl+C 复制；箭头、框、中文文字、撤销/重做、PNG 保存 | [截图交互](../CAPTURE-UX.md)；区域选区限定一个屏幕，标注由同仓库独立 Rust 客户端完成 |
| 屏幕共享 | 标准 ext 捕获接口、整屏/单窗口、SHM/DMA-BUF，接 Portal/PipeWire | [捕获架构](../CAPTURE.md)；公共 ScreenCast 已隔离验证，具体会议应用仍待实机验收 |
| 剪贴板 | 普通复制粘贴、primary selection、最后一项多 MIME 内容保留、授权后台 data-control | [剪贴板](../CLIPBOARD.md)；内存缓存，无历史列表，内容大小与读取时间有上限 |
| 壁纸与显示桌面 | 原生 PNG/JPEG 壁纸、4 种显示方式、每屏覆盖、配置重载；Super+D 显示/恢复 | [壁纸](native-wallpaper.md)、[显示桌面](show-desktop.md)；没有动画壁纸或图形选图器 |
| 原生锁屏 | 压暗壁纸、时间/用户/键盘状态、按次启动的 PAM 认证、当前输出覆盖确认；资源/拓扑变化取消认证 | [锁屏](../NATIVE-LOCK.md)；用户已试用可用，物理多屏和恢复仍需验收 |
| 会话入口与自启动 | DRM 原生、Winit 嵌套、GPU headless；标准用户服务、就绪通知；环境与会话结束分别核对归属，退出时显式停止图形 target | [会话服务](session-services.md)；飞白最小自启动保留；退出竞争有私有 systemd 回归 |
| 系统登录 | root 管理器、独立 PAM session worker、低权限原生 greeter；可换壁纸、纯色、头像与 UI 缩放；按实例回收用户服务 | [系统登录](../LOGIN.md)；隔离验证与真实 PAM/TTY/冷启动验收分别记录，不自动启用开机入口 |
| 用户安装 | `lingxi install` 部署已编译的两程序、登记用户会话，沿用配置和后端选择；预览、目标校验和写入/服务重载失败恢复 | [安装](../INSTALL.md)；私有 CLI 回归已做，真实安装/再次启动待用户验收；应用前退出灵犀 |

## 代码入口

系统登录代码位于 `crates/lingxi-login`，共享有界协议与外观数据位于
`crates/lingxi-login-protocol`，普通权限的前端/外观入口位于 `src/login`。
`src/ui` 提供共享字体与绘制基础，`src/session/owner.rs` 管理单元的临时归属标记。

| 职责 | 主要实现 |
| --- | --- |
| 窗口/工作区/跨屏策略 | [compositor/mod.rs](../src/compositor/mod.rs)、[workspace.rs](../src/compositor/workspace.rs)、[multi_output.rs](../src/compositor/multi_output.rs)、[window_policy.rs](../src/compositor/window_policy.rs) |
| 输入、菜单与激活 | [input/mod.rs](../src/input/mod.rs)、[controls.rs](../src/input/controls.rs)、[session.rs](../src/input/session.rs)、[popups.rs](../src/compositor/popups.rs)、[activation.rs](../src/compositor/activation.rs)、[foreign.rs](../src/compositor/foreign.rs) |
| 运行时和设备恢复 | [runtime.rs](../src/backend/runtime.rs)、[frame.rs](../src/backend/frame.rs)、[drm_outputs.rs](../src/backend/drm_outputs.rs)、[output_lifecycle.rs](../src/backend/output_lifecycle.rs) |
| 配置/IPC | [config/mod.rs](../src/config/mod.rs)、[outputs.rs](../src/config/outputs.rs)、[configuration.rs](../src/compositor/configuration.rs)、[control/ipc.rs](../src/control/ipc.rs) |
| GPU、场景与壁纸 | [dmabuf.rs](../src/backend/dmabuf.rs)、[scene.rs](../src/renderer/scene.rs)、[decoration.rs](../src/renderer/decoration.rs)、[wallpaper_loader.rs](../src/compositor/wallpaper_loader.rs)、[renderer/wallpaper.rs](../src/renderer/wallpaper.rs) |
| 捕获、标注与共享 | [capture.rs](../src/compositor/capture.rs)、[capture_protocol.rs](../src/compositor/capture_protocol.rs)、[截图客户端](../crates/lingxi-screenshot/src/main.rs)、[会话适配](../src/session/mod.rs) |
| 剪贴板与锁屏 | [clipboard.rs](../src/compositor/clipboard.rs)、[native_lock.rs](../src/compositor/native_lock.rs)、[lock_outputs.rs](../src/compositor/lock_outputs.rs)、[auth/process.rs](../src/auth/process.rs) |
| 通知状态、协议与原生卡片 | [notifications](../src/notifications/mod.rs)、[D-Bus](../src/notifications/bus.rs)、[输出与输入](../src/compositor/notifications.rs)、[卡片渲染](../src/renderer/notifications.rs) |
| 媒体控制与瞬时反馈 | [媒体队列](../src/media/mod.rs)、[后台控制](../src/media/worker.rs)、[结果应用](../src/compositor/media.rs)、[OSD](../src/osd.rs)、[原生绘制](../src/renderer/osd.rs) |
| 会话导出与飞白自启动 | [session_environment.rs](../src/backend/session_environment.rs)、[服务资源](../resources/session)、[自启动例子](../scripts/autostart.example.sh) |

## 确认尚未实现或尚未完成的部分

| 项目 | 当前情况 | 优先级 |
| --- | --- | --- |
| 会话服务实机验收 | 标准安装/start/check、图形 target 和退出清理已实现；用户已验证标准入口与 Firefox/Teams 基本共享，取消/停止/再次共享等组合仍需记录 | 持续验收 |
| TTY 切换快捷键 | 原生 DRM 会话识别 Ctrl+Alt+F1–F12/XF86Switch_VT，输入层排队、后端调用 libseat，锁屏与菜单抓取中也生效；Winit/headless 不切换系统 TTY | 代码已接入；物理切换/返回与锁屏中切换仍待用户验收 |
| 物理恢复与长期使用 | 双屏/不同缩放、拔插、VT、挂起、锁屏中恢复，以及数小时/数日使用还没有完整验收记录 | 与会话集成并行验证 |
| 系统桌面便利功能 | 通知、音量和麦克风静音提示已内置；状态栏、背光/外屏亮度、播放控制和图形设备切换尚未接入 | 按实际需求安排；没有额外开发控制中心 |
| 窗口扩展 | 最小化、系统窗口菜单、按应用自动放置规则、每屏独立工作区、另一套布局模式 | 按实际痛点安排 |
| 视觉效果 | 圆角/阴影和位置动画已有；客户内容尺寸插值、关闭快照动画与背景模糊没有完成。相关动画参数/模糊字段存在不代表效果已接入 | 后置 |
| 捕获扩展 | 应用调用 Screenshot Portal 的兼容接口、独立光标元数据流、增量损伤优化 | 后置；当前自研截图和公共 ScreenCast 已有实现 |
| 其他协议与硬件 | presentation-time、相对鼠标/指针约束等尚未接入；硬件光标、直接扫描输出、完整跨 GPU 迁移没有完成；其他厂商硬件未实际验证 | 按应用与硬件需求独立评估 |
| 自动空闲与兼容 | 自动锁屏、自动熄屏、挂起协调与 XWayland | 按用户决定后置，当前不依赖 XWayland |
| 开机登录验收 | 自研登录组件已有实现；正确密码、退出/再登录、TTY、设备交接和冷启动仍需真实验收 | 优先完成 N100 独立 TTY；通过后再启用服务 |
| 公司笔记本 | 尚未部署为其桌面会话，需要 Ubuntu 兼容构建及与 IT 桌面共存方案 | 最后由用户仔细确认 |

## 锁屏与会话边界

当前只有原生锁屏；没有外部客户端启动、管理协议和配置模板。
PAM 每次提交在新进程中执行，主事件循环不等待认证；密码不放入命令参数、环境、日志或 IPC 状态。
错误、超时、过期回复、暂停与进程异常保持锁定。第一版没有复杂 MFA、指纹或密码更新界面。

合成器自身退出仍受启动它的登录会话约束。从已经登录的 TTY shell 手动启动，
退出或崩溃可能返回原 shell；单靠内置锁屏无法把已登录 shell 变成新的登录边界。
最终图形会话部署要明确退出后回到哪里及是否需要重新认证。已新增独立 `lingxi-login` 系统组件创建真正的登录边界；系统安装与启用开机服务分开。
低权限 greeter 与 user 经 PAM 登记，旧前端完全退出后才接管设备。N100 的真实 PAM、TTY
交接、注销与冷启动仍需要按 [系统登录验收](../LOGIN.md) 手动验证，不把已有锁屏回归算作这项验收。

## 验证记录如何阅读

2026-12-21 自研系统登录的 N100 验证：

- 完整 workspace **346 passed / 0 failed / 23 ignored**：主程序 306、算法 15、安装 CLI 8、图像模型 4、登录管理器 8、共享协议 5。
- 私有 PAM 模块验证可见/隐藏多提示、提示编号、取消、认证/账户拒绝和 credentials/session 关闭；进程测试验证卡住时终止、回收与 PID 复用保护。没有使用真实账户的失败认证作为测试。
- 显式执行的 **原生 greeter GPU 回归通过**：100%/150%/200% 输出缩放、负输出原点、重复场景零损伤、输入只重画卡片、其他屏幕只显示背景、主屏移除后迁移并清空旧认证。
- 最终 workspace 发布构建通过，无编译警告；Rust 格式、Git 空白、正式/示例 TOML 检查通过。用户安装 dry-run 和系统登录安装预览通过，系统安装未应用。root 组件的依赖图没有图像、字体或图形后端。
- 正式程序的图片壁纸/头像导入、纯色切换与 headless GPU 画面导出通过，预览仅使用自生成测试图片，产物在 N100 `/tmp/lingxi-login-preview-20261221/`，图片不提交 Git。
- PAM/pam_systemd 的真实会话登记、独立 TTY 设备交接、正确密码、注销/再登录和冷启动仍需用户验收；N100 的系统登录服务未启用，公司笔记本未部署。步骤见 [系统登录](../LOGIN.md)。


2026-12-19 媒体键与原生音量提示的 N100 验证：

- 完整 workspace **318 passed / 0 failed / 21 ignored**：主程序 291、算法 15、安装 CLI 8、图像模型 4。
- 新增 **26 项默认回归**：有界队列、合并顺序、后台唤醒、进程回收、真实 Wayland 输入/菜单、模式保持、锁屏隔离、暂停/重载取消和媒体 IPC。
- 另行执行的 **原生 OSD GPU 回归通过**：100%/150%/200% 缩放、负输出原点、缓存、全屏/锁屏、光标层级、选区光标开关和 Screenshot/ScreenCast 过滤。
- 最终发布版 workspace 构建通过，无编译警告；两份 TOML、安装预览、Rust 格式和 Git 空白检查通过。安装预览只更新两个程序，现有配置和会话资源继续适用。
- N100 的系统音频缺少 `pipewire-audio`，默认节点不存在；音频组件安装和真实扬声器/麦克风验收留给用户。没有自动改变音频路由。
- 示例配置已增加 `[media]`，现有 TOML 使用默认值即可；旧外部 OSD 默认调用已删除。配置、安装和测试命令见 [MEDIA.md](../MEDIA.md)。

2026-12-18 原生通知的 N100 验证：

- 完整 workspace 回归 **292 passed / 0 failed / 20 ignored**：主程序 265、算法 15、安装 CLI 8、图像模型 4。
- 新增 **23 项默认回归**，包含真实 Wayland 输入和激活，以及私有 D-Bus 的通知替换、图片、动作信号、关闭、服务退出与名字冲突。
- 专门执行的 **真实 GPU 通知测试通过**：150% 缩放、负输出原点、图标像素、缓存复用、原生截图/共享过滤和锁屏隐藏。
- 发布版 workspace 构建通过，无编译警告；新版程序的 **18 个私有会话场景通过**，覆盖退出、崩溃、重启、启动/清理 CLI 和排队 Portal 退出冲突。实际用户会话环境保留，产物位于 N100 `/tmp/lingxi-native-notifications-session-20261218-final/`。
- 示例 TOML 和 N100 现有个人配置通过发布程序检查；安装预览确认配置及会话文件无需改动，Rust 格式检查通过。
- 通知使用内置模块与标准 D-Bus；没有安装第三方通知程序或修改飞白。
- 实际飞书/浏览器消息、会议对端共享和物理多屏需继续交互式验收。完整说明见 [NOTIFICATIONS.md](../NOTIFICATIONS.md)。

2026-12-17 用户安装入口的 N100 验证：

- **8 项真实 CLI 安装回归通过**：只读预览、重复安装、配置/后端/库目录继承、托管与直接运行进程拒绝、缺少截图程序、符号链接目标保护，以及写入/服务重载失败恢复程序、权限、配置和会话文件。
- 完整 workspace 回归 **269 passed / 0 failed / 19 ignored**：主程序 242、算法 15、安装 CLI 8、图像模型 4。新增的两项安装参数单测计入主程序。
- 发布版 workspace 构建通过，无编译警告；全仓库格式检查和 Git 空白检查通过。
- 原有私有会话验证 **18 个场景通过**：正常/崩溃/重启 3、启动 CLI 5、清理 CLI 8、排队 Portal 退出冲突 2；真实用户激活环境保留。
- 安装用例只写入临时目录并使用私有服务替身；会话验证使用私有名称。日志位于 N100 `/tmp/lingxi-install-20261217-focused.log` 和 `/tmp/lingxi-install-20261217-validation.log`，私有会话产物位于 `/tmp/lingxi-install-session-20261217/`。
- N100 实际配置的 `install --dry-run` 通过：仅主程序计划更新，截图程序、配置和会话文件均匹配现状；配置、已安装程序、profile 和用户单元校验和保持不变。日志位于 `/tmp/lingxi-install-20261217-preview.log`。
- 实际主目录安装需用户先退出灵犀，再运行新入口；当前桌面未被自动替换或重启。

2026-12-17 原生 TTY 切换的 N100 验证：

- 新增 **7 项真实 Wayland 输入回归**与 **2 项键值匹配回归**，全部通过。覆盖 F1–F12、重复按键、配置/模态优先级、popup 键盘抓取、锁屏、暂停后的迟到释放，以及丢失释放后的下一次普通按键。
- `cargo test --offline --locked --workspace -j 2 -q -- --test-threads=2`：主程序 240、算法 15、图像模型 4，共 **259 passed / 0 failed / 19 ignored**；专门环境用例保持显式跳过。
- `cargo build --offline --locked --workspace --release -j 2` 通过，无编译警告；全仓库格式检查与 Git 空白检查通过。两处旧截图文件仅整理格式。
- 自动回归通过模拟输入与独立 Wayland 连接验证请求和状态，未执行实际 TTY 切换；当前 N100 桌面保持运行。真实 libseat 切走/返回、锁屏中切换及物理输出恢复仍待人工验收。
- 日志位于 N100 `/tmp/lingxi-tty-20261217-focused.log` 与 `/tmp/lingxi-tty-20261217-validation.log`。

2026-12-16 会话退出修复的 N100 验证：

- 工作区测试 **250 passed、0 failed、19 ignored**：主程序 231 项、算法 15 项、图像模型 4 项。
- 旧版已在私有 systemd 单元中复现：GTK 服务保持启动任务时，图形 target 自动停止事务被拒绝，退出后仍保持 active。
- 会话验证 **18 个场景通过**：正常/崩溃/重启 3 项、启动 CLI 5 项、退出 CLI 8 项，以及环境已清空/仍由本实例持有的实际排队冲突 2 项。新旧实例、其他桌面、交接和环境清理失败均覆盖。
- 离线发布构建通过，无编译警告；修改的 Rust 文件通过格式检查。
- 所有 systemd 单元使用私有名称；实际桌面 target 和用户激活环境未被测试修改。源代码及日志在 N100 `/home/jzy/code/lingxi-session-exit-20261216/`，具体私有单元产物路径记录在 `validation-session-artifacts.txt`。

2026-12-16 核心修复的 N100 验证：

- 工作区测试 **249 passed、0 failed、19 ignored**：主程序 230 项、算法 15 项、图像模型 4 项。
- 另显式运行 **11 项 GPU 回归**，全部通过：装饰热重载/窗口捕获/前景对话框 3 项，已有的多屏/光标/锁屏/截图/显示桌面 8 项。
- 离线发布构建通过，无编译警告；修改的 Rust 文件通过格式检查。
- 覆盖先确认后热插拔、几何/对象替换、资源失效/恢复、认证取消和迟到结果。GPU 测试比较实际像素并检查重复场景零损伤。
- 验证源码与日志位于 N100 `/home/jzy/code/lingxi-core-fixes-20261216/`。输出变化由模拟输出和资源代次测试；没有替换当前桌面，物理拔插与 VT/挂起仍待人工验收。

2026-12-15 会话服务的 N100 验证：

- 工作区测试 **241 passed、0 failed、16 ignored**：主程序 222 项、算法 15 项、图像模型 4 项。
- 最终发布版构建无编译警告；格式与 Git 空白检查通过。真实启动 CLI 的五个私有夹具场景通过，覆盖登录身份传入、首次启动、失败恢复、重叠图形会话、未授权后端和 SSH 拒绝。
- systemd 私有 unit 测试通过：就绪顺序、正常退出、崩溃、重复启动，图形服务和所属子进程回收，音频服务及真实会话环境保留。
- 真实安装入口生成临时 XDG 配置，私有 D-Bus 自动激活公共 Portal/wlr/GTK；ScreenCast 发布屏幕与窗口，FileChooser v4 可用。
- SHM 与 DMA-BUF 的屏幕/窗口流通过；持续共享 300 帧、299 次内容变化；取消、再次共享、缩放/旋转重新协商和锁屏停止通过。
- 原来运行的 DRM 灵犀实例没有被替换，隔离共享测试结束后没有该私有 runtime 的残留进程。

对应产物为 `/tmp/lingxi-session-units-20261215-04/` 和
`/tmp/lingxi-session-capture-20261215-01/`。真实 DRM 标准入口重启、具体 Firefox/Teams
通话对端，以及物理多屏/恢复仍需人工验收。

上一轮锁屏清理基线 `c46c9e5` 的 N100 自动验证：

- 工作区测试 **231 passed、0 failed、16 ignored**：主程序 212 项、算法 15 项、图像模型 4 项。
- 另显式运行 `native_wallpaper_gpu`，通过。
- 发布版构建无编译警告，Rust 格式和 Git 空白检查通过。
- 发布版原生锁屏离屏验证通过：覆盖确认、壁纸压暗、界面显示、锁定时拒绝截图/改锁屏配置、未提交密码时无认证进程。
- 发布版剪贴板验证通过：来源退出后文字保留、后台监听、截图 PNG、清空。

16 个默认忽略项包含需要现有 GPU/浏览器/飞白/编辑器的环境用例，以及一个仅由测试
父进程启动的认证子进程夹具。它们不是失败项，也不能算作本次全部通过；部分已在
更早的指定环境中显式运行。旧外部锁屏的测试和其上游问题排除项已删除。

最近一次清理验证产物位于 N100：

```text
/tmp/lingxi-lock-cleanup-native-20261215-01
/tmp/lingxi-lock-cleanup-clipboard-20261215-01
```

用户已反馈正常的场景包括终端启动、窗口操作、Firefox 菜单/文件对话框、飞白自启动、
截图以及原生锁屏。实际双屏因没有连接第二块屏幕而后置。用户试用反馈、协议模拟、
GPU 离屏结果分别记录，不能互相替代。

自动认证测试使用私有 PAM 目录和测试模块，没有修改系统 PAM 或尝试用户真实密码。
具体历次日志和 hash 见 [N100 历史验证记录](../N100-TESTING.md)。

## 当前开发顺序

1. 验收标准会话服务与具体会议共享：实际退出/再次启动、诊断、屏幕/窗口共享、取消/停止/再次共享。
2. 完成物理恢复与日常使用验收：双屏、VT、拔插、挂起、锁屏中的恢复；根据可复现问题修改实现。
3. 验收真实应用通知，再按日常痛点接入媒体键、窗口规则与视觉扩展。

自动熄屏、自动锁屏与 XWayland 保持后置。N100 上确认后，才讨论公司笔记本的最终部署。

## 从当前 main 开始

N100 主仓库是 `/home/jzy/code/lingxi`，历史 worktree 用于复现旧版本，不是日常入口。
在已有编译环境构建；保存工作、结束旧会话后从本地 TTY 启动：

```sh
cd /home/jzy/code/lingxi
cargo build --workspace --release --locked
./target/release/lingxi --check-config --config lingxi.toml
./target/release/lingxi install --config /home/jzy/code/lingxi/lingxi.toml
~/.local/bin/lingxi session start
```

当前正式 TOML 和示例已删除旧锁屏的 `backend`、`command`、`restart_limit`、
`startup_timeout_ms` 和 `input.experimental_internal_lock`。已有个人配置要按同样方式迁移。
图片不在 Git 内；换电脑需修改飞白与壁纸路径。`--no-autostart` 用于隔离调试，会禁用飞白自启动。
标准会话的外部依赖、安装预览与诊断见 [会话服务](session-services.md)。
