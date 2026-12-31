# 灵犀实现状态

本文是当前功能、限制和后续计划的统一入口。专题文档中的旧测试数量与 hash 仅表示当次验证。

灵犀已有日常桌面所需的主要入口；协议回归、GPU 验证与实机反馈分别记录，长期运行、多屏和恢复场景继续逐项验收。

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
| 媒体键与音量提示 | 内置音量增减、输出/麦克风静音、有界 wpctl 后台控制和瞬时 OSD；长按、锁屏、菜单/模式保持、配置重载与捕获过滤 | [媒体](../guides/media.md)；原生 DRM 后端启用，音频依赖系统 PipeWire/WirePlumber；实际音频路由与设备效果分别验收 |
| GPU 合成与客户端反馈 | GLES、DMA-BUF default/surface feedback、实际缓冲导入检查 | [GPU](../design/gpu.md)；按实际 EGL 设备与格式发现能力，没有厂商特判；不保证所有应用都选择硬件加速 |
| 内屏亮度 | 标准亮度键、可配置步长、长按合并与原生 OSD；按需发现内核背光，通过 logind 控制 | [背光架构](../design/brightness.md)；复用媒体工作线程，无空闲轮询，台式机无背光设备时不执行硬件操作；背光键已有实机反馈，驱动与设备范围按需验收 |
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
| 系统登录 | root 管理器、独立 PAM session worker、低权限原生 greeter；可换壁纸、纯色、头像与 UI 缩放；按实例回收用户服务 | [系统登录](../guides/login.md)；安装与开机启用分别进行；正确密码、重登、冷启动及恢复分别验收 |
| 用户安装 | `lingxi install` 部署已编译的两程序、登记用户会话，沿用配置和后端选择；预览、目标校验和写入/服务重载失败恢复 | [安装](../guides/install.md)；私有 D-Bus 安装回归覆盖事务和失败恢复；应用前退出灵犀 |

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
| 其他协议与硬件 | presentation-time、相对鼠标/指针约束等尚未接入；硬件光标、直接扫描输出、完整跨 GPU 迁移没有完成；设备和驱动的完整兼容范围仍需实机验证 | 按应用与硬件需求独立评估 |
| 自动空闲与兼容 | 自动锁屏、自动熄屏、挂起协调与 XWayland | 按用户决定后置，当前不依赖 XWayland |
| 开机登录验收 | 独立管理器的安装、正确密码与冷启动有实机记录；重登、TTY、故障恢复分别验证 | 持续验收 |

## 锁屏与会话边界

原生锁屏按次启动 PAM 认证进程，主事件循环不等待认证；错误、超时和过期回复保持锁定。
外层登录入口负责认证边界：登录管理器退出后返回登录界面，TTY 手动启动退出后返回已登录 shell。详见 [会话启动](../guides/session.md)。

## 验证记录

默认回归、私有 D-Bus/协议集成、GPU 离屏测试和实机操作分别记录。
命令见 [开发与验收](testing.md)，历次结果见 [验证历史](validation-history.md)。
最近的功能回归包含内屏背光、原生 OSD、登录冷启动定义加载和用户服务生命周期。

## 当前开发顺序

1. 持续验收冷启动、注销/重登及登录管理器恢复。
2. 验证实际多屏、不同缩放、拔插、跨屏输入和锁屏中的恢复。
3. 验证真实通知及会议共享的取消、停止、再次共享和对端变化。

自动锁屏、自动熄屏与 XWayland 保持后置。

## 构建与更新

在仓库根目录构建工作区，按 [用户安装](../guides/install.md) 更新程序；系统组件更新另按 [系统登录升级](../guides/login.md#升级已启用的登录系统) 执行。
编译、安装和运行版本分别核对。图片与运行配置由使用者维护。
