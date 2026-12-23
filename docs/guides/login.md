# 灵犀系统登录

项目自行实现 `lingxi-login` 系统管理器和 `lingxi --greeter` 原生登录界面。
认证、会话登记和设备访问分别使用 Linux-PAM、pam_systemd/logind 和 libseat。
不依赖 greetd、tuigreet 或 Hyprlock。第一版固定一个允许登录的账户、seat0 和一个灵犀桌面。

系统安装与开机启用分开。N100 已在 2026-12-21 完成安装、正确密码和冷启动验收。
新机器按本指南显式安装、验收和启用；公司笔记本最后由用户仔细确认，Arch 二进制不能直接当作 Ubuntu 发布包。

## 进程与权限

```mermaid
flowchart TD
    Manager[lingxi-login / root 管理进程] --> GWorker[PAM greeter 会话 worker]
    GWorker --> Greeter[lingxi --greeter / 专用低权限账户]
    Greeter -. 私有 FD：登录、回答、取消 .-> Manager
    Manager --> Worker[新 PAM 用户认证 worker]
    Worker --> Handoff[认证通过：前端与旧会话退出后建立 user 会话]
    Handoff --> Start[lingxi session start / 登录用户]
    Start --> Desktop[lingxi.service / 正式桌面]
    Desktop --> Services[已有飞白、Portal、PipeWire 会话集成]
    Desktop --> Lock[原生锁屏与按次 PAM 认证]
```

管理器和 PAM worker 不链接图像、字体、Smithay 或 GPU 模块。登录前端以
`lingxi-greeter` 系统账户运行，复用输入、输出、GLES 和壁纸基础，拥有独立的登录状态。
该角色不发布公开 Wayland/控制 socket，不启动应用、飞白、通知、媒体控制或 Portal。
原生锁屏和登录共享密码编辑/擦除与绘制组件，各自管理认证和会话生命周期。

greeter 与 user 都经 PAM session 栈登记，分别使用 `greeter` 和 `user` 类别。
用户 worker 认证成功后等待交接命令，期间不打开目标 TTY 或用户会话；管理器确认
greeter worker 完整退出后才允许它接管。worker 持有 PAM handle 至桌面结束，再关闭
session 和 credentials。子程序在 exec 前永久降权，附加组在父进程提前解析。

私有 IPC 有版本、长度和队列上限，使用认证代次与提示编号。密码不会进入命令参数、
环境或日志，拥有的密码与传输缓冲在释放时擦除；真实认证进程关闭 core dump。
可见/隐藏 PAM 提示分别处理，取消、失联、超时和过期回复不会建立登录会话。
密码修改等首版未支持的账户流程会被拒绝，继续由系统账户工具处理。

用户服务在 PAM session cgroup 之外，且 N100 已启用 linger。启动桥通过 D-Bus 启动、确认就绪并等待用户服务最终退出；具体机制见 [会话控制](../design/user-systemd.md)。启动器在服务启动前
创建该单元的临时 owner drop-in，管理器保存 UID、logind session ID、owner 和
就绪后的 InvocationID；服务尚无 PID 时也能确认归属。清理只停止匹配的
`lingxi.service`，保留已有 ExecStopPost 的 Portal/环境收尾，移除自己的临时 drop-in。
不执行全用户终止或按程序名杀进程。root `/run/lingxi-login/owned.json` 支持管理器重启后的回收。

## 界面与外观

品牌只显示“灵犀”。登录卡在主输出水平居中，密码框靠近垂直中线，时间日期在上方。
其他输出只显示背景；主输出失去连接会迁移卡片并取消旧认证。键盘布局始终可见，
Caps Lock 另有提示，认证反馈预留固定区域。换壁纸不会移动控件或清除正在输入的密码。

| 操作 | 方式 |
| --- | --- |
| 登录、回答当前认证提示 | 输入后 Enter，或点击登录按钮 |
| 切换控件 | Tab / Shift+Tab |
| 清空或取消认证 | Esc / Ctrl+U |
| 删除输入 | Backspace / Ctrl+Backspace |
| 关机、重启 | 右下角按钮后再次确认；默认焦点在取消 |
| 切到其他 TTY | 原生模式 Ctrl+Alt+F1–F12；暂停会取消认证 |

电源请求通过同一 greeter 会话中的低权限 helper 调用 logind。策略拒绝、需要额外授权
或存在抑制器时显示失败，管理器不会以 root 身份绕过策略。

系统安装准备 `/var/lib/lingxi-login/appearance/<UID>/`：用户可写，专用 greeter 账户可读，
上级目录由 root 管理。只导入用户明确指定的图片副本，不开放个人 Pictures，也不扫描头像。
图片与头像不提交 Git。

在登录用户的终端或 SSH 中执行：

```sh
lingxi login background image /path/to/wallpaper.jpg
lingxi login background solid '#1c2736'
lingxi login avatar set /path/to/avatar.png
lingxi login avatar reset
```

