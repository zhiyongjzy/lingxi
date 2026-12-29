# 默认键位与试用

当前版本核对：2026-12-19。以下默认键位对应当前代码；个人绑定可覆盖普通默认项。
完整功能和验收范围见 [实现状态](../development/status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

`Super` 通常是键盘上的 Windows 键。新版键位可以用
`lingxi --list-keybinds --config lingxi.example.toml` 查询，图形会话中用 Super+F1 查看。

| 操作 | 按键 |
| --- | --- |
| 打开终端 / 应用启动器 | Super+Enter / Super+A |
| 显示桌面 / 恢复窗口 | Super+D，按一次显示，再按一次恢复 |
| 向左、下、上、右切焦点 | Super+H/J/K/L；方向键也可用 |
| 平铺窗口与该方向邻居交换；浮动窗口移动 50px | Super+Shift+H/J/K/L 或方向键 |
| 进入宽高调整模式 | Super+R |
| 调整模式：宽度缩小 / 增大 | H / L，或 Left / Right |
| 调整模式：高度缩小 / 增大 | K / J，或 Up / Down |
| 完成调整 | Enter / Esc；点击、焦点或工作区改变也会结束 |
| 最近使用窗口切换 | Alt+Tab / Alt+Shift+Tab，松开 Alt 选定 |
| 关闭当前应用窗口 | Super+Q / Alt+F4 |
| 全屏 / 浮动切换 | Super+F / Super+V |
| 工作区 1–5 | Super+数字 |
| 将窗口送到工作区 1–5 | Super+Shift+数字 |
| 原生 DRM 会话切换 TTY 1–12 | Ctrl+Alt+F1–F12 |
| 拖动浮动窗口；平铺窗口拖到目标后松开交换位置 | Super+鼠标左键 |
| 调整浮动窗口或当前平铺分割 | Super+鼠标右键 |
| 退出会话 | Super+Shift+E，然后松开修饰键，重新按 Enter 确认 |
| 取消退出 | Esc 或点击 |
| 查看帮助 | Super+F1，方向键翻页，Enter/Esc/点击关闭 |
| 锁屏 | Super+Alt+L；打开内置锁屏，Enter 提交密码 |
| 区域截图 | Print；拖动后松手显示小工具栏，Ctrl+C 复制退出，E 标注，Esc / 右键取消 |
| 当前窗口 / 当前屏幕截图 | Alt+Print / Ctrl+Print |
| 音量增减 | XF86AudioRaiseVolume / XF86AudioLowerVolume，支持长按 |
| 输出静音 / 麦克风静音 | XF86AudioMute / XF86AudioMicMute，每次按下切换一次 |
| 内屏亮度增减 | XF86MonBrightnessUp / XF86MonBrightnessDown，默认每步 5 个百分点，支持长按 |

调整每步 10 个逻辑像素，Shift 加速到 50px。按住方向、移动、MRU 切换或调整键可以重复；
关闭、启动应用和切换全屏/浮动只触发一次。

Ctrl+Alt+F1–F12 是原生 DRM 会话的系统快捷键，锁屏、菜单抓取和调整模式中也生效，
由输入层识别后交给 libseat 切换。它不属于 TOML 可配置动作，清空默认绑定仍保留；
Winit/headless 不执行系统切换。这里的 F1 等是功能键，不是键盘上的 Fn 修饰键。
先用 `cat /sys/class/tty/tty0/active` 记录当前 TTY，切走后用对应组合键返回。
切换失败会写日志并保持当前设备状态；锁屏中切换不解锁。实机试用见 [OUTPUTS.md](../design/outputs.md)。

宽高调整只改变当前窗口路径上最近的同轴分割。布局没有上下分割时，高度调整
会提示没有匹配分割；达到尺寸限制也会显示提示。不会因此修改左右比例。
一个分割两侧的窗口会一起变动，这是平铺保持填满区域的结果。

键盘调整的 Esc 表示完成，保留已经调整的尺寸。鼠标手势的 Esc 表示取消，恢复
开始手势时的几何；窗口或布局已经销毁、改变时不覆盖新的窗口结构。
普通左键选择、右键菜单和应用的 Ctrl 快捷键继续交给应用。

## 配置覆盖

键位修改随 TOML 保存自动重载；错误保留旧绑定。单独添加一个键位会与默认值合并：

```toml
[[binds]]
keys = "Super+Return"
action = "exec"
arg = "foot"

[[binds]]
keys = "Super+Q"
action = "unbind"
```

完全自定义时，在配置开头、任何 `[section]` 前设置 `clear_default_binds = true`。
重复的自定义键位、无效动作或参数会报错。
可用动作是 `exec`、`close`、`quit`、`focus`、`move`、`mru`、`resize-mode`、
`fullscreen`、`floating`、`show-desktop`、`workspace`、`movetoworkspace`、`lock`、`help`、
`pointer-move`、`pointer-resize`、`screenshot`、`reload`。截图参数为 `region/screen/window`；`unbind` 仅用于删除默认项。
音量使用 `action="volume"`，参数为 `up/down/mute-toggle`；麦克风静音使用
`action="microphone-mute"`，不带参数。内置媒体动作不关闭应用菜单，不退出调整、截图
或显示桌面模式，锁屏中也可用；通用 `exec` 不获得锁屏例外。Winit/headless 保留客户端的媒体键。
音频服务、原生 OSD、IPC 和亮度范围见 [MEDIA.md](media.md)。
`focus` 和 `move` 接受 `left/right/up/down`；`mru` 接受 `next/prev`；
工作区参数是字符串 `"1"` 至 `"5"`。鼠标动作用 `MouseLeft/MouseRight` 键位。

```toml
[input]
resize_step = 10
move_step = 50
repeat_delay_ms = 350
repeat_rate = 25
```

Super+Alt+L 打开灵犀内置锁屏，按 Enter 提交密码时才启动认证进程；
状态查询和异常处理见 [NATIVE-LOCK.md](lock-screen.md)。认证失败或超时后保持锁定，可重新输入密码。
Super+L 用于向右切焦点。用户已反馈原生锁屏可用；多屏、TTY 和挂起恢复仍需分别确认。

Super+Alt+L 保留 L 的 Lock 含义，同时给高频的 HJKL 导航保留短组合键。
[niri 官方默认配置](https://github.com/niri-wm/niri/blob/main/resources/default-config.kdl) 同样用 Super+Alt+L 锁屏，Mod+L 向右切焦点。
Ctrl+Alt+L 在 KDE 有使用惯例，但会占用 [JetBrains IDE 的代码格式化快捷键](https://www.jetbrains.com/help/idea/reformat-and-rearrange-code.html)，因此不额外设置为全局别名。

## 从旧键位迁移

早期 Super+H/J/K 按列表导航，现在 HJKL 与方向键都按屏幕空间方向导航。
Super+Ctrl+H/L 全局比例调整改为 Super+R 模式。
旧 `action="resize"` 比例参数会报错，请改成 `action="resize-mode"` 并删除 `arg`。
旧默认 Super+Shift+Q 直接退出已移除；所有 `quit` 动作都打开确认界面。
旧 Super+Escape、上一版 Super+L 的锁屏默认项改为 Super+Alt+L。
自定义配置中的绑定会覆盖默认：如果仍有 Super+L 的 lock 项，请把 keys 改成 Super+Alt+L。
旧 `focus next/prev` 配置仍接受，但行为采用 MRU；旧 `swap next/prev` 仍可配置，
默认移动方案使用空间方向。

N100 日常程序位于主仓库 `/home/jzy/code/lingxi`；旧测试目录只用于复现历史版本。
请自行结束旧会话，再从本地可用 TTY 启动当前 main：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

建议先打开三个终端，检查上下/左右焦点、交换位置、宽高调整及 Alt+Tab，
再测试普通复制粘贴和右键菜单，最后检查退出确认。
最早的稳定版通过 Super+Shift+Q 退出；上一输入法版与本版均使用 Super+Shift+E 确认退出。
笔记本部署仍留待最终确认。

桌面 Super 组合键期间会结束尚未提交的预编辑，并暂时解除输入法抓取；全部修饰键松开后
重新激活文本输入，避免组合键的 Shift 被输入法误作中英切换。已提交文字不受影响。


## 配置重载

显示桌面暂时隐藏当前工作区在所有屏幕上的普通窗口，保留布局、浮动位置和全屏状态。
再次按快捷键恢复原焦点；启动应用、Alt+Tab 或切换工作区会退出桌面状态。
配置热重载、显示器变化保持桌面状态。详见 [显示桌面与壁纸操作](show-desktop.md)。

选定的 TOML 文件保存后自动重载；失败保留已应用配置，窗口和工作区保留。手动调用 `lingxi msg reload`，用 `lingxi msg config` 查看修订号/最近错误。也可以自行配置 `Super+Shift+C` 的 `reload` 动作；现有焦点、调整模式和退出键位继续使用原定义。输入法、剪贴板和捕获授权属于启动期设置，修改需重新启动；旧实验锁屏开关已删除。

## 截图与标注

区域截图在松开鼠标后确定范围，显示 Copy / Annotate / Cancel 小工具栏；可以重新拖选。
Ctrl+C 或 Copy 复制图片并退出，E 或 Annotate 才打开同仓库的 Rust 标注编辑器。
选区阶段不会改剪贴板；Esc / 右键取消。当前 N100 的键盘需要 Fn+Print 才会发送 Print。
编辑器中 Ctrl+C 复制标注图片、等待合成器确认后关闭；文本框有焦点时继续复制文字。
“完成并复制”按钮始终复制图片并关闭，“复制图片”保留窗口以便继续编辑。关闭后图片仍可粘贴。
编辑器中 V/A/R/T 选择对象、箭头、矩形、文字，输入文字时这些按键按文字处理。
Ctrl+Z / Ctrl+Shift+Z 撤销/重做；按钮或画布焦点不会阻止复制图片。
图形按钮提供颜色、线宽、字号、删除、缩放与 PNG 保存。区域交互与试用见 [CAPTURE-UX.md](screenshots.md)，首版捕获和共享见 [CAPTURE.md](../design/capture.md)。
