# 灵犀系统登录

项目自行实现 `lingxi-login` 系统管理器和 `lingxi --greeter` 原生登录界面。
认证、会话登记和设备访问分别使用 Linux-PAM、pam_systemd/logind 和 libseat。
不依赖 greetd、tuigreet 或 Hyprlock。第一版固定一个允许登录的账户、seat0 和一个灵犀桌面。

系统安装与开机启用分开。代码与隔离测试完成后，仍需在 N100 的独立 TTY 验证真实密码、
设备交接、注销和故障恢复，再启用开机入口。公司笔记本另行确认，不能直接使用 Arch 的二进制。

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

用户服务在 PAM session cgroup 之外，且 N100 已启用 linger。启动器在服务启动前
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

## 先预览，再安装

在已有编译环境构建三个程序：

```sh
cd /home/jzy/code/lingxi
cargo build --workspace --release --locked -j 2
```

在已有桌面预览图形界面，预览模式不认证、不关机：

```sh
./target/release/lingxi --greeter-preview --winit
```

也可导出 GPU 离屏画面，不接管显示器或 TTY：

```sh
./target/release/lingxi --greeter-preview --headless --size 1920x1080 \
  --exit-after 1 --snapshot /tmp/lingxi-greeter.ppm
```

独立预览资源可用 `--appearance-dir PATH`；导入命令的 `--directory PATH` 只写入
当前用户拥有的测试目录。真实 greeter 的外观目录来自管理器私有 IPC，不接受该覆盖。

系统安装先输出可审阅的计划：

```sh
./target/release/lingxi-login install --user jzy
```

保存工作，退出现有灵犀，在独立本地 TTY 使用已构建版本完成用户和系统安装：

```sh
./target/release/lingxi install
sudo ./target/release/lingxi-login install --user jzy --apply
sudo /usr/local/sbin/lingxi-login --check
sudo /usr/local/sbin/lingxi-login
```

系统安装包含 root 拥有的管理器、greeter 执行文件、PAM 服务、系统配置和
`lingxi-login.service`，并创建锁定的专用账户。保留已有 PAM/登录配置；安装只执行
daemon-reload，不启用服务、不修改默认 target、不替换现有 display-manager 链接。
默认 TTY 为 7，手动启动会自动切过去；其他 getty 与 SSH 保留。
修改配置的 `vt` 时也应修改服务中 `Conflicts=getty@ttyN.service`。

## N100 真实验收

当前代码已通过 346 项默认回归、专门 GPU 像素检查和发布构建。系统安装计划已检查，
图片/纯色/头像的正式 CLI 与离屏输出已验证；真实登录和开机验收仍未执行。


保持另一条 SSH/TTY 可用，先只用正确密码，避免把真实账户失败策略当作测试工具：

1. 正确密码进入桌面，检查飞白、终端、Firefox、通知、音量、截图和实际屏幕共享。
2. 用原有退出快捷键结束桌面，应回到登录界面；再登录一次，检查没有重复服务或旧 socket。
3. 登录前 Ctrl+Alt+F2 切走，再 Ctrl+Alt+F7 返回；输入与焦点应恢复，未提交密码应清空。
4. 换纯色、图片与头像，观察热更新；缺失图片回退、非法 TOML 保留旧状态。
5. 有多屏时检查主屏居中、不同缩放、拔主屏后迁移；不要用单屏截图替代物理验收。
6. 最后单独确认崩溃/管理器重启、关机/重启和冷启动。电源测试会结束真实工作。

诊断命令：

```sh
journalctl -u lingxi-login.service -b
journalctl --user -u lingxi.service -b
loginctl list-sessions
systemctl --user show lingxi.service -p InvocationID -p ActiveState
```

手动运行的管理器日志在启动它的 TTY。切回该 TTY 按 Ctrl+C 会结束管理器及其所属
会话。自动测试使用临时 PAM 模块/进程与离屏设备，不验证真实密码、冷启动或物理设备交接。

独立 TTY 验收通过并明确选择接管开机后，再处理现有 display-manager 冲突并启用：

```sh
sudo systemctl enable lingxi-login.service
```

本次只读检查发现 N100 旧的 `/etc/systemd/system/display-manager.service` 链接指向
`/usr/lib/systemd/system/cosmic-greeter.service`，对应单元未加载。系统安装保留该旧链接，
开机启用前需核对并处理它；当前默认 target 已是 graphical。

现有别名冲突不要直接 `--force`。如果默认 target 仍是 multi-user，需要另行确认是否
切到 graphical target。恢复时在其他 TTY/SSH 保存工作后禁用本服务，继续原 getty 登录：

```sh
sudo systemctl disable --now lingxi-login.service
```
