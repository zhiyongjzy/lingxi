# Lingxi 当前架构

这份文档描述已实现的结构。Lingxi 使用 Smithay 处理 Wayland 协议、输入和图形设备接口；
工作区、布局、动画、焦点和场景策略由本项目实现，没有移植 niri 的实现。

核对日期：2026-12-21；系统登录、原生媒体与通知已接入。功能范围与实机验收状态见
[实现状态](../development/status.md)。这里描述代码结构，不把已实现入口等同于全场景验收。

```mermaid
flowchart TD
    CLI[CLI / TOML 配置] --> State[LingxiState]
    Winit[Winit 嵌套后端] --> State
    Headless[GPU 离屏后端] --> State
    DRM[DRM / libseat / libinput 后端] --> State
    State --> Registry[窗口登记表 / 不可变 WindowId]
    State --> WS[Workspace]
    WS --> Groups[按稳定 OutputId 的 OutputLayout]
    Groups --> Tree[LayoutTree&lt;WindowId&gt;]
    Groups --> Float[输出局部浮动几何和叠放顺序]
    Groups --> Focus[每屏全屏意图 / 记忆焦点]
    State --> Outputs[OutputRegistry / 实际输出拓扑]
    Outputs --> Coordinates[桌面逻辑 → 输出局部 → 物理像素]
    Coordinates --> Scene
    State --> Animation[AnimationManager]
    State --> Scene[可见窗口顺序 / SceneCache]
    Scene --> GLES[GLES / 损伤跟踪 / 输出]
    State --> Lock[NativeLock / 输入与认证状态]
    Lock --> LockUI[缓存的原生锁屏界面与壁纸]
    LockUI --> Scene
    Lock --> Auth[按次启动认证子进程 / 私有 Unix socket]
    State --> Coverage[LockOutputs / 逐输出呈现代次]
    Coverage --> GLES
    IPC[IPC / 配置文件监听] --> Commands[Calloop 类型化命令 / 配置事务]
    Commands --> State
    State --> Capture[捕获来源与权限 / GPU 捕获]
    Capture --> Editor[按需标注客户端]
    Capture --> Portal[外部 Portal / PipeWire]
    State --> Clipboard[最后一项选择内容 / 异步读取与预算]
    State --> Wallpaper[壁纸加载代次 / GPU 缓存]
    Wallpaper --> Scene
    Apps[应用系统通知] --> DBus[D-Bus 接口工作线程]
    DBus --> Commands
    State --> Notifications[通知 ID / 生命周期 / 输出归属]
    Notifications --> Cards[共享逻辑布局 / 缓存的原生卡片]
    Cards --> Scene
```

## 系统登录与运行角色

`crates/lingxi-login` 只处理系统配置、私有 IPC、进程与 PAM session，不依赖字体、图片或 GPU。
低权限 `lingxi --greeter` 使用独立 `Greeter` 状态；三个后端共享设备/绘制基础，以启动时
确定的角色控制服务和输入。greeter 不复用 `locked` 来创建会话，不发布公开 socket，
不启动应用、通知、媒体、Portal 或飞白。共享文本/绘制位于 `src/ui`，密码编辑/擦除位于
无图形依赖的协议组件；锁屏与登录各自管理认证。

用户认证 worker 等待 greeter worker 完整退出后才建立真实 user 会话。用户启动器通过
`src/session/owner.rs` 在服务启动前创建单元的临时归属标记；root 保存 UID、session ID、
owner 和就绪后的 InvocationID，正常退出和异常恢复只清理所属实例，不终止同用户的 SSH。
外观导入由普通用户完成，受控资源目录供 greeter 读取；系统管理器不解析图片。
完整流程、安装与真实验收见 [系统登录](../guides/login.md)。

## 用户服务控制与登录诊断

`src/session/systemd.rs` 集中用户 systemd 的类型化 D-Bus 操作。启动桥先订阅任务与属性事件，启动任务成功且服务 READY 后报告本次实例，随后保持 PAM 生命周期直至服务最终退出。观察期间引用单元，退出释放；连接中断有界重连并重新核对归属。

