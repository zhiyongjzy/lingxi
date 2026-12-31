# 输出生命周期

热插拔/座席恢复与输出规则已组合实现，原生 TTY 快捷键已接入。
当前功能与限制见 [实现状态](../development/status.md)，历次测试结果见 [验证历史](../development/validation-history.md)。

输出身份、逻辑坐标与资源恢复由共享生命周期模型处理。同一渲染 GPU 上的热插拔、
暂停/恢复和输出规则使用同一规划入口；物理拔插与 VT 恢复需要独立验收。

## 问题和目标

早期实现只在启动时创建输出，默认使用第一屏与原点，缺少 Changed 事件、global
撤销与恢复重试。当前生命周期模型统一处理这些状态，重新探测暂停期间的变化，
并在恢复失败时安排有界退避。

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

headless/Winit 验证不能代替真实 KMS。实机验收包括拔屏/重接、TTY 切换/返回，
以及暂停期间改变显示器连接状态。

## 实机验证

按 [用户安装](../guides/install.md) 与 [会话启动](../guides/session.md) 进入桌面。物理显示、输入、TTY、拔插和锁屏恢复分别验收；历史结果见 [验证历史](../development/validation-history.md)。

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
