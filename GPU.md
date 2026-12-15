# GPU 设备反馈与客户端硬件加速

当前版本核对：2026-12-15 main `c46c9e5`。三个后端共享实际 EGL 设备和 DMA-BUF 能力发现；具体客户端是否硬件加速仍需独立确认。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

灵犀自身使用 GPU 合成画面，并不代表它的客户端也使用 GPU。Mesa 的 Wayland EGL
需要从合成器获知渲染设备及缓冲区格式；缺少设备发现路径时，Alacritty 等应用会
回退到 llvmpipe，用 CPU 执行 OpenGL 渲染。

## 共享的能力发布边界

`backend::dmabuf::DmabufCapabilities` 负责三个后端的客户端缓冲分配契约：

```mermaid
flowchart TD
    DRM[DRM 后端 / 已绑定 GBM 设备] --> Cap[DmabufCapabilities]
    Headless[Headless 后端 / 已打开 render node] --> Cap
    Winit[Winit 后端 / 宿主选择的 EGL 渲染器] --> Cap
    EGL[当前 EGLDisplay 的 EGLDevice] --> Cap
    Import[GlesRenderer 可导入的格式与修饰符] --> Cap
    Cap --> Feedback[DMA-BUF default / surface feedback]
    Feedback --> Client[客户端选择 GPU 和分配缓冲]
    Client --> Validate[实际渲染器验证缓冲导入]
```

设备识别优先查询当前渲染器的 `EGLDevice`，取得对应 DRM node，并优先使用同一 GPU
的 render node。反馈的 `main_device` 是设备的 `dev_t`，不是 PCI ID、厂商编号或路径
字符串。代码没有 Intel/AMD/NVIDIA 分支，也不会扫描机器后选择任意的 `card0`。

EGL 设备查询不可用时，DRM/headless 可以使用建立该 EGLDisplay 的明确 GBM 设备。
Winit 没有这一保证，不能拿其他 GPU 来填充反馈。查询明确识别到软件渲染器时，
不采用 GBM 硬件回退。

能力列表来自 `ImportDma::dmabuf_formats()`，包含当前渲染器可采样的客户端格式和
修饰符，包括 external-only 格式。它与 `dmabuf_render_formats()` 的输出渲染目标
能力不同；DRM 输出缓冲分配仍使用后者。

有有效设备和导入格式时，使用 `DmabufFeedbackBuilder` 和
`create_global_with_default_feedback`。Smithay 0.7 实际发布协议 **v5**，客户端可以
绑定 v4 请求 feedback；绑定 v3 的旧客户端获得相同主 tranche 的格式/修饰符。
默认的 surface feedback 使用同一能力列表。当前所有客户端缓冲都参与合成，没有
直接扫描输出的实现，因此不宣称 `SCANOUT` 能力。

能够导入 DMA-BUF、却无法确定设备的旧 EGL/软件环境保留 v3，并明确记录没有
设备反馈的兼容模式；没有任何导入格式时，不发布 DMA-BUF，客户端仍可使用
`wl_shm`。已知设备的 feedback 共享文件创建失败会使初始化报错，不悄悄降级。
客户端提交的每一个 DMA-BUF 仍需实际导入成功才接受。

这里描述的是当前一个活动 GLES 渲染器的契约。完整多 GPU 输出路由、动态切换
渲染器、逐输出的 scanout feedback 和其他图形后端仍需独立设计。硬件无关的设备
查询不等于所有驱动已经过实测。

## 验证

新增 7 项测试覆盖真实 Wayland registry、default/surface feedback 的设备和完整
格式表、tranche 索引和标志、旧客户端、缺少设备及空导入能力。设备选择测试覆盖
EGL 设备优先于不同的 GBM 设备，以及软件渲染器不能冒充绑定硬件。

`scripts/egl-probe.py` 在现有 Wayland 会话中读取协议和真实 GL_RENDERER，没有可见
窗口，不安装任何软件。它可以从标准环境变量读取 socket，也可显式指定。

```sh
python3 scripts/egl-probe.py
```

`scripts/gpu-smoke.py` 使用独立 runtime/config/cache/data，运行 GPU 离屏后端及
Alacritty；可再在该离屏环境内启动 Winit 后端，不接管物理显示器。它核对实际
Alacritty 日志中的渲染器，并采样固定尺寸、30 Hz 文本输出的 CPU。

```sh
python3 scripts/gpu-smoke.py --artifact-dir /path/to/new-artifacts --nested

# 可选：同负载比较前一版，路径由测试者提供
python3 scripts/gpu-smoke.py --baseline /path/to/old/lingxi \
  --artifact-dir /path/to/new-comparison --nested
```

可用 `--render-node PATH` 选择离屏设备，`--seconds` 指定动态负载采样时间。
这些脚本需要已有的 Mesa EGL/GLES、Alacritty，以及可访问的 DRM render node。
固定图形 API 的探针与受控工作负载不能替代所有应用和驱动的日常兼容性验证。

2026-12-02 的 N100 验证：完整 **83 项测试**、Clippy correctness/suspicious 检查和
release 编译通过。相同 1280×720 离屏输出下，最终脚本显式禁止个人服务自启动，
一次 8 秒的 30 Hz 输出对比如下。
CPU 100% 表示一个逻辑核；这些是受控样本，不是通用 benchmark。

| 版本/后端 | Alacritty 渲染器 | 输出负载 CPU | 静态 CPU |
|---|---|---:|---:|
| 修复前 / headless | llvmpipe | 73.87% | 0.00% |
| 修复后 / headless | Intel ADL-N | 2.62% | 0.00% |
| 修复后 / 嵌套 Winit | Intel ADL-N | 2.87% | 0.00% |

两个新后端的 feedback 都对应实际 Intel render node，Alacritty 日志确认硬件
渲染；三个隔离会话都保持客户端映射并完成截图。其他厂商硬件尚未实测。
持久记录：`/home/jzy/code/lingxi-gpu-validation-20261202/comparison-final`。

## N100 试用

GPU 修复与后续运行时/桌面功能均已合入主仓库 main。旧
`/home/jzy/code/lingxi-dmabuf-feedback-20261202` 是开发时的历史 worktree。

保存工作后退出旧灵犀：Super+Shift+E，松开修饰键，再按 Enter。然后从可用 TTY
启动新版本：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

在新会话打开新的 Alacritty；已有自启动脚本会启动飞白。已有 Alacritty/EGL 实例不会
因为另一个目录中编译了新版本而自动改变渲染设备。实际 DRM 会话下的终端输出、
窗口操作、Firefox 菜单和中文输入已有用户正常反馈；实际双屏、恢复和长期运行仍需验收。
GPU 合成/客户端渲染与视频解码是不同路径，视频硬解还取决于 VA-API 驱动、应用和编码格式。