用户服务的 owner、systemd InvocationID 与 PAM/logind session ID 各有职责。属性快照复核实例身份，清理只处理当前调用拥有的服务。`ExecStopPost` 停止图形 target 时只排入任务，避免与正在退出的合成器互相等待。

`src/session/report` 只读核对系统登录管理器、真实登录会话、用户桌面和通知/共享接口，不自动激活服务。具体边界见 [D-Bus 会话控制](user-systemd.md)。

## 窗口身份与生命周期

原生通知的协议交换使用 freedesktop D-Bus 接口，图像直接进入灵犀场景，不创建平铺窗口或
额外 Wayland 客户端。通知状态由主循环独占；D-Bus 线程通过有界请求和回复接入 Calloop，
图片解码单独异步执行。图片结果核对通知 ID 与代次，不能覆盖已经替换或关闭的消息。
逻辑布局同时提供绘制和鼠标命中；按下/释放成对消费，锁屏和 TTY 暂停不会留下点击状态。
场景明确区分显示、本地截图和外部共享，共享始终排除原生通知。详见 [NOTIFICATIONS.md](../guides/notifications.md)。

标准会话适配位于 `src/session/`，负责安装用户资源、启动 systemd 服务和只读诊断。
原生后端在 Wayland/IPC 就绪后导出环境并发送通知；合成器状态不直接管理 Portal 或
音视频进程。服务依赖、环境归属和退出回收见 [会话服务](session-services.md)。

`ManagedWindow` 保存 Smithay `Window`、不可变的 `WindowId`、所属工作区、输出身份和是否已显示。
登记表按根 `wl_surface` 查找。`WindowId` 是合成器单调分配的身份：隐藏后重新显示保持
同一个 ID；销毁后新窗口获得新 ID，避免客户端协议对象编号复用造成混淆。

创建 toplevel 时先登记，收到真实 buffer 才加入布局。空 buffer 明确表示隐藏；销毁则
移除登记、树叶、浮动元数据、全屏引用、焦点记忆、动画和阴影缓存。窗口创建时记录工作区和输出，延迟显示时保持这两项归属。

## 工作区与布局

工作区 1–5 全局同步切换：两屏显示同一个工作区的各自布局；全屏只占窗口所属屏幕。
每个 `Workspace` 保存全局窗口顺序与工作区焦点记忆，`OutputLayout` 按稳定 `OutputId`
保存各屏的平铺树、浮动几何与叠放顺序、全屏意图和屏幕焦点记忆。窗口登记表是归属
的来源，不再维护一份重复的每屏窗口列表。树叶直接保存 `WindowId`，交换树槽保持
原有分割比，跨屏交换同步更新两个树与窗口归属。

`focused_output` 表示当前操作屏幕，区别于全局工作区和实际键盘焦点。空屏可接收新
窗口。浮动几何持久化为输出局部逻辑坐标，Space/动画使用桌面逻辑坐标，绘制统一
转换为目标输出局部物理坐标，鼠标投递回到 surface-local 坐标。方向聚焦能跨屏；
移向空屏、鼠标跨屏拖动与应用指定全屏输出都更新窗口的输出归属。

拔屏时遍历全部工作区，将失去输出的平铺子树合并到仍连接的输出，保留内部比例，
约束浮动位置并按焦点解决全屏冲突。全部输出断开时保留各组和客户端；重接同端口
恢复身份。已经迁移到其他屏的窗口留在承接屏，避免重接时拉走正在使用的窗口。

`validate_model()` 检查登记与所属工作区/输出一致、窗口唯一、每屏树叶等于已显示的
平铺窗口、浮动/全屏/焦点引用有效。多屏协议、真实 GPU 像素及飞白候选框验证覆盖
负输出原点、模拟缩放、跨屏交互、隐藏工作区迁移及独立帧回调。详见 [MULTI-OUTPUT.md](multi-output.md)。

## 焦点、输入与锁屏

