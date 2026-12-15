# 标准外部锁屏

灵犀现在默认使用 [内置锁屏](NATIVE-LOCK.md)，按需启动独立认证进程。
本文记录 `lock.backend = "external"` 的标准客户端兼容模式及已知上游限制。

灵犀使用 `ext-session-lock-v1`，默认客户端为 hyprlock。灵犀负责整个会话的场景、输入、输出覆盖确认和异常恢复；客户端负责界面与系统 PAM 认证。锁屏覆盖全部屏幕、全部工作区，应用和窗口布局保留。

## 使用

启动已准备好客户端的灵犀后，按 **Super+Alt+L**，或者在灵犀新开的终端运行：

```sh
lingxi msg lock
lingxi msg state
```

`lock` 的 IPC 成功响应表示请求已接受，不表示物理画面已完成覆盖。快捷键和 IPC 使用同一锁屏入口，显式选择旧实验锁时 `phase` 为 `internal`。`state` 的 `lock` 对象包含 `phase`、`confirmed`、`client_pid`、`ready_outputs`、`covered_outputs`、`last_error`。`confirmed` 表示标准 locked 事件已经发送；`covered_outputs` 记录当前资源代次实际确认的输出。`ready_outputs` 表示已经收到锁客户端的有效 buffer，不能单独替代物理呈现确认。锁屏启动错误与配置重载错误分开记录。

SSH 终端需要指定当前实例的 `LINGXI_SOCKET` 或 `--socket PATH`。普通 Wayland 客户端看不到锁屏 global；由控制器启动的客户端通过专用连接获得权限。因此直接在普通 shell 运行 `hyprlock` 与 `lingxi msg lock` 不等价。

配置示例：

```toml
[lock]
backend = "external"
command = ["hyprlock", "--config", "{default-config}", "--grace", "0", "--immediate-render", "--no-fade-in"]
pam_service = "hyprlock"
restart_limit = 2
startup_timeout_ms = 10000
```

`{default-config}` 是一个完整参数占位符，由灵犀替换为本次私有 runtime 目录中的基础 hyprlock 配置。文件权限 0600、目录权限 0700，正常退出后回收。界面提供静态背景、始终可见的密码框、时钟、键盘布局、Caps Lock 和 PAM 提示。没有免密 grace、截图背景、桌面透视或指纹自动解锁。

使用基础模板时，`pam_service` 必须明确指向已存在的 `/etc/pam.d/<name>`。当前 hyprlock 会在该目录检查服务，缺失时可能自行回退到另一个服务；灵犀先检查并拒绝这种隐式回退。可以明确选择已有策略，例如 N100 试验配置选择 `login`；这不修改原 PAM 文件，也不代表该策略已经通过用户认证验收。

默认配置假定系统安装了 Hyprlock 并提供 `hyprlock` PAM 服务。独立解压的客户端包不会向 `/etc/pam.d` 安装认证规则，应在实际启动使用的配置文件中同时指定客户端路径和已有的 PAM 服务。没有 `[lock]` 的旧配置会采用默认值；修改另一份未被当前实例加载的配置不会生效。未锁定时可以热重载这些设置，无需重启桌面。

密码输入使用 XKB 键盘布局，飞白不进入锁屏认证路径；输入前检查布局和 Caps Lock。认证失败限制由所选 PAM 策略管理。N100 的 `login` 和 `sudo` 均包含 `system-auth`，使用账号共用的 `pam_faillock` 计数：当前默认 15 分钟内连续失败 3 次，暂停认证 10 分钟。已有 SSH 会话继续运行，需要重新认证的 sudo 则可能同样受限；已有有效 sudo 缓存或免密规则的操作通常不需要重新认证。灵犀不修改该策略或自动清除失败记录，其他发行版的阈值需核对本机设置。

其他标准客户端可以使用自己的参数，例如：

```toml
[lock]
command = ["swaylock", "--color", "181c24", "--indicator-idle-visible", "--show-keyboard-layout"]
```

参数不会交给 shell 解释，不自动展开 `~`、环境变量、重定向或命令替换。客户端保持前台；包装脚本应以 `exec` 替换自身，不后台化。只有当命令使用 `{default-config}` 时，灵犀才生成模板并预检查上述 PAM 服务。

锁屏期间不允许修改 `[lock]`，重载失败保留旧配置。未锁定时可以原子保存/重载更换客户端。内部实验锁仍通过 `input.experimental_internal_lock=true` 显式选择，不是外部客户端失败时的自动后备；试用外部锁应保持该值为 false。

## 保护与恢复

- 锁定请求获准后，普通窗口、layer-shell、通知、菜单、输入法、旧动画和普通光标不进入锁定场景。每个输出都先有合成器的不透明底色，锁客户端透明/未提交/表面已销毁时也不露出桌面。
- 只向本次锁表面路由键鼠；飞白 grab 和虚拟键盘保持停用。保持真实按下/释放和 XKB 状态，暂停时释放已经送到锁客户端的按键。
- 首次锁定确认等待各输出的实际提交完成。DRM 等 page flip/VBlank 完成；嵌套和离屏只确认自身的提交，不能当作外层 GNOME 或物理显示器的验收。
- 输出几何/缩放/模式和 DRM 资源变化会使旧覆盖记录失效。旧锁定代次、旧输出资源代次的完成通知不能取得新锁的确认。
- 暂时退役的输出保留仍存活的锁角色关联，重接同一协议输出时重配置并复用；退役期间不渲染、不获取输入或缩放归属。相同接口对应新的协议输出对象时不能复用旧角色。
- 锁客户端主进程或连接异常时保持锁定，撤销旧连接，清理本控制器启动的进程，最多进行配置次数的退避重启。PAM 子进程持有旧 FD 也不能阻止接管。
- 重启耗尽后保持底色；再次按锁屏快捷键或执行 `msg lock` 可重试。启动前发现命令/PAM 明显无效会明确报告未锁定；已经进入保护阶段后的失败不会恢复普通桌面。
- 逻辑输出为空不证明后端已停止显示旧帧。没有能够确认的输出时保持待确认；长时间未出现客户端画面可能进入孤立锁状态，需要重接屏幕后重试。
- 没有无认证 IPC unlock，也不把 logind unlock 信号自动映射到客户端的 SIGUSR1。当前没有自动空闲锁定、挂起协调或屏幕电源管理，后续接入同一控制器。

