# 灵犀实现状态

核对日期：2026-12-30。内屏背光已接入；HP 笔记本部署和重启后的亮度调节已有用户验收。
本文是当前功能、限制和下一步计划的统一入口；专题文档中标明日期的旧测试数量、
二进制 hash 和 worktree 路径是历史记录，不代表当前发布状态。

灵犀在 N100 上已达到个人日常试用的阶段。Firefox、Alacritty、飞白、窗口操作、
截图和原生锁屏已有用户试用反馈。长期稳定性、物理多屏和恢复场景仍需逐项验收，
公司笔记本已更新为可选 GDM 会话，用户确认重新登录与壁纸正常。

## 已实现的功能

下表中的“已实现”表示当前代码已有完整入口与相关验证，不等于所有硬件、应用和
恢复场景均已人工验收。

| 功能 | 当前范围 | 证据与边界 |
| --- | --- | --- |
| 平铺与浮动 | 二叉分割布局、局部宽高比例调整、浮动几何恢复、方向交换和移动 | [窗口行为](../guides/windows.md)、[键位](../guides/keybindings.md)；没有独立的 master-stack 布局模式 |
| 窗口生命周期 | buffer 映射/隐藏/销毁、父子归属、叠放、焦点恢复 | 登记表使用不可变 WindowId，协议回归覆盖生命周期与重复操作 |
| 最大化与全屏 | 最大化占可用区、全屏占所属输出，退出后恢复布局 | 两种状态分别处理；最小化和系统窗口菜单未实现 |
| 工作区 | 5 个工作区，全局同步切换，每屏独立布局和全屏 | [多屏](../design/multi-output.md)；没有每屏独立工作区切换 |
| 多屏与输出规则 | 跨屏聚焦/移动、拔屏迁移；启停、位置、模式/刷新率、缩放、旋转配置 | [输出配置](../guides/configuration.md)；模拟输出与 GPU 回归已做，实际双屏仍待接线验收 |
| 输出恢复 | libseat 暂停/恢复、udev 热插拔、重建与退避重试 | [输出生命周期](../design/outputs.md)；物理拔插、VT/挂起恢复仍待验收，跨 GPU 迁移未实现 |
| 光标与菜单 | 标准/自定义/隐藏/动画光标、popup 定位、抓取、实际子表面输入 | [光标与菜单](../design/cursor-popups.md)；当前使用软件光标 |
| 文件对话框与激活 | xdg-foreign-v2 父子关系、xdg-activation 凭证与工作区/屏幕聚焦 | [对话框](../design/dialogs-and-menus.md)；用户已确认 Firefox Ctrl+O 和菜单操作正常 |
| 原生输入法 | text-input-v3、input-method-v2、virtual-keyboard-v1，程序身份授权与候选框定位 | [飞白接入](../guides/input-method.md)；飞白独立进程，支持随会话启动；旧 text-input 协议与 XWayland 桥接未接入 |
| 原生通知 | 标准 D-Bus 接口、中文卡片、静态图标、默认/通用动作、悬停暂停、内存历史与勿扰 | [通知](../guides/notifications.md)；卡片不参与平铺，不抢键盘；共享过滤和多屏迁移已有入口，真实飞书/浏览器消息仍需人工验收 |
| 媒体键与音量提示 | 内置音量增减、输出/麦克风静音、有界 wpctl 后台控制和瞬时 OSD；长按、锁屏、菜单/模式保持、配置重载与捕获过滤 | [媒体](../guides/media.md)；原生 DRM 后端启用，音频依赖系统 PipeWire/WirePlumber；N100 USB 耳机出声与系统音量调节已有用户反馈；麦克风和其他设备按需验收 |
| GPU 合成与客户端反馈 | GLES、DMA-BUF default/surface feedback、实际缓冲导入检查 | [GPU](../design/gpu.md)；按实际 EGL 设备与格式发现能力，没有厂商特判；不保证所有应用都选择硬件加速 |
| 内屏亮度 | 标准亮度键、可配置步长、长按合并与原生 OSD；按需发现内核背光，通过 logind 控制 | [背光架构](../design/brightness.md)；复用媒体工作线程，无空闲轮询，台式机无背光设备时不执行硬件操作；用户已确认 HP 笔记本重启后亮度调节正常 |
| 事件驱动运行时 | Wayland FD、进程退出、后台结果与截止时间接入 Calloop；各输出独立调度 | [运行时](../design/runtime.md)；空闲不固定 16 ms 轮询，短时回归不等于全天性能基准 |
| IPC 与热重载 | 查询状态/窗口/工作区/输出、配置检查、原子保存重载和错误保留旧值 | [运行时配置](../guides/configuration.md)；授权白名单属于启动期配置，修改需重启 |
| 窗口装饰 | 配置边框宽度、活动/非活动颜色、圆角和阴影；静止窗口响应装饰热重载 | [架构](../design/architecture.md)；装饰保留客户端局部损伤，GPU 回归覆盖零宽度/零圆角、捕获和对话框叠放 |
| 截图与标注 | 区域/窗口/屏幕截图；区域松手显示工具栏、Ctrl+C 复制；箭头、框、中文文字、撤销/重做、PNG 保存 | [截图交互](../guides/screenshots.md)；区域选区限定一个屏幕，标注由同仓库独立 Rust 客户端完成 |
| 屏幕共享 | 标准 ext 捕获接口、整屏/单窗口、SHM/DMA-BUF，接 Portal/PipeWire | [捕获架构](../design/capture.md)；公共 ScreenCast 已隔离验证，Firefox/Teams 基本共享已有用户反馈，取消/再次共享和对端组合继续验收 |
| 剪贴板 | 普通复制粘贴、primary selection、最后一项多 MIME 内容保留、授权后台 data-control | [剪贴板](../guides/clipboard.md)；内存缓存，无历史列表，内容大小与读取时间有上限 |
| 壁纸与显示桌面 | 原生 PNG/JPEG 壁纸、4 种显示方式、每屏覆盖、配置重载；Super+D 显示/恢复 | [壁纸](../guides/wallpaper.md)、[显示桌面](../guides/show-desktop.md)；没有动画壁纸或图形选图器 |
| 原生锁屏 | 压暗壁纸、时间/用户/键盘状态、按次启动的 PAM 认证、当前输出覆盖确认；资源/拓扑变化取消认证 | [锁屏](../guides/lock-screen.md)；用户已试用可用，物理多屏和恢复仍需验收 |
| 会话入口与自启动 | DRM 原生、Winit 嵌套、GPU headless；标准用户服务、就绪通知；环境与会话结束分别核对归属，退出时显式停止图形 target | [会话服务](../design/session-services.md)；飞白最小自启动保留；退出竞争有私有 systemd 回归 |
| D-Bus 会话控制与诊断 | 类型化用户服务、冷启动定义加载、任务/属性监听、有界重连、实例清理；登录链与共享/通知只读检查 | [会话控制](../design/user-systemd.md)；私有总线和真实 systemd 独立单元验证，修复版安装后的实际冷启动与恢复继续验收 |
| 系统登录 | root 管理器、独立 PAM session worker、低权限原生 greeter；可换壁纸、纯色、头像与 UI 缩放；按实例回收用户服务 | [系统登录](../guides/login.md)；N100 已完成安装、正确密码和冷启动验收；安装命令仍保持显式启用，恢复场景另行验证 |
| 用户安装 | `lingxi install` 部署已编译的两程序、登记用户会话，沿用配置和后端选择；预览、目标校验和写入/服务重载失败恢复 | [安装](../guides/install.md)；N100 既有安装入口已有用户反馈；本轮实现使用私有 D-Bus 安装回归，应用前退出灵犀 |