可见窗口必须已显示、属于当前工作区、具有连接的输出且未锁屏。渲染和窗口命中检测共用同一份从顶到
底的顺序。切到空工作区、移动或关闭窗口时，键盘和选择焦点同步更新；XDG Activated
状态也跟随焦点。普通浮动窗口点击交给应用，Super + 左键才启动合成器拖动。

原生锁屏清空普通焦点和 grab，并拦截输入；键盘按下和释放都更新 XKB，鼠标释放也
清除内部按钮状态。`NativeLock` 管理密码编辑和认证任务，界面复用壁纸与文字渲染。
每次提交密码才通过 `Command::spawn` 启动同一个可执行文件的认证模式，PAM 不在
Wayland 事件线程运行；私有 Unix socket 与进程退出事件返回结果，超时终止并回收进程。
只有当前锁屏代次、当前任务的有效成功回复、正常退出和当前输出保护确认同时满足时才解锁。

`LockOutputs` 独立管理各输出的锁屏代次、几何代次和实际呈现确认；新增、替换或恢复
输出必须呈现对应保护帧。确认状态由当前资源可用性与非空输出集合的覆盖情况直接计算，
不保留只会从 false 变成 true 的缓存。后端资源失效和恢复共用一个入口，更新资源可用性、
作废旧保护帧并取消认证；输出增减或几何变化也取消认证、擦除未提交密码。认证完成时
再次核对当前覆盖，丢弃旧结果并结束匹配的任务状态。锁屏只有原生实现，不发布外部锁屏管理接口。
input-method-v2 与虚拟键盘只向明确授权的程序连接提供，模态界面和锁屏期间不转发虚拟按键。
实际多屏、VT 切换和挂起的完整锁屏安全性仍需要实机验证。详见 [NATIVE-LOCK.md](../guides/lock-screen.md)。

## 原生窗口行为与激活

`ManagedWindow.policy` 保存父窗口身份、初始化/显式放置选择、上次浮动几何、最大化
意图和一次待映射激活时间；当前布局归属继续由登记表与 `OutputLayout` 管理。首次
buffer 先经 SDK 更新实际窗口几何，再判断 parent 与已提交尺寸约束、放置和 configure。
有父窗或两维固定的窗口默认浮动；普通父子关系不视作模态。父窗移动时迁移子窗，
显式单独移动子窗仍可找回。父窗 unmap 隐藏子窗并释放无效焦点，remap 恢复其几何；
销毁父窗后清除悬空关系。可见窗口顺序进行有界父子排序，渲染和命中共用它。

浮动位置持久化为输出局部逻辑坐标，平铺往返和 unmap/remap 均保留；再次浮动按
当前输出恢复并约束边界。最大化使用留出 layer 预留区的可用画面，全屏使用完整
输出，两者不删除原平铺槽或浮动几何。平铺/Resizing 等状态经 configure/ack/commit
同步；全屏意图允许在第一次映射前存在，焦点记忆仍必须指向已映射窗口。

原生 move/resize 校验实际 seat、同 serial 的 SDK 隐式 ClickGrab 及被投递输入的
所属窗口。复用已有手势的几何、约束、撤销和跨屏完成；客户端发起的按钮释放交给
SDK 完成隐式 grab，取消时只补一次释放并消费迟到的物理释放，避免残留按下状态。
客户原生边角含单轴 ResizeEdge，与 Super 位置推导的边角来源分开。
不变布局使用 send_pending_configure，显式状态请求仍发送响应；已确认最大化的
内容提交仅在目标几何改变时触发重排，避免 configure/ack/commit 自反馈。


`activation.rs` 处理 xdg-activation，区别于已有 Activated 外观同步。客户端 token
需实际输入来源、seat 和当前客户端焦点，五秒有效期、最多 64 个，并在请求时一次
消费；合成器启动程序提供受控外部 token。锁屏、暂停、帮助/退出控制失效旧凭证。
合法激活切换同步工作区并聚焦目标输出，尚未映射时记录待兑现时间；无有效来源
或过期请求不抢焦点。它不构成 portal 或完整桌面会话管理。详见 WINDOW-BEHAVIOR.md。

