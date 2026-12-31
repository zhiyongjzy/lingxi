# 截图、标注与屏幕共享

2026-12-15：截图/标注与公共 ScreenCast 已实现，服务部署改用标准 systemd 用户会话和 D-Bus 激活；区域交互以 CAPTURE-UX 为准。
当前功能与限制见 [实现状态](../development/status.md)，历次测试结果见 [验证历史](../development/validation-history.md)。

区域截图的后续交互已优化为“松手显示小工具栏，Ctrl+C 复制退出，标注按需进入”，
当前交互和验证见 [截图与标注](../guides/screenshots.md)。本页保留共享架构与首版历史验收记录。

## 架构决定

捕获目标与权限由合成器管理，GPU 捕获渲染由三个后端共用。原生截图选择是有界的模态交互；标注编辑器是同仓库的独立 Rust Wayland 客户端，使用普通窗口、文本输入与输入法机制。Portal/PipeWire 为独立会话服务，首选验证发布版 xdg-desktop-portal-wlr 0.9.0。继续直接依赖 crates.io Smithay 0.7，无 dependency patch。

CaptureTarget 使用稳定 OutputId / WindowId；每次捕获记录实际来源对象与约束代次，旧目标失效不能转移到新屏幕或新窗口。快捷键、IPC、ext 协议进入同一控制器。主循环独占模型与 EGL renderer；图像编码、磁盘 IO、客户端 pipe 写入放到后台。

小型控制请求使用现有有界 IPC；图像使用私有句柄/共享缓冲传递，不进入 1 MiB JSON 响应。编辑器输出的 PNG 由合成器持有剪贴板数据源，关闭编辑器后仍能粘贴。临时资源随请求和进程生命周期回收。

捕获渲染统一定义输出局部逻辑坐标、捕获像素坐标及正向图片原点。窗口捕获独立绘制 surface 树与所属 popup，不裁切可见桌面。首版区域选择限定单屏；屏幕/窗口来源包含缩放、旋转、有效尺寸和代次。预览与标注导出使用同一对象模型和坐标变换。

## 交付范围

- 区域、屏幕、窗口截图，冻结选择，光标选项。
- 独立编辑器：箭头、矩形、文字、颜色、线宽/字号、选择删除、撤销/重做、PNG 保存和图片复制。
- 中文字体与 Wayland IME 实测；先验证 egui/eframe，再扩展标注功能。
- ext-image-capture-source-v1、ext-image-copy-capture-v1、获准客户端的 ext-foreign-toplevel-list-v1。
- Portal ScreenCast 与 PipeWire 整屏/窗口共享，取消、停止、目标变更/销毁、锁屏、缓冲和进程退出处理。
- Screenshot Portal 兼容保持后置；自研截图不依赖 D-Bus。

捕获与输入法/虚拟键盘权限分开。已有锁屏优先于捕获，锁定与 seat 暂停取消未完成选择和普通画面捕获。共享会话停止提供普通桌面；不会把锁屏 surface 当作普通窗口来源。

## 验证与实施顺序

先建立捕获核心及编辑器 IME/GPU 验证，再完成选区和标注输出，随后接 ext 协议及 Portal/PipeWire。每一阶段补足真实行为回归与像素测试；复用隔离的离屏 harness。

验收覆盖：实际像素与尺寸、负屏幕原点、分数缩放/旋转、窗口遮挡/菜单、中文 preedit/commit、复制后退出、IO 失败、取消/锁屏/拔屏、缓冲尺寸与格式、重复共享与较长共享结束后的释放。自动测试不替代真实双屏或物理交互；新版本不自动替换当前 DRM 会话。

具体依赖版本、命令和历史测试结果记录在下方；当前实现与验收范围见实现状态。

## 已实现的交互

Print 框选区域；Alt+Print 截当前窗口；Ctrl+Print 截鼠标所在屏幕。区域截图先冻结
当前屏幕，左键拖选松手后显示 Copy / Annotate / Cancel 小工具栏，可重新拖选。
Ctrl+C 或 Copy 将原图放入 Wayland 剪贴板并退出；E 或 Annotate 才打开标注编辑器。
Esc 或右键取消且不修改旧剪贴板。内部图片管道用于合成器与编辑器交接，无需手动传图。
窗口/屏幕快捷键默认直接打开编辑器；IPC 的 --no-edit 可选择直接复制。