## 代码入口

系统登录代码位于 `crates/lingxi-login`，共享有界协议与外观数据位于
`crates/lingxi-login-protocol`，普通权限的前端/外观入口位于 `src/login`。
`src/ui` 提供共享字体与绘制基础，`src/session/owner.rs` 管理单元的临时归属标记。

| 职责 | 主要实现 |
| --- | --- |
| 窗口/工作区/跨屏策略 | [compositor/mod.rs](../../src/compositor/mod.rs)、[workspace.rs](../../src/compositor/workspace.rs)、[multi_output.rs](../../src/compositor/multi_output.rs)、[window_policy.rs](../../src/compositor/window_policy.rs) |
| 输入、菜单与激活 | [input/mod.rs](../../src/input/mod.rs)、[controls.rs](../../src/input/controls.rs)、[session.rs](../../src/input/session.rs)、[popups.rs](../../src/compositor/popups.rs)、[activation.rs](../../src/compositor/activation.rs)、[foreign.rs](../../src/compositor/foreign.rs) |
| 运行时和设备恢复 | [runtime.rs](../../src/backend/runtime.rs)、[frame.rs](../../src/backend/frame.rs)、[drm_outputs.rs](../../src/backend/drm_outputs.rs)、[output_lifecycle.rs](../../src/backend/output_lifecycle.rs) |
| 配置/IPC | [config/mod.rs](../../src/config/mod.rs)、[outputs.rs](../../src/config/outputs.rs)、[configuration.rs](../../src/compositor/configuration.rs)、[control/ipc.rs](../../src/control/ipc.rs) |
| GPU、场景与壁纸 | [dmabuf.rs](../../src/backend/dmabuf.rs)、[scene.rs](../../src/renderer/scene.rs)、[decoration.rs](../../src/renderer/decoration.rs)、[wallpaper_loader.rs](../../src/compositor/wallpaper_loader.rs)、[renderer/wallpaper.rs](../../src/renderer/wallpaper.rs) |
| 捕获、标注与共享 | [capture.rs](../../src/compositor/capture.rs)、[capture_protocol.rs](../../src/compositor/capture_protocol.rs)、[截图客户端](../../crates/lingxi-screenshot/src/main.rs)、[会话适配](../../src/session/mod.rs) |
| 剪贴板与锁屏 | [clipboard.rs](../../src/compositor/clipboard.rs)、[native_lock.rs](../../src/compositor/native_lock.rs)、[lock_outputs.rs](../../src/compositor/lock_outputs.rs)、[auth/process.rs](../../src/auth/process.rs) |
| 通知状态、协议与原生卡片 | [notifications](../../src/notifications/mod.rs)、[D-Bus](../../src/notifications/bus.rs)、[输出与输入](../../src/compositor/notifications.rs)、[卡片渲染](../../src/renderer/notifications.rs) |
| 媒体控制与瞬时反馈 | [媒体队列](../../src/media/mod.rs)、[后台控制](../../src/media/worker.rs)、[结果应用](../../src/compositor/media.rs)、[OSD](../../src/osd.rs)、[原生绘制](../../src/renderer/osd.rs) |
| 用户服务控制与诊断 | [systemd.rs](../../src/session/systemd.rs)、[login.rs](../../src/session/login.rs)、[report](../../src/session/report.rs) |
| 会话导出与飞白自启动 | [session_environment.rs](../../src/backend/session_environment.rs)、[服务资源](../../resources/session)、[自启动例子](../../scripts/autostart.example.sh) |

