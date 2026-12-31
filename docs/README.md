# 文档导航

[项目首页](../README.md) · [当前状态](development/status.md)

文档按功能与会话模式组织，命令使用通用路径。使用指南回答如何操作；架构设计说明职责与接口；开发与验收按方法、结果和日期记录。

## 使用指南

- [用户安装与升级](guides/install.md)
- [会话启动](guides/session.md)
- [系统登录与外观](guides/login.md)
- [默认键位](guides/keybindings.md)
- [配置与 IPC](guides/configuration.md)
- [窗口行为与应用激活](guides/windows.md)
- [飞白输入法](guides/input-method.md)
- [截图交互](guides/screenshots.md)
- [剪贴板](guides/clipboard.md)
- [壁纸](guides/wallpaper.md)
- [显示桌面](guides/show-desktop.md)
- [通知](guides/notifications.md)
- [媒体键与音量](guides/media.md)
- [原生锁屏](guides/lock-screen.md)

## 架构设计

- [整体架构](design/architecture.md)
- [用户 systemd 的 D-Bus 控制](design/user-systemd.md)
- [会话服务与屏幕共享](design/session-services.md)
- [会话环境与生命周期](design/session-environment.md)
- [事件循环与帧调度](design/runtime.md)
- [输出生命周期](design/outputs.md)
- [屏幕与工作区](design/multi-output.md)
- [GPU 与 DMA-BUF 反馈](design/gpu.md)
- [内屏背光控制](design/brightness.md)
- [截图、标注与捕获](design/capture.md)
- [光标与弹出菜单](design/cursor-popups.md)
- [对话框与菜单输入](design/dialogs-and-menus.md)

## 开发与验收

- [当前实现状态](development/status.md)
- [构建与验证方法](development/testing.md)
- [稳定化与后续计划](development/stabilization.md)
- [历次验证记录](development/validation-history.md)