合成器进程本身退出与锁客户端退出是不同边界。原生登录会话需要可靠地回到认证界面；从已登录的 TTY shell 运行时，合成器死亡可能返回原 shell。公司笔记本部署仍需用户最后确认。

## 依赖与已知限制

直接使用 crates.io 的 Smithay 0.7.0，不使用 fork、path override、源码补丁或构建包装器。输出关联信息由灵犀在 `new_surface` 回调中记录，其他协议行为采用发布版 API。内部认证回调仍与外部锁屏互斥。

现有专用连接授权使普通 Wayland 客户端看不到锁屏 manager，猜测 global 编号也不能绕过。原版的三个行为仍保留：同一获授权连接的未获准锁对象可能触发解锁回调（上游 [#2127](https://github.com/Smithay/smithay/pull/2127)）；销毁锁表面后用同一 wl_output 重建可能报 duplicate_output（[#2315](https://github.com/Smithay/smithay/issues/2315)）；不同 wl_output 别名不会按规范 Output 身份查重。触发条件与普通客户端权限不同，不能描述成当前任意应用都能解锁。

这三个修复相关回归保留为明确标记的 ignored 测试，待上游可用版本再启用；忽略不等于测试通过。正常锁屏、客户端监督、场景和输入隔离继续独立验证。

## 验证

锁屏测试集包含 18 项真实协议和 GPU 测试，其中上述三项标注为已知上游限制：

- 全部输出确认、过期帧、设备不可用与无逻辑输出。
- 未确认锁对象的解锁、合法拥有者解锁。
- 缩放重配置；输出别名重复和表面销毁重建测试保留为 ignored。
- 输出暂时退役与复用、退役前在途角色请求、同一接口更换协议输出对象。
- 密码键转发、普通启动/退出动作隔离、暂停时按键释放。
- 客户端主进程死亡与受控重启、旧内部认证结果隔离。
- 辅助进程继承 Wayland FD 后主进程退出，仍能撤销旧连接并回收拥有的进程组。
- 两输出锁表面坐标和透明像素的不透明底色。

真实客户端隔离测试覆盖连接、提交、锁定、崩溃后保持保护、受控接管、IPC unlock 拒绝、合法客户端解锁、再次锁定和原窗口身份保留。自动测试用 SIGUSR1 触发客户端解锁，不替代用户密码或物理会话测试。

2026-12-10 原版 registry 0.7.0 验证：192 项功能/GPU/应用回归通过；三项上游限制单独运行复现预期失败并标注 ignored，没有算入通过数量。普通 `cargo check`、格式检查、Clippy correctness/suspicious 检查和 `cargo build --release` 通过。该次普通编译没有编译警告，Clippy 的既有风格建议仍保留。

真实 hyprlock 0.9.7 和 swaylock 1.8.6 的正常锁定/恢复/解锁离屏验证均通过，产物位于 N100 `/home/jzy/code/lingxi-smithay-crate-validation-20261210`。原版候选发布程序 SHA-256：`2c49efd01c0373c8295746c3b72efa27828c76f08fb55bc8e618b8da392ff044`。

```sh
cargo test --locked session_lock
python3 scripts/lock-smoke.py --binary target/release/lingxi \
  --hyprlock /path/to/hyprlock --artifacts /path/to/new-trial
# 独立客户端互操作验证：
python3 scripts/lock-smoke.py --binary target/release/lingxi \
  --swaylock /path/to/swaylock --artifacts /path/to/another-new-trial
```

完整回归需要既有外部测试程序路径，例如：

```sh
env FEIBAI_TEST_BINARY=/path/to/feibai FIREFOX_TEST_BINARY=/path/to/firefox \
  cargo test --locked -- --include-ignored --test-threads=1 \
    --skip rejected_lock_object_cannot_unlock_a_locked_session \
    --skip destroyed_surface_releases_the_canonical_output_for_replacement \
    --skip duplicate_output_alias_is_rejected_without_exposing_the_session
```

Arch 的隔离客户端准备工具 `scripts/prepare-lock-client.py` 读取发行版下载信息，验证包签名后只解压到新验证目录，不安装包、不刷新系统数据库、不运行包安装脚本、不编辑 PAM。生成的 `root/usr/bin/lingxi-hyprlock` 只为该客户端设置私有库路径，再 exec 真正客户端。该 Arch 验证包不能当作 Ubuntu 的发布包。

实机待确认：正确/错误密码、物理多屏热插拔、TTY 和挂起恢复、NVIDIA，以及原生会话退出边界。当前 Ctrl+Alt+F1… 切换快捷键尚未实现，恢复试验沿用已有系统切换或 SSH 方法。没有自动切换 TTY、重启当前桌面或部署笔记本。
