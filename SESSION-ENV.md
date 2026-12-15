# 原生会话环境导出与 Super 子表面手势

2026-12-15：原来的会话导出和手势修复已合入 main；本轮标准会话服务、环境归属及异常退出清理见 [会话服务](docs/session-services.md)。文件对话框与菜单已有用户试用反馈。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

基线：861db2b；分支 codex/pointer-session-20261204。

后续对话框与菜单修复包含本页全部改动，均已合入主仓库 main。
用户已确认 Ctrl+O 恢复；对话框叠放和菜单焦点的新修复、回退方式见
[DIALOG-MENU.md](DIALOG-MENU.md)。下方 ac1 验证记录是已保存的上一版候选。

用户确认原生拖动、调整大小、最大化与全屏正常。通过启动器启动 Firefox 在当前
工作区新开窗口符合用户期望，不要求强制复用已有窗口；xdg-activation 仍处理应用
明确发出的有效激活请求。创建窗口与激活既有窗口是两个不同操作。

## Super 手势

surface_under 返回实际命中的 surface，可能是渲染子表面。窗口登记表按 toplevel
根表面查找，不能用命中的子表面直接查询它。Super 手势入口改用已有 surface_window
统一归属解析；输入投递仍使用实际子表面及其局部坐标。共享手势、释放消费和原生
请求校验保持现有接口，无 Firefox 或硬件特判。

真实 Wayland 子表面测试先在旧代码复现 Super 左键不起作用；修复后验证 Super
移动/缩放、按键消费，以及原生子表面拖动的完整按钮按下/释放。

## Ctrl+O / 用户服务环境

最初的问题是：TTY 启动的直接子进程获得 Wayland 环境，但 D-Bus/systemd 用户
服务缺少 WAYLAND_DISPLAY，GTK portal 因 cannot open display 失败。
已对当前 N100 会话导出实际 socket、桌面名称和会话类型，并恢复失败的 GTK portal；
不安装软件，不重启浏览器或当前合成器。用户随后确认文件对话框与菜单操作正常。

长期入口改用 `lingxi session start`。原生后端在 ListeningSocket 和控制 IPC 注册成功后、
启动 autostart 之前调用 session_environment 适配模块，把实际 Wayland/IPC socket、
XDG_CURRENT_DESKTOP=Lingxi、XDG_SESSION_TYPE=wayland 和本实例标识导出到 D-Bus/systemd。
同时清空旧 DISPLAY；不传播 GTK/Qt 强制后端、输入法白名单或整个进程环境。

调用系统现有 dbus-update-activation-environment --systemd，使用结构化 argv，不经
shell，不新建包依赖。初始化最多等待两秒，超时终止并回收所创建的辅助进程，失败
显式记入日志。运行后不新增轮询，也不让协议/渲染状态直接管理 portal 进程。

--session 必须配 --drm；默认未启用。winit/headless 与配置检查不会调用环境导出。
仅使用该参数仍是手动启动模式。标准服务入口进一步管理 graphical-session.target、
Portal 启动顺序和正常/异常退出清理；不自动注册 display-manager 入口。

测试使用独立辅助程序验证 argv、失败和超时回收，不修改真实用户 D-Bus 环境。

## 历史验证（2026-12-04）与当前试用

141 项测试通过，包含原有 GPU/飞白回归、真实子表面 Super/原生手势和隔离导出辅助
进程/CLI 范围验证。当前 GTK portal 已运行，公共 Settings.Read 返回成功；文件选择
当时等待用户验证；用户随后确认 Ctrl+O 与菜单功能正常。

在用户自行退出当前灵犀后，于 TTY 启动当前 main：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

Firefox 切浮动后，在内容区 Super+左键拖动、Super+右键缩放；原生标题栏和边缘操作
同时回归。原方式启动飞白。普通启动 Firefox 继续在当前工作区新开窗口；多屏实际
验收仍按用户要求后置。

发布候选 SHA-256：`ac1e63ed25b02210ecd945c193a9b911fe8c5ea8c5c614892795b5c225c3bfc2`。
格式、全目标编译、Clippy correctness/suspicious 和发布配置检查通过；已有风格建议
仍保留。30 秒隔离 Firefox/Alacritty 检查保留两个映射窗口，调度 308 次。空闲 8 秒
一次调度/绘制，帧回调试验完成 178 个回调、两次绘制。此数据是回归检查，不是通用
性能基准。原生 --session 的实际重启验收由用户执行，自动测试不修改真实用户服务。