## 确认尚未实现或尚未完成的部分

| 项目 | 当前情况 | 优先级 |
| --- | --- | --- |
| 会话服务实机验收 | 标准安装/start/check、图形 target 和退出清理已实现；用户已验证标准入口与 Firefox/Teams 基本共享，取消/停止/再次共享等组合仍需记录 | 持续验收 |
| TTY 切换快捷键 | 原生 DRM 会话识别 Ctrl+Alt+F1–F12/XF86Switch_VT，输入层排队、后端调用 libseat，锁屏与菜单抓取中也生效；Winit/headless 不切换系统 TTY | 普通桌面切走/返回已由用户验证；锁屏和登录界面的恢复继续验收 |
| 物理恢复与长期使用 | 旧安装版本已有连续约 44 小时、0 次服务重启的只读观测；新实现的长期使用、双屏/不同缩放、拔插、VT、挂起与锁屏中恢复仍需完整验收记录 | 与会话集成并行验证 |
| 系统桌面便利功能 | 通知、音量、麦克风静音和内屏亮度提示已内置；状态栏、外屏亮度、播放控制和图形设备切换尚未接入 | 按实际需求安排；没有额外开发控制中心 |
| 窗口扩展 | 最小化、系统窗口菜单、按应用自动放置规则、每屏独立工作区、另一套布局模式 | 按实际痛点安排 |
| 视觉效果 | 圆角/阴影和位置动画已有；客户内容尺寸插值、关闭快照动画与背景模糊没有完成。相关动画参数/模糊字段存在不代表效果已接入 | 后置 |
| 捕获扩展 | 应用调用 Screenshot Portal 的兼容接口、独立光标元数据流、增量损伤优化 | 后置；当前自研截图和公共 ScreenCast 已有实现 |
| 其他协议与硬件 | presentation-time、相对鼠标/指针约束等尚未接入；硬件光标、直接扫描输出、完整跨 GPU 迁移没有完成；其他厂商硬件未实际验证 | 按应用与硬件需求独立评估 |
| 自动空闲与兼容 | 自动锁屏、自动熄屏、挂起协调与 XWayland | 按用户决定后置，当前不依赖 XWayland |
| 开机登录验收 | N100 正确密码、系统安装和冷启动已验收；注销/重登、登录界面中的 TTY 与故障恢复继续验收 | 基本部署已完成，按场景补恢复记录 |
| 公司笔记本 | HP ZBook 已使用 Ubuntu 构建部署 7a0fba4，可选 GDM 会话与原桌面共存；用户确认重启后亮度和 Edge 正常 | 壁纸和飞白配置保留；Edge 代理为用户级配置，多屏与恢复继续验收；该机尚未单独部署灵犀屏幕共享后端 |

