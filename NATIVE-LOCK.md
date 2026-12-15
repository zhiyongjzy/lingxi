# 灵犀内置锁屏

当前版本核对：2026-12-15 main `c46c9e5`。只有原生锁屏，外部客户端代码及运行文件已删除；用户已反馈原生锁屏可用。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

内置锁屏由灵犀绘制，复用原生壁纸和文字渲染；认证由按需启动的独立进程完成。
锁屏只有内置实现，无需安装额外客户端。`Super+Alt+L` 与 `lingxi msg lock`
共用入口，锁定所有输出和所有工作区。

```toml
[lock]
pam_service = "login"
auth_timeout_ms = 30000
background = "wallpaper" # wallpaper / solid
background_dim = 0.55
```

正式的 N100 [lingxi.toml](lingxi.toml) 已配置上述设置。请重新编译并自行结束旧会话，
然后从本地 TTY 启动新程序；本次实现不自动重启当前桌面或部署公司笔记本。

## 使用与状态

锁屏显示当前壁纸、时间、用户名称、密码输入区、键盘布局、Caps Lock 和认证提示。
各屏共用一份密码和一个认证任务，壁纸按各屏已有配置绘制，保持 fill/fit/center/stretch。
图片、字体或界面缓冲区不可用时，仍有不透明背景覆盖普通桌面。

输入密码后按 Enter 提交。Backspace 删除，Ctrl+Backspace / Ctrl+U 清空，Esc
清空或取消正在进行的认证；这些操作均不直接解锁。认证过程中禁止重复提交。
成功时恢复原来的窗口与工作区；失败、超时或认证进程退出异常时保持锁定。

```sh
lingxi msg lock
lingxi msg state
```

IPC 状态中的 `lock.backend` 始终为 `native`；`phase` 为 `locking`、`locked` 或 `authenticating`。
`ready_outputs` 表示已生成内置界面缓冲区的输出；`confirmed` 与 `covered_outputs`
来自实际帧呈现确认，`auth_pid` 仅在提交密码后存在。
`confirmed` 表示输出已完成保护帧呈现；它不能代替实机观察。
状态查询不包含密码。授权、壁纸、截图和窗口等原有设置继续沿用。

## 认证边界

每次提交密码，通过 `Command::spawn` 启动同一个 `lingxi` 可执行文件的内部认证模式，
不初始化 Wayland、GPU 或桌面服务。密码通过私有 Unix socket 的有限长度数据包传输，
不会写入参数、环境变量、日志或配置文件。请求和回复绑定锁屏代次及认证编号。

子进程使用配置指定的系统 PAM 服务，验证当前 UID 对应的用户，依次完成
`pam_authenticate` 和 `pam_acct_mgmt`。只有有效结果与认证进程的正常退出同时满足时
才解锁。自行持有的密码缓冲区在提交、删除、取消和退出时擦除；PAM 内部内存遵循
系统组件自身的实现。

输入缓冲区预留完整长度，输入过程中不扩容，避免旧分配中留下密码前缀。

超时可配置为 100～120000 毫秒，默认 30 秒。到期终止本次认证并作废编号，
过期成功回复不会解锁。进程回收由事件循环处理；若系统尚未完成旧进程退出，会提示
稍后重试，避免累积认证进程。PAM 或内核层的外部状态、失败计数不会因终止而回滚。

TTY/seat 暂停会清空密码并取消认证，恢复后仍保持锁定。多屏新增、断开和几何变化
沿用现有输出代次与保护帧确认，消失的输出不能确认替代输出。

第一版支持普通单密码认证。需要第二次输入的 MFA、密码更新、指纹或复杂 PAM 对话
尚未提供相应界面，无法完成时保持锁定。
本实现不改 `/etc/pam.d`，也不自动清除系统认证失败记录。

## 配置与保护

`[lock]` 仅包含 PAM 服务、认证超时、背景类型和压暗程度。省略此段时使用默认值。
已删除客户端启动和后端选择配置，旧配置中的 `backend`、`command`、`restart_limit`、
`startup_timeout_ms` 以及旧输入配置中的实验开关均应移除；仓库示例和正式配置已更新。
已锁定时拒绝修改锁屏设置。

输出保护独立位于 `lock_outputs` 模块，确认每个输出实际呈现的锁屏代次和几何代次。
界面和认证不经由外部 Wayland 锁屏客户端，未发布外部锁屏管理接口。
不存在无认证 IPC unlock 或信号解锁接口。

## 验证

自动测试使用私有 PAM 目录和测试模块，不修改系统认证配置、不尝试真实用户密码。
覆盖认证成功、拒绝、账号限制、超时、崩溃、错误编号、取消与迟到结果、输入隔离、
暂停、多屏覆盖代次及静态 GPU 场景。

```sh
cargo test --locked --workspace
cargo test --locked native_wallpaper_gpu -- --ignored --nocapture
python3 scripts/native-lock-smoke.py --binary target/release/lingxi \
  --artifact-dir /tmp/lingxi-native-lock-new
```

离屏验证不接管物理显示器，不触发真实密码认证。用户已在 N100 反馈原生锁屏可用；
实际多屏、TTY 与挂起恢复仍需分别验收。N100 的 login PAM 使用系统失败计数，先核对键盘布局与 Caps Lock。

2026-12-15 清理后在 N100 验证：工作区测试共 231 项通过、16 项忽略；已删除外部
锁屏专用测试，原生认证、输入隔离和多屏覆盖测试保留。显式运行的
`native_wallpaper_gpu` 通过。发布版离屏验证确认壁纸压暗、内置界面显示、保护帧呈现、
锁定时拒绝截图和配置修改，以及未提交密码时没有认证进程。剪切板回归通过。

合成器自身退出的登录边界需要在最终会话部署时保证：应回到需要认证的登录界面。
从已登录 TTY shell 手动启动时，合成器退出可能返回原 shell。自动空闲锁屏、自动熄屏
与公司笔记本部署保持原来的优先级和确认要求。