## 渲染和后端

三个后端共享状态、场景和输入策略。`RuntimeData` 为事件注册提供状态、Display 与
运行时计数的借用；Winit 和 headless 使用 `CompositorData`，DRM 额外持有设备、seat、
输出和 libinput 状态。Wayland Display 的可读 FD 与 Winit 原生事件源接入 Calloop，
客户端消息、进程退出、后台结果和明确截止时间驱动运行，不再固定每 16 ms 轮询。

每个输出的 `FrameSchedule` 独立持有待处理工作、待提交帧和重试节奏。DRM 完成事件
确认真实提交；Winit 与离屏完成各自的提交。没有像素变化的回调仍能按刷新节奏推进，
动态光标的视觉计时也受输出节奏约束。暂停时释放显示资源，恢复时清理旧事件并重建
队列。逻辑输出在资源成功创建后才发布，避免无实际显示能力的输出成为回调归属。
所有循环检查退出标记，渲染失败限速重试。设计及验收范围见 [RUNTIME.md](runtime.md)。

`OutputRegistry` 保存后端输出键、稳定 OutputId、当前协议输出和 global 句柄；
逻辑几何直接查询 Output/Space。三个后端统一发布输出，移除时先撤下 Space
映射与 layer surfaces，再停用 global，五秒后回收，避免竞争 bind 断开客户端。
`validate_model()` 同时检查登记表与 Space 输出一致、身份唯一且主输出有效。

DRM 的 `DeviceLifecycle` 分别记录 seat 授权、GPU 存在、资源代际可用性和重试
期限。连接器快照与兼容 CRTC 分配不依赖窗口策略；资源重建以同步 KMS reset
和清理旧事件为边界。热插拔与 VT 恢复使用同一条路径，暂停期间的变化在恢复
时重新探测；失败按 250 ms 至 2 s 退避，已知无输出状态不轮询。详见 [OUTPUTS.md](outputs.md)。

输出的启停、模式/刷新率、位置、缩放和旋转由共同的配置解析器生成完整计划；资源准备
成功后才发布。模式失败尝试恢复旧计划，设备不可恢复时保留旧配置并进入明确恢复状态。
输入层的 `SessionControl` 只保存原生后端能力和一次待执行的 TTY 请求；
Ctrl+Alt+F1–F12/XF86Switch_VT 在普通绑定、模态处理和客户端抓取之前识别，锁屏中也可请求。
DRM 后端在键盘锁释放后调用已有 `LibSeatSession::change_vt`，设备状态仍由实际的
PauseSession/ActivateSession 通知驱动；失败不会先停设备。Winit/headless 不启用该能力。
暂停时合成释放重置 XKB 和已转发的键，已消费的键保留到真实释放；若释放发生在另一 TTY，
下次新的按下清理旧消费记录。桌面动作的 IPC/锁屏权限边界保持独立。

`SceneCache` 保持边框、锁屏元素和阴影的稳定身份。HUD 按输出缓存，装饰和阴影按窗口 ID
与输出 ID 缓存；窗口销毁或输出断开时回收相应缓存。每个窗口的内容和弹窗、边框、阴影
形成一个从上到下的绘制组，焦点边框不会覆盖前景对话框。`border_size` 是外侧实色边框的
逻辑像素宽度；零关闭边框和焦点光晕，全屏不绘制边框。活动和非活动窗口分别使用配置的颜色。

媒体控制分为 `media::State` 的有界请求队列、`media::worker` 的单一后台控制器和
`osd::Osd` 的瞬时显示状态。原生 DRM 后端注册工作线程；它按事务解析系统默认节点，
通过 WirePlumber 的 `wpctl` 执行并读取实际音量，不参与音频路由、驱动和播放。
主线程用非阻塞通道提交，最多一个事务在途；后台命令限制输出和等待时间，取消时回收
独立进程组。结果经有界 Calloop 通道返回；暂停/配置变化递增代际，旧结果不能恢复 OSD。