编辑器提供箭头、矩形、文字、颜色、线宽、字号、选择/移动/删除、撤销/重做和缩放。
文字通过普通 text-input-v3/输入法路径输入，已用飞白实际输入“你好”。点“复制图片”
更新剪贴板；点“完成并复制”更新后关闭。关闭编辑器后仍能粘贴图片。PNG 保存采用
原子创建，已有文件不会被覆盖。保存和 PNG 编码在后台完成；画面预览复用同一标注模型。

```mermaid
flowchart LR
  K[快捷键 / IPC] --> C[合成器捕获控制器]
  C --> G[共享 GPU 捕获渲染]
  G --> R[区域松手进入 Review]
  R -->|Ctrl+C / Copy| P[原图进入剪贴板并退出]
  R -->|E / Annotate| E[独立 Rust 标注编辑器]
  G -->|窗口或整屏默认编辑| E
  E --> P2[标注图更新剪贴板]
  A[浏览器等应用] --> D[公共 Portal / D-Bus]
  D --> B[独立共享后端与来源选择]
  B -->|标准 ext 捕获协议| C
  B --> W[PipeWire 视频流]
  W --> A
```

普通截图不需要 Portal。屏幕共享后端需要 `[capture].trusted_executables` 明确授权，
应用通过 Portal 请求，选择界面由同仓库 Rust 客户端提供。这里的授权与输入法、
虚拟键盘、锁屏权限分别管理。窗口捕获独立渲染根表面及其 popup，其他窗口遮挡不会
进入截图；仅在光标实际属于目标窗口时包含该光标。

## 构建与共享使用

在已有编译环境运行 `cargo build --workspace --locked --release -j 2`，把 `lingxi` 和
`lingxi-screenshot` 放在同一目录。普通截图继续直接使用正式配置，不依赖 Portal。

共享使用 [标准会话服务](session-services.md)：安装发行版 Portal/PipeWire 依赖，
按 [用户安装](../guides/install.md) 登记用户资源，再按 [会话启动](../guides/session.md) 进入标准服务会话。原来的飞白自启动保留。用 `lingxi session check` 查看当前实例
授权、公共 ScreenCast 来源、Wayland/PipeWire socket 和会话管理器状态。

会话服务取代旧的 `capture-services.py` 和 `prepare-capture-config.py`，这两个脚本已经删除。
Portal 前端和 GTK 后端复用标准用户服务，wlr 使用标准 D-Bus 名按需激活；退出和异常退出
回收图形服务及所属环境。详细的职责、备份、环境归属、版本要求和诊断见会话服务文档。

在浏览器发起共享，分别选择屏幕和单窗口，测试取消、停止及再次共享。
共享时切换工作区，单窗口来源应继续显示该窗口；遮挡不会变成其他窗口的内容。
锁屏或 TTY 暂停停止共享，恢复桌面后重新发起。真正的会议对端收到画面仍需人工验收。

```sh
./target/release/lingxi msg state
./target/release/lingxi msg screenshot --kind screen --no-edit
./target/release/lingxi msg screenshot --kind window --target WINDOW_ID --cursor
```

IPC 回复表示请求已接收；`state.capture.clipboard_image` 表示当前持有图片剪贴板。
通过 SSH 查询可显式传 `--socket PATH`；标准会话也会向用户管理器导出 `LINGXI_SOCKET`。
图片数据不进入 JSON 响应。

`prepare-capture-runtime.py` 保留为隔离测试的依赖准备工具，写入 `.runtime-deps/`；
日常部署优先使用发行版软件包。历史捕获运行前缀使用未修改的 wlr 0.9.0、Portal 1.22.1
和 WirePlumber 0.5.19。主程序继续依赖 crates.io Smithay 0.7.0。

历史结果见 [验证历史](../development/validation-history.md)。

## 当前边界

区域选择限定单个屏幕；真实双屏、物理拔插/VT 与具体会议应用仍需用户实测。
窗口/输出约束用稳定身份校验，拔除或锁屏不会静默切到另一来源。
首版发送保守的全帧损伤，DMA-BUF 直接 GPU 写入，SHM 兼容路径会读回像素。
PNG 编码和标注栅格化使用 CPU 后台任务；编辑器显示与捕获渲染使用 GPU。

独立光标元数据流尚未实现；支持隐藏或嵌入光标，wlr 0.9 也仅发布这两种模式。
应用调用 Screenshot Portal 的兼容接口仍后置，首版自研截图与公共 ScreenCast 已实现。
自动锁屏、灭屏和挂起协调尚未接入。
