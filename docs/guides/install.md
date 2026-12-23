# 用户安装与升级

`lingxi install` 部署已编译的 `lingxi` 和 `lingxi-screenshot`，并复用标准会话安装流程。
默认程序目录是 `~/.local/bin`，会话文件位于用户的 XDG 配置、数据和状态目录。
命令使用普通桌面用户执行；不需要 sudo。首次安装可以指定现有配置，后续安装沿用所选
配置、Portal 后端和后端库目录。配置内容继续由用户维护。

## N100 日常流程

在已有编译环境构建两个程序：

```sh
cd /home/jzy/code/lingxi
cargo build --workspace --release --locked
```

编译完成后可以在当前会话中预览：

```sh
./target/release/lingxi install --dry-run
```

保存工作，按 Super+Shift+E，松开修饰键，再按 Enter 退出灵犀。
旧会话结束后安装；已安装过标准会话时只需要一条命令：

```sh
./target/release/lingxi install
```

首次安装或需要选择另一份配置时使用：

```sh
./target/release/lingxi install --config /home/jzy/code/lingxi/lingxi.toml
```

从 N100 本机 TTY 启动，进入新会话后检查：

```sh
~/.local/bin/lingxi session start
```

```sh
~/.local/bin/lingxi session check
```

程序启动和会话诊断见 [标准会话](../design/session-services.md)。安装本身不启动或结束桌面。
现有程序需要保留自执行认证与截图助手的路径，所以应用安装会拒绝运行中的灵犀或同目录
的灵犀辅助进程；预览不会写文件或操作用户服务。

## 参数与已有接口

```sh
lingxi install --help
lingxi install --config /absolute/lingxi.toml --prefix /absolute/user-prefix
lingxi install --portal-backend /absolute/prefix/libexec/xdg-desktop-portal-wlr \
  --backend-library-dir /absolute/prefix/usr/lib
```

`--prefix` 只改变程序安装目录；用户会话文件仍使用 XDG 用户目录。
没有已安装会话时，未指定 `--config` 会尝试 `~/.config/lingxi/lingxi.toml`。
缺少配置或同目录的截图程序会给出错误，需先准备配置并完成整个 workspace 的构建。

`session install --config PATH --apply` 保留为只登记会话资源的接口，不复制程序。
Cargo 的 `install` 可以编译并部署各 crate 的二进制；灵犀的新入口直接部署已有产物，
不要求再次执行 Cargo 构建，也不登记 Cargo 的包管理元数据。

## 安装事务与恢复

程序与会话文件使用同一个安装计划。计划先检查所有目标文件，再保存备份并逐文件原子写入；
两个程序安装为可执行文件，现有配置的权限保留。重复安装跳过内容及权限都相同的文件。
文件写入或用户服务重新加载失败时恢复本次写入的程序、配置和会话文件。

成功输出以及写入后的失败信息会给出备份目录，默认位于
`~/.local/state/lingxi/session-install/`。清单记录目标路径、旧内容备份和权限。
安装过程中若发现用户并发修改，恢复会报告冲突并保留这些修改。
当前提供安装失败时的自动恢复；没有独立的版本切换或手动回退命令。

## 验证

`tests/install.rs` 使用真实 CLI、临时目录和私有服务管理器替身，覆盖预览、重复安装、
配置及后端继承、运行状态拒绝、缺少程序、目标文件类型，以及写入/服务重载失败的恢复。
这些用例不启动实际桌面。原有会话服务回归继续验证启动、退出和 Portal 清理。

2026-12-17 在 N100 验证：上述 8 项 CLI 回归通过，完整 workspace 269 项通过、
19 项专门环境用例跳过；发布版构建无警告。原有私有会话验证的 18 个场景全部通过。
这些验证保留正在运行的桌面，实际用户目录的安装/再次启动留给用户手动验收。
