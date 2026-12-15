# 事件驱动运行时与按输出帧调度

当前版本核对：2026-12-15 main `c46c9e5`。事件驱动调度、输出生命周期、多屏/缩放和原生锁屏已在 main 组合实现。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

本轮基于 main `6c1fb3e`，开发分支 `codex/runtime-scheduling-20261203`。
用户在 N100 初步试用后授权将本轮源码合入主仓库 main。
N100 独立目录：`/home/jzy/code/lingxi-runtime-scheduling-20261203`。
实现使用已缓存的 Smithay 0.7 / Calloop 0.14 / Wayland Server 0.31 公共 API。
没有修改 SDK、飞白、系统配置或正在运行的桌面。

## 设计依据

- [Wayland Display](https://docs.rs/wayland-server/latest/wayland_server/struct.Display.html)
  提供 `AsFd`，应在可读时处理客户端请求，并在发送事件后及时 flush。
- [Smithay WinitEventLoop](https://smithay.github.io/smithay/smithay/backend/winit/struct.WinitEventLoop.html)
  实现 Calloop `EventSource`，包含宿主事件泵需要的生命周期通知。
- [GbmBufferedSurface](https://smithay.github.io/smithay/smithay/backend/drm/struct.GbmBufferedSurface.html)
  的 `queue_buffer` 与真实 page-flip 后的 `frame_submitted` 配对，不能自行假定完成。
  缓存 SDK 的 atomic commit 实现也会为初次 modeset 请求 PAGE_FLIP_EVENT。
- [Wayland frame callback](https://wayland-book.com/surfaces-in-depth/frame-callbacks.html)
  表示合成器允许客户端准备下一帧，不是硬件呈现时间的证明。

## 所有权和职责

```mermaid
flowchart TD
    Events[Wayland / Winit / DRM / libinput / 子进程退出] --> Loop[Calloop]
    Tasks[输入重复 / 提示过期 / 后台结果] --> Loop
    Loop --> Core[LingxiState 状态更新]
    Core --> Frame[每个输出的 FrameSchedule]
    Cursor[动态光标时间] --> Frame
    Frame --> Scene[共享场景与损伤计算]
    Scene --> Submit[后端绘制与提交]
    Submit --> Ack[DRM flip 完成 / 宿主提交 / 离屏完成]
    Ack --> Callbacks[该输出负责的 frame callbacks]
    Callbacks --> Events
```

`RuntimeData` 只暴露状态、Display 和运行时 bookkeeping 的借用。DRM 的设备、
GBM surface 和渲染器仍由 DRM 后端持有；Winit 的窗口与 EGL swap 仍由其后端
持有；离屏目标仍由 headless 后端持有。共享运行时不接管图形资源。

Display 保留在后端数据中。注册的是它的可读 polling FD 的独立副本，避免通过
Generic 的 unsafe 可变访问来修改 Display 或依赖 SDK 私有成员。

主循环先处理状态与可执行绘制，flush 客户端，再等待事件或最早的明确截止时间。
不再为客户端消息固定每 16 ms 检查一次。没有工作和计时任务时允许无限期等待。

后台 PAM 结果通过 LoopSignal 唤醒，退出保护也能唤醒以处理失败结果。
由灵犀启动的子进程通过 Linux pidfd 接入退出事件；不向进程发送信号。只有
pidfd 无法使用的子进程才采用一秒的兼容检查，进程退出后取消这项检查。

## 帧状态

每个 `FrameSchedule` 保存刷新间隔、下一次允许绘制的时间、是否有脏工作、
是否正在等待物理 flip、暂停状态及失败重试节奏。

- 全局窗口/输入状态的脏标记先分发给各输出；之后由各输出独立保留待处理工作。
- pending 状态下收到的新变化不会丢失，也不会再填充一个覆盖旧内容的等待缓冲。
- DRM 只在真实 flip 回调后确认当前提交；然后允许下一次提交。
- 没有像素变化时无需 page flip，仍可按刷新节奏完成合法的客户端回调。
- Winit/离屏的下一次节奏以绘制开始时间为基准，避免 EGL swap 已经等待刷新后
  再额外等待一整个周期。
- 失败重试逐步延长，最长 500 ms；不会使主循环立即重复失败。
- 暂停时停止该输出的调度。恢复时重建 GBM 队列，避免旧的取消 flip 留在 SDK 的
  pending 队列中；成功恢复后才重启调度和输入。

逻辑输出在对应的 DRM/GBM 资源创建成功后才发布。暂停时保留输出描述，释放
已失效的显示资源；恢复时重置设备并清理旧事件，再重新创建资源。首帧和恢复
不依赖事件时间戳与提交时刻的大小比较，避免 modeset 的时间语义造成误判。

动态光标的期限属于视觉工作，应受输出节奏限制。一个尚未完成的 flip 或
低刷新率输出不需要为了主题的每个微小帧间隔单独唤醒。键盘重复、提示过期
和后台结果属于非视觉任务，仍能及时处理。

## Frame callback 归属

一个窗口及其 popup 树根据实际边界覆盖面积选择一个主输出；相同面积时保持
输出顺序。layer-shell 使用其所属输出，输入法候选框与客户光标使用对应位置的
输出。未显示的工作区不获得回调，重新显示后可以继续完成原有请求。

回调沿真实 surface/subsurface 树发送，并包含 popup 树。节奏由后端调度器控制，
不再叠加 SDK 固定的 16 ms throttle；同一回调不会由多个输出分别发送。
这里使用几何归属，没有宣称已实现逐像素遮挡分析或直接扫描输出。

## 验证边界

新增回归检查真实 Wayland FD 唤醒、pidfd 退出唤醒、后台完成唤醒、提示截止时间、
不同刷新率输出独立调度、pending 期间保留工作、失败退避、恢复状态、视觉计时
与刷新节奏合并、跨输出回调归属、隐藏工作区以及没有像素变化的回调。

离屏运行提供 `client_wakeups`、`no_damage` 和 `callback_batches` 统计，
结合固定场景比较空闲唤醒与回调推进。图形资源与真实应用仍须做隔离 GPU 验证。
物理 DRM 首帧、VT 切换、实际输入和长时间运行需要 N100 人工验收。

当前 main 已接入输出热插拔、多屏拓扑、分数缩放和原生锁屏；这些能力在本页
2026-12-03 的初次运行时验证之后陆续合入。presentation-time 协议仍未接入。
Winit 暂时保留保守的全缓冲损伤处理；细化宿主 buffer-age 与遮挡优化留待后续。

## 2026-12-03 隔离验证记录

94 项回归、全部目标类型检查、Clippy correctness/suspicious 检查和 release 编译通过。
现有 GPU、光标、菜单和真实飞白用例保持通过，风格类提示没有当作错误。

同一离屏配置下，使用真实协议客户端得到以下结果：

| 场景 | 已接受的旧版 | 新运行时 |
|---|---:|---:|
| 8 秒无应用，事件循环等待返回次数 | 492 | 1 |
| 同一空闲场景的重绘次数 | 1 | 1 |
| 3 秒不改像素、持续请求回调，收到的回调数 | 181 | 178 |
| 上述客户端的 8 秒会话，重绘次数 | 2 | 2 |

新运行时的回调按模拟输出约 60 Hz 推进；等待次数是事件循环统计，不能等同于
CPU 总占用降幅。实际应用场景也可能因消息即时处理而产生更多事件返回。
本轮证明减少了空闲轮询，没有把没有像素变化的请求变成重复重绘。

Alacritty 的离屏和嵌套 Winit 试用均确认 Intel 硬件 EGL，静态客户端和合成器
采样 CPU 为 0.00%。Firefox/Alacritty 的隔离启动和映射验证也通过。
日志及 JSON：`/home/jzy/code/lingxi-runtime-validation-20261203`。

用户随后重启了物理 DRM 版本，并反馈暂未发现问题。只读核对确认正在运行的
可执行文件与已验证产物一致，灵犀和 Alacritty 的 Intel GPU 渲染引擎有实际活动，
飞白成功绑定原生输入法与虚拟键盘接口。当时终端的 SSH 会话持续输出，因此
这次采样不能证明物理桌面空闲占用的降幅；VT 恢复和长时间使用仍待验收。

## N100 试用

日常使用主仓库 main，包含运行时、输出规则、输入法、光标/菜单、GPU 反馈和
后续桌面功能。历史目录保留旧 release；合并源码不会自动重启正在使用的程序。

保存工作后退出旧灵犀：Super+Shift+E，松开修饰键，再按 Enter。然后从可用 TTY：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

已有最小自启动脚本会启动飞白。检查首帧、终端输入、窗口切换/调整、Firefox 菜单、中文输入、
视频播放，以及静态窗口停止操作后的表现。保存工作后再验收切到另一 TTY 并切回，
确认画面、输入与应用帧回调都能恢复。挂起/热插拔的完整场景仍属于后续阶段。

历史 worktree 可用于复现当时版本，但旧二进制应使用当时的配置；当前主配置可能
包含旧程序不认识的字段。当前日常入口为 main，不部署公司笔记本。
