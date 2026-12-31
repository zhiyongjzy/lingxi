# 用户安装与升级

`lingxi install` 部署已编译的 `lingxi` 和 `lingxi-screenshot`，并登记标准用户会话资源。
默认程序目录为 `~/.local/bin`；会话配置、数据和备份使用 XDG 用户目录。以普通用户执行，不需要 sudo。

## 构建与配置

构建环境需提供 Rust 和所启用后端的开发库：Wayland、EGL/GLES、GBM、DRM、libinput、libudev、libseat，以及字体、键盘和 PAM 相关依赖。软件包名称按发行版选择；构建产物需与目标系统的 libc 和动态库兼容。

在仓库根目录构建整个工作区：

```sh
cargo build --workspace --release --locked -j 2
```

首次安装先将 `lingxi.example.toml` 复制为自己的配置，例如 `~/.config/lingxi/lingxi.toml`，再填写实际的输入法和图片路径。已有配置继续维护，不必重新复制示例。

## 安装与升级

运行中的桌面内也可以预览安装计划：

```sh
./target/release/lingxi install --dry-run --config "$HOME/.config/lingxi/lingxi.toml"
```

应用前保存工作并结束旧灵犀会话。使用 Super+Shift+E，松开修饰键，再按 Enter 确认；随后在 TTY 或 SSH 中安装：

```sh
./target/release/lingxi install --config "$HOME/.config/lingxi/lingxi.toml"
```

已经登记过会话时，可省略 `--config`，沿用原配置和后端选择：

```sh
./target/release/lingxi install
```

安装不启动桌面。完成后按 [会话启动](session.md) 从登录界面重新进入，或在本地 TTY 使用 `~/.local/bin/lingxi session start`。
更新独立登录管理器或其系统前端副本时，另按 [系统登录升级](login.md#升级已启用的登录系统) 停止并更新系统组件。

编译、安装和运行是三个状态。新构建不会替换已安装程序；安装完成后，运行中的旧实例也需退出再启动。

## 参数与共享依赖

```sh
lingxi install --help
lingxi install --config /absolute/path/lingxi.toml --prefix /absolute/user-prefix
lingxi install --portal-backend /absolute/prefix/libexec/xdg-desktop-portal-wlr \
  --backend-library-dir /absolute/prefix/usr/lib
```

`--prefix` 只改变程序安装目录；用户会话资源仍使用 XDG 目录。
没有已安装会话且未指定配置时，尝试 `~/.config/lingxi/lingxi.toml`。缺少配置或同目录的截图程序会给出错误。
后续安装沿用已选择的配置、Portal 后端和库目录。

屏幕共享另需 xdg-desktop-portal、兼容的 wlr 后端、GTK 后端、PipeWire 和 WirePlumber；版本与准备步骤见 [共享服务](../design/session-services.md)。

`session install --config PATH --apply` 只登记会话资源，不复制程序。
Cargo 的 `install` 可以编译并部署各 crate 的二进制；灵犀的安装入口部署已有产物，并统一处理用户服务资源。

## 安装事务与恢复

安装计划先检查全部目标，再保存备份并逐文件原子写入。重复安装跳过内容和权限相同的文件。
现有配置权限保持原样；文件写入或用户服务重载失败时，恢复本次写入的程序、配置与会话文件。

备份默认位于 `~/.local/state/lingxi/session-install/`，清单记录目标路径、旧内容和权限。
恢复时遇到用户并发修改会报告冲突并保留修改。当前提供安装失败的自动恢复，没有独立版本切换命令。
安装拒绝运行中的灵犀及同目录辅助进程，以保持自执行认证与截图程序的路径有效；预览不写文件或操作服务。

## 验证

`tests/install.rs` 使用真实 CLI、临时目录和私有服务管理器，覆盖预览、重复安装、配置继承、运行状态拒绝、目标校验和失败恢复。
检查安装后的标准服务会话可运行 `lingxi session check`；测试方法与历史结果见 [开发与验收](../development/testing.md) 和 [验证历史](../development/validation-history.md)。