## 锁屏与会话边界

当前只有原生锁屏；没有外部客户端启动、管理协议和配置模板。
PAM 每次提交在新进程中执行，主事件循环不等待认证；密码不放入命令参数、环境、日志或 IPC 状态。
错误、超时、过期回复、暂停与进程异常保持锁定。第一版没有复杂 MFA、指纹或密码更新界面。

合成器自身退出仍受启动它的登录会话约束。从已经登录的 TTY shell 手动启动，
退出或崩溃可能返回原 shell；单靠内置锁屏无法把已登录 shell 变成新的登录边界。
最终图形会话部署要明确退出后回到哪里及是否需要重新认证。已新增独立 `lingxi-login` 系统组件创建真正的登录边界；系统安装与启用开机服务分开。
低权限 greeter 与 user 经 PAM 登记，旧前端完全退出后才接管设备。N100 的正确密码和冷启动已验收；登录界面中的 TTY、注销/重登与故障恢复仍按 [系统登录验收](../guides/login.md) 分别记录。

## 验证记录如何阅读

默认回归、私有 D-Bus/协议集成、GPU 离屏验证与用户实机反馈分别记录。
测试命令见 [开发与验收](testing.md)，历次结果见 [验证历史](validation-history.md)。
2026-12-21 的开发记录写于系统部署前；同日后续安装、正确密码和冷启动已由用户验收。
本轮 2026-12-23 的会话控制验证另行记录，不把旧程序的运行时间算作新实现的实机验收。
初轮 workspace 回归为 365 项通过；后续冷启动修复回归为 367 项通过、0 项失败、24 项忽略，
真实用户 systemd 独立单元也通过。已安装版本的冷启动误判在私有总线上复现；临时加载定义后，
用户已确认进入桌面。永久修复 `b928114` 已更新用户程序和系统前端副本，重新登录与完整会话检查通过；
修复后的整机冷启动在下次正常重启时继续复验。
详见 [冷启动修复记录](validation-history.md#2026-12-23-冷启动登录回归修复) 与
[初轮验收记录](validation-history.md#2026-12-23-登录与会话管理收尾)。

2026-12-29 内屏背光控制的完整 workspace 为 377 项通过、0 项失败、24 项忽略，
原生亮度 OSD 的 GPU 回归及实际用户服务中的 logind 会话路径检查通过。
详见 [背光验证记录](validation-history.md#2026-12-29-内屏背光控制)。

2026-12-30 已完成 HP 笔记本的 Ubuntu 原机构建、动态库和 NVIDIA 离屏启动验证，
用户确认整机重启后亮度调节与 Edge 使用正常。详见 [笔记本部署验收](validation-history.md#2026-12-30-hp-笔记本部署与亮度验收)。

## 当前开发顺序

1. 安装本轮程序后，验收系统登录的注销/重登和恢复。
2. 接上第二屏，验证不同缩放、拔插、跨屏输入和锁屏中的恢复。
3. 验收真实通知与会议共享的取消/停止/再次共享。

自动锁屏、自动熄屏与 XWayland 继续后置；公司笔记本保留可选 GDM 会话与原桌面共存。

## 从当前 main 开始

N100 主仓库为 `/home/jzy/code/lingxi`。在已有环境构建工作区，使用 [用户安装](../guides/install.md) 和 [系统登录升级](../guides/login.md#n100-升级已启用的登录系统) 更新相应安装副本。

本轮修改包括系统登录启动桥，需要同时更新用户程序和 root 拥有的前端副本；编译和提交本身不会替换运行中的程序。
个人配置和图片保持在仓库之外的运行边界；图片不提交 Git，换机器时调整飞白和图片路径。