内置媒体动作先于窗口动作和模态处理执行，保留 popup、MRU、布局和截图状态；锁屏只
允许该类型，通用 `exec` 继续禁止。OSD 单独保存一张卡片及到期时间，不进入通知历史；
字体、图标和进度条按输出物理缩放缓存。共同的显示场景入口在桌面、锁屏和选区上绘制
OSD；Screenshot/ScreenCast 场景不加入它。嵌套/离屏后端不启用系统音量控制。
显示层统一按光标、OSD、桌面/锁屏/选区的顺序组成，选区不再单独插入光标；
捕获场景的光标仍由其显式参数决定。

`renderer::decoration` 将客户端提交与圆角样式合为装饰提交，保留最多 16 项的版本映射。
样式变化或旧记录过期时损伤整个根表面，否则转回客户端提交并保留其局部损伤。圆角为零
或着色器不可用时继续使用同一包装元素，通过普通绘制路径输出，避免切换提交计数空间。
独立窗口捕获拥有单独的版本映射，与正常屏幕场景共用装饰实现。不变场景保持零损伤。
圆角通过根 surface 的身份识别，不假设根 surface 永远是渲染列表最后一项。
Layer-shell 的 exclusive zone 决定平铺区域，普通
覆盖层不让位，关闭状态栏后恢复区域。DMA-BUF 经当前渲染器实际导入成功后才接受。

`backend::dmabuf::DmabufCapabilities` 统一从当前 EGL 渲染器取得设备与可导入格式，
为三个后端发布 default/surface feedback。设备查询优先于后端绑定的 GBM 回退；
软件渲染器和未知嵌套设备不会被填入任意硬件节点。客户端采样能力与 DRM 输出
缓冲分配能力分开，没有直接扫描输出时不宣称 scanout。详见 [GPU.md](gpu.md)。

`--headless` 使用 render node、GBM、EGL 和离屏 framebuffer，提供真正的 Wayland socket，
可运行原生客户端、限时退出并导出画面。它不打开 DRM master、seat 或物理输入设备，
不会接管显示器。它能验证协议和图像，不能证明物理输出或拖动手感已经通过验收。

## 配置、捕获与桌面内容

`control::ipc` 的有界 I/O 工作线程处理私有 socket、配置目录监听、文件读取与解析；
通过 Calloop 命令通道进入唯一修改状态的主循环。完整候选先校验，再准备输出资源、
应用配置并递增修订号；错误保留旧状态。授权白名单修改需重启，锁屏时不能修改锁屏设置。
详见 [RUNTIME-CONFIG.md](../guides/configuration.md)。

`capture` 管理稳定窗口/输出来源、冻结选区和复制状态；实际像素工作由共享 GPU 捕获
渲染器完成。区域松手进入 Review，Ctrl+C 发布 PNG，按需启动独立 `lingxi-screenshot`
客户端完成标注。PNG 编码和标注栅格化在 CPU 执行；捕获/显示使用 GPU。
公共 ext 捕获接口连接外部 Portal/PipeWire，标准会话入口通过 systemd 用户服务管理其生命周期。
Screenshot Portal 兼容入口尚未接入，不能与已实现的 ScreenCast 混为一谈。

`clipboard` 与 `clipboard_io` 共用普通选择和授权 data-control 的内容服务，异步读取
最后一项多 MIME 内容并按预算保留，不记录磁盘历史。锁屏隔离后台访问并保留已缓存内容。
壁纸由独立加载代次、后台解码和 GPU 缓存管理；`DesktopView` 在不改变窗口所有权和布局的
前提下暂时隐藏普通窗口。见 [剪贴板](../guides/clipboard.md)、[壁纸](../guides/wallpaper.md)
和 [显示桌面](../guides/show-desktop.md)。

## 会话与剩余边界