未更新用户安装时可使用 `./target/release/lingxi login ...`。导入支持 PNG/JPEG，
检查尺寸与预算，保存为 PNG 并原子更新配置；头像等比缩小后在界面中央裁剪为圆形。
没有头像或加载失败时使用用户名首字母。图片背景缺失/无效时使用备用颜色；纯色模式
不读取背景图片，也不生成渐变。外观语法错误保留上一次合法设置。

可编辑自己的 `appearance.toml`，例如：

```toml
ui_scale = 1.5

[background]
kind = "solid"
color = [0.11, 0.15, 0.21]
mode = "fill"
dim = 0.25

[avatar]
path = "avatar-12345-1700000000000000000.png" # 用实际导入的资源名替换
```

实际资源名使用导入命令输出后的配置内容，必须是简单相对文件名。
`ui_scale` 范围 0.75–2.0；图片模式使用 `kind = "image"` 与 `path`，
显示方式为 fill/fit/center/stretch。外观字段不能修改账户、PAM 或执行程序。
界面约每秒检查外观配置，图片异步加载，GPU 缓存复用；输入只重画小卡片。

## 构建与预览

在已有编译环境、仓库根目录构建：

```sh
cargo build --workspace --release --locked -j 2
./target/release/lingxi --greeter-preview --winit
```

预览不认证、不关机。离屏画面可用 `--greeter-preview --headless --size 1920x1080 --exit-after 1 --snapshot /tmp/lingxi-greeter.ppm` 导出。

## 首次系统安装

以 N100 的 `jzy` 为例，结束旧灵犀、在本地 TTY 安装用户程序和系统组件：

```sh
./target/release/lingxi install --config /home/jzy/code/lingxi/lingxi.toml
sudo ./target/release/lingxi-login install --user jzy --apply
sudo /usr/local/sbin/lingxi-login --check
```

系统安装创建专用低权限账户，部署 root 拥有的管理器、前端、PAM 服务、配置和 systemd 单元。安装只重载服务定义，开机启用仍是独立操作。

先核对现有 `display-manager.service` 的归属、默认 target 和试用 TTY。默认使用 tty7，并与 `getty@tty7.service` 冲突；其他 TTY 和 SSH 保留。更改 `vt` 时也要调整单元中的 TTY 冲突项。

在已有桌面已结束、试用 TTY 空闲时启动：

```sh
sudo systemctl start lingxi-login.service
```

服务会切到登录界面。正确密码登录、退出返回登录界面并再次登录，通过后再显式启用开机入口：

```sh
sudo systemctl enable lingxi-login.service
```

这个命令建立 `graphical.target` 的依赖和 `display-manager.service` 别名。遇到已有显示管理器冲突先核对并选择切换方案，避免直接 `--force` 覆盖。N100 现在的别名已经指向灵犀；COSMIC 的旧链接、状态和迁移备份均已清理。

## N100 升级已启用的登录系统

本轮修改包含系统安装副本中的启动桥，因此更新用户程序后也要更新系统登录副本。
先保存工作、退出桌面，在另一个已登录的 TTY 或 SSH 中执行：

```sh
cd /home/jzy/code/lingxi
cargo build --workspace --release --locked -j 2
sudo systemctl stop lingxi-login.service
./target/release/lingxi install --config /home/jzy/code/lingxi/lingxi.toml
sudo ./target/release/lingxi-login install --user jzy --apply
sudo systemctl start lingxi-login.service
```

停止登录管理器会结束它管理的登录界面或桌面会话。用户安装保留现有配置和后端选择；系统安装保留已有登录配置。N100 已启用开机启动，普通升级不需要再次 `enable`。

## 诊断与验收

```sh
lingxi session check
lingxi session check --json
journalctl -u lingxi-login.service -b
journalctl --user -u lingxi.service -b
journalctl -b _COMM=lingxi
loginctl list-sessions
pstree -apuT
```

诊断核对系统登录管理器、PAM/logind 用户/seat/VT、用户服务实例和临时归属，以及通知、Wayland、PipeWire 和共享接口。程序静态检查与实际密码、显示设备、视频流的验收分别记录。

密码认证成功后仍提示无法建立桌面会话时，补看 `_COMM=lingxi` 的启动桥日志。启动桥处于 PAM/logind 的会话 cgroup，其日志不一定归在 `lingxi-login.service` 下；仅看管理器日志可能只显示 `User desktop session failed`。

N100 已有用户确认：用户/系统安装、正确密码登录和重启后自动进入登录界面。2026-12-23 只读观测到旧安装版本连续运行约 44 小时，登录与桌面重启计数为 0；本轮新代码的私有 D-Bus 验证见 [开发与验收](../development/testing.md)。

升级后继续验收：注销/重登、登录界面和锁屏中的 TTY 切换、拔插、多屏、管理器恢复和关机/重启。不要使用真实账户的故意错误密码触发系统锁定策略。

需要恢复为 TTY 登录时，在其他 TTY/SSH 保存工作后执行：

```sh
sudo systemctl disable --now lingxi-login.service
```
