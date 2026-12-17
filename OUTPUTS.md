# 输出生命周期：架构设计与第一阶段

当前版本核对：2026-12-17。热插拔/座席恢复与输出规则已组合实现，原生 TTY 快捷键已接入。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

本轮基于 `2dacc13`，在 `codex/output-lifecycle-20261203` 开发。
先设计输出身份、逻辑坐标和资源恢复，再实现同一渲染 GPU 上的显示器热插拔。
开发与自动验证不切换正在运行的 N100 桌面。

用户随后启动了本轮物理 DRM 版本并反馈初步使用正常。只读检查确认运行的
二进制与 release 产物一致，灵犀/Alacritty 有 Intel GPU 渲染活动，飞白成功
连接原生输入法接口。用户已授权合入主仓库 main 并推送；拔屏和 VT 恢复的
实机结果单独验收，不能由启动成功推断。

## 问题和目标

当前输出只在启动时创建；udev Changed 没有处理逻辑。每个输出放在原点，
指针和窗口布局直接取第一块屏幕，输出 global 没有保存销毁句柄。
VT 激活重建旧 connector/mode，不会重新探测暂停期间的变化；恢复失败也
没有独立的重试截止时间。这些假设必须集中清理。

显示器和应用的生命周期不同。拔屏不能销毁窗口、窗口 ID、工作区布局树、
浮动状态或客户端连接。没有显示器也是可等待的状态，不是退出条件。

## 所有权

```mermaid
flowchart TD
    Events[udev / libseat / 恢复截止时间] --> Life[设备生命周期协调器]
    Life --> Probe[DRM 连接器快照与兼容 CRTC 分配]
    Probe --> Prepare[DRM / GBM 资源准备]
    Prepare --> Registry[核心 OutputRegistry]
    Registry --> Space[Smithay Space / wl_output / xdg-output]
    Registry --> Policy[逻辑坐标 / 主输出 / 窗口和输入恢复]
    Prepare --> Frames[每个资源的 FrameSchedule]
    Frames --> Flip[真实 DRM flip]
```

- `OutputRegistry` 位于合成器核心。它持有稳定的逻辑 OutputId、后端输出键、
  当前 Smithay Output、wl_output global 和已停用 global 的回收期限。
- 输出键由后端提供。DRM 使用设备身份与连接器名称；Winit/headless 使用各自
  的固定键。重新连接同一端口保留逻辑 ID，但旧协议对象不会变成另一块输出。
- 输出逻辑几何以 Smithay Output 的 mode/transform/scale 与 Space 映射为准，
  不建立另一份不断同步的矩形缓存。核心提供主输出、可用区域和指针投影查询。
- DRM backend 持有 DRM/GBM/EGL、connector/CRTC、缓冲队列和帧调度器。
  核心输出登记表不持有设备 FD，也不调用 KMS ioctl。
- 生命周期协调器区分 seat 授权、设备存在和资源是否可提交。
  “当前没有输出”与“当前没有 seat 授权”不能共用一个布尔变量。
- 工作区仍保留当前五个全局工作区与窗口身份模型。后续多屏工作区归属属于
  独立策略变化，不能由 DRM 连接器的遍历顺序决定。

## 重配置流程

1. udev 事件只标记该 GPU 需要探测，连续事件合并。非当前渲染 GPU 的事件
   不影响它。seat 暂停期间保留探测需求，恢复时重新读取连接器与模式。
2. 完整读取快照。读取错误不能被解释为“所有屏幕已拔掉”；保留可用状态并
   安排退避重试。真实 disconnected/no-mode 则明确不纳入可用输出。
3. 每个连接器的候选 CRTC 来自其所有 encoder 的 possible_crtcs。
   分配必须兼容且唯一，优先稳定已有分配，并处理贪心算法会漏掉可用屏幕的
   情况。没有可分配资源的端口保留诊断，不抢占同一 CRTC。
4. 快照及分配未变化时保持现有资源；不因每次 Changed 都重置显示器。
   模式或拓扑改变、恢复要求或坏链路才建立新的资源代际。
5. 新代际使用公开 SDK 的同步设备重置作为边界：停止旧调度，暂停 DRM
   device，再释放旧 surface，激活并同步重置 KMS，清理旧事件，随后创建
   新 surface/GBM 队列。先暂停再释放避免旧 surface 析构访问已变化的连接器。
6. 仅为准备成功的资源发布逻辑输出。连接仍在但资源失败的输出安排重试；
   无连接器时进入无输出等待，依赖新事件唤醒，不固定轮询。
7. 一次提交逻辑输出变化，然后恢复窗口几何、指针和正常输入，最后开始
   新资源的帧提交。真实 flip 仍是提交完成的依据。

本阶段的资源代际以整个渲染 GPU 为边界。Smithay 的 per-surface 模式设置
可能相互冲突；全设备同步重置给旧提交和新 CRTC 分配建立明确边界。拓扑变化
时可能短暂重建该 GPU 的其他输出，普通客户端提交和无变化的 udev 事件不
走这条路径。后续可在保留相同不变量的前提下实现更细粒度的原子重配置。
不能用固定睡眠、假定 flip 成功或事件时间戳比较替代这条边界。

恢复失败使用显式截止时间和有上限的退避。重复激活不重建健康资源；失败后
即使没有第二次激活事件也能重试。GPU 设备被移除时停止访问失效设备并撤下
输出，不承诺本轮实现跨 GPU 迁移或在新设备上重建全部 EGL 客户端资源。

## 协议与桌面策略

- 新资源成功后才发布 wl_output；保留 global 句柄。
- 输出移除时先从 Space 撤下并发送必要的 surface leave，再 disable_global。
  按 Wayland Server 的公开建议等待几秒再 remove_global，避免并发 bind
  把正常客户端断开。旧 global 的回收计时仅在有待回收对象时存在。
