# 会话启动

灵犀桌面以普通用户运行。外层登录入口负责认证并建立 PAM/logind 会话；原生 DRM 后端通过 libseat 获取显示与输入设备。登录入口与桌面管理方式可以分别选择。

## 四种启动方式

| 方式 | 登录与启动 | 退出后 |
| --- | --- | --- |
| 灵犀登录管理器 | `lingxi-login` 显示登录界面，认证后通过 `lingxi session start` 启动用户服务 | 返回灵犀登录界面 |
| 现有显示管理器 | 从已登记的桌面入口进入；会话启动器使用登录用户运行灵犀 | 返回现有登录界面 |
| TTY 手动启动 | 先登录本地 TTY，再运行 `lingxi session start` | 返回原 TTY shell |
| 嵌套调试 | 在已有图形桌面里运行 `lingxi --winit` | 关闭调试窗口 |

```mermaid
flowchart TD
    Login[登录入口：灵犀管理器、现有管理器或 TTY] --> PAM[PAM 与 logind 用户会话]
    PAM --> Start[lingxi session start]
    Start --> User[用户 systemd：lingxi.service]
    User --> Desktop[灵犀原生 DRM 桌面]
    Desktop --> Apps[应用、输入法与原生界面]
    User --> Services[图形 target 与 Portal 服务]
    Host[已有图形桌面] --> Preview[lingxi --winit 调试窗口]
```

图中服务链表示标准入口。现有显示管理器若使用直接运行模式，桌面由其会话启动器管理。

## 标准用户服务入口

先完成 [用户安装](install.md) 和所需的 [共享服务准备](../design/session-services.md)。
没有显示管理器时，在已经结束其他图形会话的本地 TTY 中运行：

```sh
~/.local/bin/lingxi session start
```

入口拒绝 SSH 启动和重叠图形会话。它通过 D-Bus 启动 `lingxi.service`，确认桌面就绪，并等待本次实例结束；日志由用户 journal 保存。Portal 随图形 target 启停，PipeWire/WirePlumber 作为通用用户服务保留。

已使用登录管理器时，从对应登录界面进入桌面；无需在另一个 TTY 再启动一份会话。

## 现有显示管理器

`lingxi install` 安装用户程序与服务资源，不自动创建现有显示管理器的桌面选择入口。
集成时需要单独登记 Wayland 会话，并由启动器在已认证用户的 PAM/logind 会话中运行灵犀。
使用标准用户服务时，启动器调用 `lingxi session start`，并保持运行直到桌面退出。

也可以由启动器直接运行原生桌面：

```sh
~/.local/bin/lingxi --drm --session --config "$HOME/.config/lingxi/lingxi.toml"
```

此模式直接使用显示与输入设备，`--session` 导出实际 Wayland/IPC 环境；启动器负责桌面进程及其辅助程序的生命周期。该模式下 `lingxi.service` 未运行是正常状态；完整 Portal 启停与异常退出管理由标准服务入口提供。

## 嵌套与离屏调试

```sh
./target/release/lingxi --winit --config lingxi.example.toml --no-autostart
./target/release/lingxi --headless --size 1280x720 --exit-after 2 --snapshot /tmp/lingxi.ppm
```

Winit 在宿主桌面中创建窗口；headless 使用 GPU render node 绘制离屏画面。两者不接管物理 TTY，不操作宿主音量或背光，也不导出正式桌面的服务环境。`--session` 只与 `--drm` 配合。

## 退出与诊断

按 Super+Shift+E，松开修饰键，再按 Enter 确认退出。退出目的地由上面的登录方式决定；原生锁屏保护当前桌面，不能改变外层已登录 shell 的认证边界。

标准服务会话可检查：

```sh
lingxi session check
lingxi session check --json
systemctl --user status lingxi.service
journalctl --user -u lingxi.service -b
loginctl list-sessions
```

`session check` 面向标准服务的安装、实例归属与接口就绪情况。直接运行模式、未安装独立登录管理器或未准备共享服务时，应按所选择的能力解读结果。接口就绪仍需配合实际应用验证。
