# 标准会话与屏幕共享服务

灵犀使用现有 xdg-desktop-portal、xdg-desktop-portal-wlr、PipeWire 和 WirePlumber。
合成器实现捕获协议、权限和窗口/屏幕策略；外部服务实现公共 D-Bus 接口和视频流。
正常使用不再运行 `capture-services.py` 或手动替换 Portal 进程。

## 职责与启动顺序

| 组件 | 职责 |
| --- | --- |
| 灵犀 | ext 捕获协议、来源身份、实际像素、锁屏停止共享、后端程序身份授权 |
| systemd 用户服务 | 会话就绪顺序、服务启动/退出、异常进程回收、日志 |
| xdg-desktop-portal | 应用使用的 `org.freedesktop.portal.ScreenCast` 公共 D-Bus 接口 |
| xdg-desktop-portal-wlr | 把公共请求接到灵犀的 Wayland 捕获接口，创建 PipeWire 视频流 |
| lingxi-screenshot | 共享来源选择界面；同一程序也提供截图标注 |
| PipeWire / WirePlumber | 视频流与客户端权限、独立于灵犀的音视频会话服务 |
| xdg-desktop-portal-gtk | 文件选择及其他通用 Portal；保留 Firefox Ctrl+O 等路径 |

```mermaid
sequenceDiagram
    participant U as 本地会话入口
    participant S as systemd 用户管理器
    participant L as 灵犀
    participant P as Portal 前端
    participant W as wlr 后端
    participant A as Firefox / Teams
    U->>S: lingxi session start
    S->>L: 启动 Type=notify 服务
    L->>S: 导出实际 Wayland / IPC 环境，READY=1
    S->>S: graphical-session.target 就绪
    S->>P: 启动标准 Portal 前端
    P->>W: 按 D-Bus 名激活共享后端
    A->>P: 公共 ScreenCast 请求
    W->>L: 获准的 ext 捕获请求
    L-->>W: 指定屏幕或窗口的 GPU / SHM 缓冲
    W-->>A: PipeWire 视频流
```

`src/session/` 只处理安装、启动和诊断，不保存窗口或 EGL 状态。
`backend/session_environment.rs` 在 Wayland socket 和控制 IPC 注册完成后导出
`WAYLAND_DISPLAY`、`LINGXI_SOCKET`、桌面名称、会话类型和当前实例标识，并清空旧 `DISPLAY`。
合成器发送就绪通知后，Portal 才能开始连接它。不把用户的整个环境导入服务管理器。

启动入口只传入已有的 XDG_SESSION_ID、XDG_SEAT 和 XDG_VTNR，使 systemd 服务中的
libseat/logind 连接正确的原登录会话和座席。这些字段属于外层登录，退出灵犀时保留。
原生入口拒绝 SSH 启动；实际启动应来自本地 TTY 或登录管理器。

`lingxi.service` 使用 `BindsTo=graphical-session.target` 和 `Before=`，复用系统图形会话边界。
标准 Portal 前端、GTK 后端和 wlr 后端通过 `PartOf=` 随图形 target 停止。wlr 使用标准
服务名及 `Type=dbus`，同一公共 D-Bus 名只保留一个服务实例。

合成器的环境 lease 只清理自己导出的变量；`ExecStopPost` 单独负责结束本次用户服务。
它核对服务仍在退出且 `InvocationID` 匹配，允许正常退出时环境已清空的情况；其他
实例或桌面接管后不清理其状态。随后以 `--no-block --job-mode=replace` 显式停止
图形 target，替换与退出冲突的 Portal 启动任务。非阻塞请求避免等待绑定到自身的停止
事务；环境清理失败时也会尝试结束 target。`StopWhenUnneeded=yes` 保留为自动回收机制。

清理先比较实例标识和桌面名称，旧实例不能清掉新实例或 GNOME 的环境。
D-Bus 没有删除激活环境的 API，因此先把本实例的变量置空，再从 systemd 环境中删除。
PipeWire/WirePlumber 属于通用用户服务，灵犀退出时保留；不按进程名称杀服务。

## 一次性安装

先安装发行版依赖。以下为 Arch Linux 的软件包示例：

```sh
sudo pacman -S --needed xdg-desktop-portal xdg-desktop-portal-gtk \
  xdg-desktop-portal-wlr pipewire wireplumber
```

wlr 后端从 0.8 起支持灵犀使用的 ext 捕获协议，建议使用 0.8.4 及以上版本；
0.9.0 已用于本项目的隔离视频流回归。0.7 的旧 zwlr-screencopy 路径不适用。
发行版软件包优先；开发时也可以显式指定已构建的兼容后端。

在已有编译环境构建，两个二进制保存在同一目录：

```sh
cargo build --workspace --release --locked
./target/release/lingxi install --config "$HOME/.config/lingxi/lingxi.toml" --dry-run
./target/release/lingxi install --config "$HOME/.config/lingxi/lingxi.toml"
```

`--dry-run` 预览全部安装目标；应用前先结束灵犀。新入口一次安装两个程序到
`~/.local/bin` 并登记以下会话资源，后续可省略 `--config` 沿用原选择。
它不启动或结束桌面；安装与失败恢复见 [用户安装](../guides/install.md)。安装会：

