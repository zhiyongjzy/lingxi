# 飞白与灵犀的原生 Wayland 接入

飞白保持独立进程，可以手动启动、由用户服务启动，或由其他会话启动器启动。
灵犀负责授权连接、键盘焦点、文本输入转发和候选框位置，不要求自己启动输入法。

## 授权配置

```toml
[input_method]
trusted_executables = ["/absolute/path/to/feibai"]
```

配置中必须使用实际二进制的绝对路径。空列表是默认值，不向任何客户端开放
`zwp_input_method_manager_v2` 和 `zwp_virtual_keyboard_manager_v1`。
不存在、非可执行或相对路径的配置会在 CLI 启动图形环境之前报错。

所有后端共用同一条接入路径。灵犀读取内核提供的 Unix socket 对端 PID/UID，
要求客户端属于当前用户，再通过 `/proc/PID/exe` 核对实际程序文件的设备号和 inode。
程序名、文件名、`app_id`、环境变量和客户端自报身份都不授予权限。
软链接到同一个实际二进制可以匹配；另一个同名程序或二进制副本需要单独配置。
授权只赋予被核对过的连接，其他应用仍然看不到这两个接口。

文件身份在灵犀启动时读取。重新编译替换二进制后，应重新启动灵犀，以更新授权身份。
其他配置可以热重载；输入法授权变更仍需要重新启动灵犀。

## 随灵犀自动启动

授权与启动是两件事：`trusted_executables` 只允许访问协议，不会启动飞白。
灵犀在创建自己的 Wayland socket 后，会执行可执行的
`~/.config/lingxi/autostart.sh`，并向脚本传入实际 `WAYLAND_DISPLAY` 和
`LINGXI_AUTOSTART=1`。不需要固定 `wayland-0`、延时等待或修改系统服务。

没有现有自启动脚本时，可以使用仓库里的最小例子：

```sh
mkdir -p ~/.config/lingxi
cp scripts/autostart.example.sh ~/.config/lingxi/autostart.sh
chmod +x ~/.config/lingxi/autostart.sh
```

已有脚本时，将飞白启动部分合入现有脚本。当前最小脚本只启动飞白；壁纸由灵犀内置处理。
例子默认启动 `$HOME/code/feibai/target/release/feibai`，必须与授权配置指向同一
实际二进制。按 Wayland display 加进程锁，避免重复执行脚本时再次启动飞白；
锁随进程结束释放，残留的锁文件不会阻止下一次启动。
这不检查或结束其他桌面里的同名输入法，也不修改 GNOME/IBus 设置。

启用自启动时，不传 `--no-autostart`；启动方式见 [会话启动](session.md)。

脚本明确使用 `XDG_CURRENT_DESKTOP=Lingxi`，清除外层 `WAYLAND_SOCKET` 和
`DISPLAY`，使飞白走当前灵犀的原生 Wayland 协议。
保留 `--no-autostart` 时所有脚本启动项仍被禁用，适合手动调试。
脚本只在每次启动时执行一次，不会因配置重载或 TTY 恢复重复执行；
飞白意外退出后可在灵犀终端里重新运行。

日志在 `~/.local/state/feibai/feibai.log`，正常接入可看到
`created input method` 和 `created virtual keyboard`。用 Super+Enter 打开终端，
输入 `nihao`、空格提交，可验证候选框与中文提交。

## 手动启动与调试

先在实际配置中授权输入法，再按 [会话启动](session.md) 进入桌面。在灵犀启动的终端中运行实际输入法程序，便会继承本实例的 `WAYLAND_DISPLAY` 与桌面环境。

配置原生输入法后，灵犀启动的 GTK 应用使用 `GTK_IM_MODULE=wayland`；Qt 子进程不继承外层 `QT_IM_MODULE`。这只影响新子进程。
从外层终端或 SSH 进行调试时，使用本实例实际的 runtime 目录和 Wayland socket；不要固定显示编号。

## 焦点与候选框

应用通过 `text-input-v3` 表达当前文本输入状态；飞白通过 `input-method-v2`
发送预编辑和提交文本，并用 `virtual-keyboard-v1` 转发没有处理的按键。

切换窗口先发送旧文本输入的 leave，清理旧 active 实例，再进入新窗口。
没有启用文本输入时只释放输入法的键盘 grab，保留应用菜单等其他类型的 grab。
桌面 Super 组合键会结束尚未提交的预编辑，并在全部修饰键松开后重新激活输入法；
组合键不会被当作单独 Shift 的中英切换。帮助、调整模式、退出确认和锁屏期间
也暂停文本输入；晚到的虚拟按键和修饰键请求
不会传给这些界面背后的应用。飞白断开后，普通键盘输入继续工作。

候选框坐标从文本光标的局部矩形转换到父 surface 当前的屏幕坐标，因此浮动移动
和位置动画也会带着候选框移动。底部空间不足时向上放置，并限制在输出边界内。
可见候选 surface 也会收到 frame callback。

## 验证与限制

回归覆盖默认拒绝、实际程序授权、已知接口编号的未授权绑定拒绝、普通虚拟按键转发和模态/锁屏隔离。
真实测试独立启动现有飞白，使用隔离的最小词库、配置、日志和 Wayland socket，
验证 `nihao → 你好`、Ctrl+C、失焦后的普通按键、重新输入、候选框随窗口移动、
底部避让以及飞白断开后的恢复。GPU 截图显示真实飞白渲染的候选文字。

```sh
FEIBAI_TEST_BINARY=/absolute/path/to/feibai cargo test --offline --locked feibai_native_composition_focus_forwarding_and_candidate_placement -- --ignored --nocapture
```

应用需要支持 `text-input-v3`。旧 text-input 协议和 XWayland 输入法桥接尚未接入；
多屏候选框归属与缩放已有协议/GPU 回归，实际双屏仍待接线验收。
原生锁屏默认启用，用户已反馈可用；锁屏中的多屏、VT 与挂起恢复还需实机验证。