`--drm --session` 使用现有系统工具导出 Wayland socket、桌面名称与会话类型供用户服务激活。
标准 `session start` 通过 `lingxi.service` 管理图形 target、Portal 和正常/异常退出。
`SessionEnvironment` lease 仅清理本实例的导出变量；`ExecStopPost` 核对结束中的服务
编号与环境归属，显式请求停止本会话的图形 target。环境已由主进程清空时仍能结束服务；
其他桌面或新实例接管时不会被旧实例清理。请求使用非阻塞的替换事务，取消冲突中的
Portal 启动任务，避免自动回收的竞争以及等待自身停止造成死锁。
飞白由用户自启动脚本启动，授权与启动相互独立。详见 [会话服务](session-services.md)。

IPC、配置热重载、输出排列/缩放和公共 ScreenCast 已有实现；剩余功能与验收统一见
[实现状态](../development/status.md)。客户内容尺寸插值、关闭快照动画、模糊、
最小化、每屏独立工作区与完整跨 GPU 迁移尚未完成。实际多屏、VT/挂起恢复和长期使用
仍需人工验证。XWayland 与自动空闲功能按用户要求后置。

## 快捷键与局部调整

`input::controls::Controls` 保存模式、按键消费、重复计时器、MRU 快照和鼠标手势。
键位先转换成有类型的动作；配置与默认值合并，允许覆盖、解绑或清空默认值。
鼠标和媒体键也经过配置匹配，没有配置之外抢先执行的处理。

方向切换按窗口目标几何寻找相邻窗口；MRU 切换在松开 Alt 前固定候选顺序，
选定后更新访问历史。按下和释放都更新 XKB，已消费按键的释放不发给应用。
重复动作由共享帧循环计时，暂停座席会停止重复并清理修饰键状态。

每个布局分割节点保存自己的比例。调整只访问当前窗口路径上最深的同轴节点，
右侧和下侧窗口增大的符号会反转到左子树比例。调整同时检查子树的递归最小尺寸；
浮动调整使用客户端提交的 XDG 最小/最大尺寸。鼠标 Esc 可回滚手势开始时的几何，
布局拓扑已变化时不覆盖新拓扑。

调整、退出确认、帮助和 MRU 使用缓存的文本内存缓冲区。文字变化时更新缓冲区，
静态提示保持稳定渲染身份。系统字体不可用时有 ASCII 位图后备；锁屏时不绘制提示。

## 输入法授权

`InputMethodPolicy` 从配置的绝对路径读取实际可执行文件身份。三个后端共享
`accept_client`，用内核连接凭据和 `/proc/PID/exe` 判断连接的输入法权限，再把结果
放入 `ClientState`。两个 manager 的过滤器检查这项权限；空白名单仍拒绝所有客户端。
授权与启动方式分离，不强制由灵犀拉起输入法。详见 INPUT-METHOD.md。

文本焦点切换对旧实例发送 leave 并清理 active 状态。共享帧循环和输入路由会释放
没有活跃文本输入时的输入法 grab；通过具体 grab 类型识别，不影响应用 grab。
候选框从 parent-local 光标坐标转换到当前屏幕坐标，避开底边，并发送 frame callback。

默认 HJKL 与方向键映射到相同的 Focus/Move 方向动作；Shift 表示移动，锁屏预留为
Super+Alt+L。键盘路由先用 input_intercept 更新 XKB 与检查绑定，再协调文本输入焦点，
最后 input_forward 转发未消费事件。Super 组合键期间暂时清空文本焦点、解除 IM grab，
保证 Shift 不进入输入法的单键切换逻辑；全部修饰键松开后通过 text-input enter 重新激活。

## 光标、弹窗会话与实际输入投递

光标逻辑状态与绘制资源分开：`CursorState` 保存应用请求，操作光标由当前手势和
模态状态推导，`CursorThemeCache` 缓存主题和动画帧。三个后端复用同一场景入口。

`PopupPolicy` 管理 popup 的主窗口身份、定位和生命周期，Smithay 管理树和实际 grab。
`KeyboardFocus` 表示实际接收输入的 surface，在最终键盘投递边界记录事件凭证。
激活和工作区记忆使用所属主窗口，文本输入和选择焦点跟随实际已送达的焦点。
根窗口坐标转换由 `window_surface_origin` 统一提供。详见 [光标与菜单设计](cursor-popups.md)。