- 把所选后端的绝对路径加入指定 TOML 的 `capture.trusted_executables`，保留其他配置。
- 安装 `lingxi.service`、标准名称的 `xdg-desktop-portal-wlr.service` 及其 D-Bus 激活定义。
- 写入 `~/.config/xdg-desktop-portal/lingxi-portals.conf`，只指定 ScreenCast=wlr，默认保留 GTK。
- 写入 `~/.config/xdg-desktop-portal-wlr/Lingxi`，使用同仓库客户端选择屏幕/窗口。
- 保存安装 profile；在 XDG_STATE_HOME 下创建带路径清单的备份。失败时恢复已写入文件。

不写通用 `portals.conf`，不修改 GNOME/KDE 的桌面专属选屏配置。
用户级 wlr 激活定义使用当前选定的后端；其他桌面若选择 wlr，也会使用这个后端程序。
输入法与捕获授权互相独立；应用仍必须通过来源选择，不直接获得捕获权限。

如果后端在独立安装前缀，安装时增加：

```sh
./target/release/lingxi install --config /absolute/lingxi.toml \
  --portal-backend /absolute/prefix/libexec/xdg-desktop-portal-wlr \
  --backend-library-dir /absolute/prefix/usr/lib
```

库目录仅写入后端服务；不设置全局 `LD_LIBRARY_PATH`。
新入口记录安装后的程序路径，后续更换源码构建目录不影响已安装会话。
高级接口 `session install --config PATH` 继续预览会话资源，加 `--apply` 应用；
该接口记录调用它的程序路径，不部署二进制；移动该程序后需要重新登记。
后端二进制被替换后，需要重启灵犀刷新程序身份授权。

## 正常启动与诊断

用户服务管理现在由 [D-Bus 客户端](user-systemd.md)统一完成，包含就绪确认、退出等待、环境和实例清理；系统登录部署见 [登录指南](../guides/login.md)。
`lingxi session check` 同时核对登录管理器、logind 用户/seat/VT、桌面实例和临时 owner。后台 API 查询禁止自动激活 Portal 或通知服务。

保存工作、结束现有图形会话，再从本地 TTY 启动：

```sh
~/.local/bin/lingxi session start
```

入口拒绝已经运行的图形 target 或灵犀实例，仅处理旧会话留下的指定 Portal 用户服务。
它等待灵犀退出；日志在用户 journal 中。原来的飞白最小自启动脚本继续工作。
该安装入口登记用户服务；独立登录管理器和现有显示管理器的入口分别按 [系统登录](../guides/login.md) 与 [会话启动](../guides/session.md) 准备。

在新会话终端或 SSH 中检查：

```sh
~/.local/bin/lingxi session check
~/.local/bin/lingxi session check --json
journalctl --user -u lingxi.service -u xdg-desktop-portal.service \
  -u xdg-desktop-portal-wlr.service -u wireplumber.service -b
```

检查核对安装 profile、所选配置、正在运行的灵犀的实际授权、Wayland/PipeWire socket、
会话管理器状态和公共 ScreenCast 来源类型。它不会自动启动服务或请求共享。
`Ready for browser screen sharing: true` 表示这些前置检查通过，不代替真实视频流验收。
启动后服务仍在初始化时，可以稍后重试；错误会指出具体缺口。

仅用 `--drm --session` 手动启动仍可导出环境和在正常退出时清理，但完整的异常退出及
Portal 生命周期由上述标准服务入口提供。winit/headless 调试不导出真实用户环境。

## 验收

用户实测 Firefox 中的 Teams：分别共享屏幕和窗口，取消一次、停止后再次发起，
让内容持续变化，并确认对方收到变化。窗口被遮挡、切换工作区、锁屏及再次共享也要验证。
授权弹窗出现只说明浏览器选择了系统接口，不说明捕获后端和视频链路已经就绪。

退出灵犀后，图形 target 及三个 Portal 服务应停止，导出的 Wayland/IPC 环境被回收；
PipeWire/WirePlumber 可以继续运行。再次启动应获得新环境和单一的后端实例。

可复现的隔离验证：

```sh
python3 scripts/session-smoke.py --binary target/release/lingxi \
  --artifact-dir /tmp/lingxi-session-units-new
python3 scripts/capture-smoke.py --binary target/release/lingxi \
  --session-assets --artifact-dir /tmp/lingxi-session-capture-new
```

第一项使用私有名称的 systemd unit 和模拟主进程，验证就绪顺序、正常退出、异常退出、
重复启动、图形服务及子进程回收和音频服务保留；真实 CLI 使用私有服务管理器夹具验证
首次启动、失败恢复及拒绝重叠会话。还使用实际的私有图形 target 与保持启动中的 GTK
服务复现退出竞争，分别验证环境已清空和仍由本实例持有；清理 CLI 覆盖新旧实例、
其他桌面、运行中服务、交接和环境清理失败。第二项需要准备好的私有捕获运行前缀，使用
真正的安装入口生成临时 XDG 文件、私有 D-Bus 自动激活及 GPU headless，验证公共
ScreenCast/PipeWire 帧、SHM/DMA-BUF、取消/重试、锁屏停止和 GTK FileChooser 能力。
测试不代替真实 DRM 会话、物理多屏或会议对端验收。

参考：[systemd 图形会话 target](https://www.freedesktop.org/software/systemd/man/latest/systemd.special.html)、
[niri 的服务依赖](https://github.com/YaLTeR/niri/blob/main/resources/niri.service)、
[wlr 的运行要求](https://github.com/emersion/xdg-desktop-portal-wlr#running)。
