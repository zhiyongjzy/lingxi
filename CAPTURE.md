# 截图、标注与屏幕共享

当前版本核对：2026-12-15 main `c46c9e5`。截图/标注与公共 ScreenCast 已实现，服务部署仍由手动脚本完成；区域交互以 CAPTURE-UX 为准。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

区域截图的后续交互已优化为“松手显示小工具栏，Ctrl+C 复制退出，标注按需进入”，
当前交互和验证见 [CAPTURE-UX.md](CAPTURE-UX.md)。本页保留共享架构与首版历史验收记录。

本轮基线为 main cc31175；开发 worktree 为 codex/capture-20261210。用户已授权本轮一起实现截图、基础标注和屏幕共享。自动锁屏、灭屏与挂起协调保持后置；公司笔记本部署仍需用户最后明确确认。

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

先建立捕获核心及编辑器 IME/GPU 验证，再完成选区和标注输出，随后接 ext 协议及 Portal/PipeWire。每一阶段补足真实行为回归与像素测试；优先复用现有 N100 离屏 harness。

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

## 构建与当前 N100 试用

本轮候选目录：`/home/jzy/code/lingxi-capture-20261210`，分支 `codex/capture-20261210`。
2026-12-11 合入 N100 主仓库 main，2026-12-15 已随最新 main 推送。旧目录是历史验证产物。
上述开发目录保留已验证的二进制与私有配置；当前物理桌面没有被自动重启，主仓库的
运行中二进制没有被替换。公司笔记本部署仍需最终确认。

```sh
# 在已有编译环境构建；同时产出两个二进制
cargo build --workspace --locked --release -j 2
```

部署时将 `lingxi` 与 `lingxi-screenshot` 放在同一目录；也可用 `[capture].editor`
指定编辑器命令。首版默认字体从已有系统字体中读取，不附带 Qt。

普通截图可直接使用 main 的正式 lingxi.toml；共享试用还需要准备捕获依赖和授权配置。
历史候选目录有旧运行文件，main 不会自动继承它们。需要共享时，在 main 中按本页准备
脚本生成 .runtime-deps/capture-config，再保存工作、结束旧会话，从本地 TTY 启动：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session \
  --config .runtime-deps/capture-config/lingxi.toml --no-autostart
```

飞白继续按原来的方式启动。本配置由 main 的 `lingxi.feibai-n100.toml` 复制生成，
基础文件不会被准备脚本覆盖；用此调试命令时飞白需手动启动。先测 Print、Alt+Print、Ctrl+Print，确认原图可粘贴到支持图片的应用；
添加中文/箭头/矩形，复制后关闭编辑器，再次粘贴。先取消一次区域选择，确认普通
点击、输入、应用菜单和窗口焦点继续正常。

需要测试浏览器共享时，在灵犀打开的终端运行：

```sh
python3 scripts/capture-services.py
```

该开发用辅助进程启动所需的 PipeWire/WirePlumber，并运行独立共享后端和 Portal。
已有 PipeWire/WirePlumber 会话会复用。运行期间替换当前用户的 Portal 端点，配置明确
把 ScreenCast 交给 wlr，GTK FileChooser 保留；Ctrl+C 回收辅助进程自己启动的服务。
它不安装系统包、不修改个人配置；正常发行打包应交给标准 D-Bus/用户服务管理。
`--session` 为 GTK 等 D-Bus 激活的客户端导出显示环境，不能省略后再假设文件选择可用。

然后在浏览器发起屏幕共享，分别选择屏幕和单窗口，测试取消、停止及再次共享。
共享时切换工作区，单窗口来源应继续显示该窗口；遮挡不会变成其他窗口的内容。
锁屏或 TTY 暂停会停止共享，恢复桌面后需要重新发起。

查询状态及仅复制原图：

```sh
./target/release/lingxi msg state
./target/release/lingxi msg screenshot --kind screen --no-edit
./target/release/lingxi msg screenshot --kind window --target WINDOW_ID --cursor
```

IPC 回复表示请求已接收；`state.capture.clipboard_image` 表示合成器当前持有图片剪贴板。
通过 SSH 查询时，可按原有 IPC 规则显式传 `--socket PATH`；图片数据不放入 JSON 响应。

重新准备运行依赖与配置（仅 N100/Arch；其他发行版使用其对应的软件包）：

```sh
python3 scripts/prepare-capture-runtime.py
python3 scripts/prepare-capture-config.py \
  --base-config /home/jzy/code/lingxi/lingxi.toml
