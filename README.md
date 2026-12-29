# 灵犀

灵犀是用 Rust 开发的 Wayland 合成器，面向个人日常使用。窗口管理、原生界面和系统会话分层实现；输入、DRM/GLES 等基础使用 Smithay，认证和登录会话复用 PAM、logind 与 systemd。

## 当前能力

- 平铺/浮动窗口、全屏/最大化、5 个同步工作区、多屏布局与输出配置。
- 飞白原生 Wayland 输入法接入、光标与菜单、文件对话框和应用激活。
- 原生截图标注、剪贴板内容保留、壁纸、显示桌面、通知、音量与内屏亮度提示。
- 原生锁屏、自研系统登录界面与独立 PAM 会话管理。
- 用户 systemd 会话、Portal/PipeWire 屏幕共享、IPC 与配置热重载。

N100 的单屏日常使用、正确密码登录和冷启动已有用户验收。当前实现与具体限制见 [实现状态](docs/development/status.md)，多屏和恢复场景按记录逐项验证。

## 构建与安装

在已有编译环境、仓库根目录执行：

```sh
cargo build --workspace --release --locked -j 2
./target/release/lingxi install --dry-run --config "$PWD/lingxi.toml"
```

预览通过后，按 [用户安装与升级](docs/guides/install.md) 更新用户程序；系统登录另按 [登录指南](docs/guides/login.md) 安装。N100 已启用开机登录，新机器的安装与开机启用仍是两个显式步骤。

进入桌面后可检查完整会话链：

```sh
lingxi session check
lingxi session check --json
```

键位与配置分别以 [默认键位](docs/guides/keybindings.md) 和 [运行时配置](docs/guides/configuration.md) 为准。图片保持在 Git 仓库之外。

## 文档

文档统一从 [docs/README.md](docs/README.md) 进入：

- [使用指南](docs/README.md#使用指南)：安装、登录、窗口、输入法、截图、锁屏等。
- [架构设计](docs/README.md#架构设计)：后端、渲染、捕获、会话与 D-Bus 控制。
- [开发与验收](docs/README.md#开发与验收)：当前状态、测试方法、稳定化计划和验证历史。

主要源码位于 `src/`；独立截图客户端和系统登录组件位于 `crates/`。构建与验证方法见 [开发与验收](docs/development/testing.md)。