- 同一仍连接的输出只更新 mode/scale/location，不重复发布 global；实际
  断开后重连则创建新协议输出，稳定的逻辑 OutputId 仍可识别同一端口。
- 输出默认按稳定顺序水平排列，几何不能重叠在原点。窗口平铺仍由显式主
  输出承载；独立多屏工作区、跨屏窗口归属和缩放配置留待下一阶段。
- 相对指针投影到实际输出矩形的并集；不能用包围矩形允许指针留在屏幕间
  的空洞。绝对设备映射使用明确的目标输出及其全局位置。
- 主输出改变或尺寸改变时取消旧拖动/重复状态，重新约束浮动窗口并重排
  当前工作区。隐藏工作区的浮动窗口也必须在随后显示时可找回。
- 没有输出时保留应用和工作区内容，停止绘制与视觉计时，清理交互焦点。
  恢复输出后重新布局、建立焦点，完成之前等待的帧回调。
- layer-shell 尊重请求的输出；无明确目标时使用主输出。输出移除时向该
  输出的 layer surfaces 发送 closed 并清理弹窗/焦点，让客户端处理重建。
  暂停/恢复但逻辑输出未变时不关闭正常 layer surfaces。

## 验证

纯逻辑回归覆盖兼容且唯一的 CRTC 分配、稳定输出身份、重复事件合并、
暂停期间变化、恢复重试、无输出等待和设备移除。真实协议客户端回归覆盖
global_remove、竞争 bind、重新加入输出、窗口/工作区保留、layer 关闭、
非零输出原点和指针不能停留在屏幕间隙。既有输入法、菜单、GPU 与运行时
回归也必须保持通过。

headless/Winit 验证不能代替真实 KMS。N100 人工验收包括拔屏/重接、TTY
切换/返回，以及暂停期间改变显示器连接状态。先保留已验收二进制与 SSH
通道，再进行人工试用；公司笔记本部署仍需用户后续明确确认。

## N100 试用

原生 DRM 输入通过 `SessionControl` 将 Ctrl+Alt+F1–F12/XF86Switch_VT 排成一次请求；
键盘更新 XKB 并消费功能键的按下/释放，DRM 后端在键盘锁释放后调用已有 libseat 会话。
实际设备暂停/恢复仍由 libseat 通知驱动，不在请求时提前暂停。请求失败只记录日志，
未锁屏时另显示短暂提示；普通窗口、工作区和锁屏状态不因请求改变。
Winit/headless 不启用这条系统控制路径；不会新增 seatd 服务或更换已有 logind 后端。

当前功能已合入 main；保存工作并退出当前灵犀后，从可用 TTY 启动：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

已有自启动脚本会启动独立飞白进程。先检查终端输入、窗口操作、Firefox 菜单与中文输入。
再测试拔掉显示器后重新接上、切到另一个 TTY 后返回启动灵犀的 TTY，以及
暂停期间拔屏/重接。应用、工作区和焦点应能恢复，终端无需重新启动。

热插拔测试拔掉 HDMI/DP 视频线，等待 5–10 秒再接回原接口。
原生 DRM 会话使用 Ctrl+Alt+F1–F12 切换 TTY。这里指 F1 等功能键，
不是键盘 Fn 修饰键。先执行 `cat /sys/class/tty/tty0/active` 记录当前编号。
例如当前为 tty1，就按 Ctrl+Alt+F3 切到 tty3，再按 Ctrl+Alt+F1 返回。
换一个当前未使用的 TTY 作为目标；另分别测试锁屏中切换和菜单打开时切换。
锁屏回来仍需密码，普通会话回来应能输入、移动鼠标并继续更新窗口。

也可使用系统已有的 chvt 测试。确认当前运行在 tty1 后，以下命令会切到 tty3，再自动返回：

```sh
sudo sh -c 'chvt 3; sleep 8; chvt 1'
```

返回后检查鼠标、键盘、中文输入和浏览器页面是否继续更新。分别通过两项
后，将等待时间改为 20 秒，在 tty3 期间拔屏并重接，验证暂停期间拓扑变化。
如果从其他 TTY 启动灵犀，应将命令末尾的 1 改为实际的启动 TTY 编号。

日志中的 `output configuration applied` 表示资源准备和逻辑发布完成，
不单独证明首帧已被物理显示器呈现。

测试日志可由启动时的 stderr 重定向保存。历史 worktree 和对应旧配置可以复现
当时版本，不应让旧二进制直接读取新增字段的当前主配置。此项验收不安装系统服务或更改显示管理器。

## 依据

- [Smithay DrmDevice](https://smithay.github.io/smithay/smithay/backend/drm/struct.DrmDevice.html)：
  activate(true)/reset_state、CRTC/connector/plane 所有权。
- 已缓存 Smithay 0.7 源码：atomic reset 使用 ALLOW_MODESET 同步提交；
  DrmDevice 的 per-surface 资源需要明确的重配置边界。
- [Smithay UdevEvent](https://smithay.github.io/smithay/smithay/backend/udev/enum.UdevEvent.html)：
  Changed 通知设备变化，具体连接器需要重新探测。
- [Linux KMS](https://docs.kernel.org/gpu/drm-kms.html)：连接器热插拔、可用模式
  和 link-status BAD 后重新 modeset 的要求。
- 已缓存 drm-rs 0.14：ResourceHandles::filter_crtcs 与 encoder::possible_crtcs。
- Wayland Server 0.31 DisplayHandle 文档：先 disable_global，再延迟
  remove_global，允许已知 global 的客户端完成竞争 bind。