```

所有文件写入候选 `.runtime-deps/`，不使用 sudo。外部共享后端为未修改的发布版
xdg-desktop-portal-wlr 0.9.0（源码提交 3b81ace）；Portal 1.22.1、WirePlumber 0.5.19。
主程序继续使用 crates.io Smithay 0.7.0，无 patch、fork 或 vendoring。

## 历史验证记录（2026-12-10）

在 N100 运行完整普通、GPU、真实 Firefox/飞白回归，共 **200 passed，0 failed**。
此前明确保留的三个 Smithay 0.7 锁屏问题仍被排除，没有计入通过项：
`rejected_lock_object_cannot_unlock_a_locked_session`、
`destroyed_surface_releases_the_canonical_output_for_replacement`、
`duplicate_output_alias_is_rejected_without_exposing_the_session`。
这些是旧外部锁屏路径的历史排除项；当前源码已删除该路径及对应测试，不能把它们当作当前忽略项。

新增验证覆盖来源身份失效、Print/Alt+Print/Ctrl+Print、按下/释放配对、取消与焦点恢复、
上下像素顺序、窗口遮挡与 popup、旋转/1.5 缩放的冻结选区、格式与缓冲大小校验、
静止画面等待及锁屏停止。真实编辑器使用 Mesa Intel(R) Graphics (ADL-N)，飞白中文
preedit/commit、标注导出和退出后的剪贴板都已验证；新独立客户端收到完整 PNG。

公共 Portal 请求与真实 PipeWire 消费者通过：

| 场景 | 实际结果 |
| --- | --- |
| 整屏 / 单窗口，SHM | 各收到 10 帧，9 次内容变化 |
| 整屏 / 单窗口，DMA-BUF | 各收到 10 帧 GPU 缓冲，9 次内容变化 |
| 取消与重复共享 | 正确取消，并能再次建立会话 |
| 共享中改成 1.25 缩放、90° 旋转 | 收到新约束及格式变化；40 帧，最终 720×1280 |
| 持续共享 | 300 帧，299 次内容变化，随后正常销毁 |
| 共享中锁屏 | 普通桌面来源停止，消费者确认停止 |

这些是功能回归，不能作为性能基准或全天稳定性的证明。主要产物在 N100
`/tmp/lingxi-capture-portal-test-20261210g/`；完整回归日志为
`/tmp/lingxi-capture-full-test-20261210.log`。`scripts/capture-smoke.py` 可在独立 D-Bus、
私有 runtime 与 GPU 离屏后端复现上述测试，不接管物理 seat。

实际试用服务脚本也在独立会话验证：公共 ScreenCast 同时发布屏幕/窗口来源，
GTK FileChooser v4 保持可用；退出后自行启动的 PipeWire socket 和服务均已回收。
验证目录为 `/tmp/lingxi-capture-services-20261210-1ic34sh1/`。

release 构建、配置检查及格式检查通过；Clippy correctness/suspicious 检查通过，
现有及新增风格建议未宣称全部清零。发布文件 SHA-256：

- lingxi：`a9bc97741ec1c59f90425704df72f917c9a8e598797057dc173b1f998c781b02`
- lingxi-screenshot：`671cdfcede3fc4f6119243990d89a17cd75d0ffaf3d05184373953f20a599f52`

## 当前边界

区域选择限定单个屏幕；真实双屏、物理拔插/VT 与具体会议应用仍需用户实测。
窗口/输出约束用稳定身份校验，拔除或锁屏不会静默切到另一来源。
首版发送保守的全帧损伤，DMA-BUF 直接 GPU 写入，SHM 兼容路径会读回像素。
PNG 编码和标注栅格化使用 CPU 后台任务；编辑器显示与捕获渲染使用 GPU。

独立光标元数据流尚未实现；支持隐藏或嵌入光标，wlr 0.9 也仅发布这两种模式。
应用调用 Screenshot Portal 的兼容接口仍后置，首版自研截图与公共 ScreenCast 已实现。
自动锁屏、灭屏、挂起协调和公司笔记本部署继续保持此前确定的优先级。
