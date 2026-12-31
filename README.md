# 灵犀

灵犀是用 Rust 开发的 Wayland 合成器，面向日常使用。窗口管理、原生界面和系统会话分层实现；输入、DRM/GLES 等基础使用 Smithay，认证和登录会话复用 PAM、logind 与 systemd。

## 当前能力

- 平铺/浮动窗口、全屏/最大化、5 个同步工作区、多屏布局与输出配置。
- 原生 Wayland 输入法接入、光标与菜单、文件对话框和应用激活。
- 截图标注、剪贴板内容保留、壁纸、显示桌面、通知、音量与内屏亮度提示。
- 原生锁屏、独立系统登录界面与 PAM 会话管理。
- 用户 systemd 会话、Portal/PipeWire 屏幕共享、IPC 与配置热重载。

当前实现、限制和验证范围见 [实现状态](docs/development/status.md)。

## 构建与安装

在仓库根目录构建；依赖与配置准备见 [用户安装与升级](docs/guides/install.md)：

```sh
cargo build --workspace --release --locked -j 2
./target/release/lingxi install --dry-run --config "$HOME/.config/lingxi/lingxi.toml"
```

安装预览通过后，结束旧会话再应用更新。程序构建、用户安装和系统登录启用分别进行。

## 启动与使用

灵犀支持独立登录管理器、现有显示管理器、TTY 手动启动和嵌套调试。启动方式与退出后的会话边界见 [会话启动](docs/guides/session.md)；独立开机登录见 [系统登录](docs/guides/login.md)。

标准用户服务会话可用以下命令检查安装、实例和接口状态：

```sh
lingxi session check
lingxi session check --json
```

默认键位见 [快捷键](docs/guides/keybindings.md)，配置与控制命令见 [配置与 IPC](docs/guides/configuration.md)。

## 文档

文档统一从 [文档导航](docs/README.md) 进入：

- [使用指南](docs/README.md#使用指南)：安装、启动、登录、窗口、输入法、截图与锁屏。
- [架构设计](docs/README.md#架构设计)：后端、渲染、捕获、会话与 D-Bus 控制。
- [开发与验收](docs/README.md#开发与验收)：实现状态、测试方法、稳定化计划和验证历史。

主要源码位于 `src/`；独立截图客户端、图片处理与系统登录组件位于 `crates/`。图片和运行配置由使用者自行管理。
