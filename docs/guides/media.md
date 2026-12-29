# 媒体键、内屏亮度与原生提示

灵犀原生 DRM 会话通过 WirePlumber 的 `wpctl` 控制系统默认输出和麦克风，自己绘制
瞬时 OSD。内屏亮度通过 logind 的标准背光接口控制，无需额外亮度工具。
PipeWire/WirePlumber 继续管理音频设备与路由。Winit/headless 不操作宿主音量或背光，保留客户端媒体键。

## 日常操作

| 按键 | 功能 |
| --- | --- |
| XF86AudioRaiseVolume / XF86AudioLowerVolume | 增减 5 个百分点，支持长按 |
| XF86AudioMute | 输出静音切换，每次按下执行一次 |
| XF86AudioMicMute | 麦克风静音切换，每次按下执行一次 |
| XF86MonBrightnessUp / XF86MonBrightnessDown | 内屏亮度增减，默认每步 5 个百分点，支持长按 |

按键名称对应键盘媒体键；键盘固件若要求 Fn，需按其实际组合。
静音状态由静音键切换，音量增减保留原静音状态。增大音量默认限制在 100%；
减小音量保持相对下降，外部程序设置的较高音量也会逐步降低。
提示显示在操作时的活动屏幕底部中央，连续操作更新同一张卡片，最后一次结果后
1.5 秒消失。提示显示实际读取的音量；没有设备或控制失败时显示 Unavailable，
具体原因保留在 IPC 和日志中。它不抢焦点、不参与平铺、不进入通知历史或勿扰策略。

全屏、应用菜单、帮助/调整模式、截图选区和显示桌面中均可控制。锁屏允许内置媒体
动作，保持密码和应用输入隔离；不会允许任意 `exec`。提示不进入截图和屏幕共享。
内屏亮度最低约 1%、最高 100%，按驱动的实际精度调整。台式机没有背光设备时不执行
硬件操作；没有轮询或独立亮度线程。外接显示器 DDC/CI、播放/上下曲和图形设备选择另行开发。

## 配置和 IPC

配置可以省略，默认值如下；全部媒体参数可热重载。重载或 seat 暂停会取消待处理动作，
旧代际结果不会重新显示提示。`enabled=false` 保留客户端的媒体键；`osd_enabled=false`
只关闭提示。

```toml
[media]
enabled = true
volume_step = 5
volume_limit = 100
brightness_step = 5
osd_enabled = true
osd_timeout_ms = 1500
```

有效范围：步长 1–20 个百分点、上限 1–150%、提示时间 500–10000 ms。
亮度步长有效范围为 1–20 个百分点。可自定义 `action="brightness"` 与 `arg="up/down"`。
可自定义 `action="volume"` 与 `arg="up/down/mute-toggle"`，或不带参数的
`action="microphone-mute"`。`unbind` 与清空默认绑定继续有效。

```sh
lingxi msg media
lingxi msg volume-up
lingxi msg volume-down
lingxi msg volume-mute
lingxi msg microphone-mute
lingxi msg brightness-up
lingxi msg brightness-down
```

动作命令返回排队确认；`msg media` 查询后台能力、待处理/在途数量、最后确认的输出
和麦克风音量、背光设备与亮度、错误及当前 OSD。它是按操作读取的状态，不持续订阅其他程序的音量或亮度变化。
SSH 终端须通过 `--socket PATH` 指定实际运行实例的 IPC socket。

## 系统音频前提

需要运行中的 PipeWire、WirePlumber，以及它们发现音频设备所需的组件。
`wpctl` 由 WirePlumber 提供；只安装 PipeWire 的视频/共享组件不能保证音频可用。

2026-12-19 在 N100 只读核对：内核已识别 HDA 声卡和模拟/HDMI PCM，但没有安装
Arch 的 `pipewire-audio`；WirePlumber 日志明确报告 ALSA SPA 插件缺失，默认音频
输出/输入都无法解析。`pipewire-pulse` 也未安装，PulseAudio 客户端连接失败。
这与 Wayland 绘制和媒体键实现分别处理。完成工作并退出通话后，可安装：

```sh
sudo pacman -S --needed pipewire-audio pipewire-pulse
```

安装后可以重启电脑，也可以结束共享/通话后重启用户音频服务：

```sh
systemctl --user restart pipewire.service wireplumber.service
systemctl --user start pipewire-pulse.socket
```

再核对设备和音量：

```sh
wpctl status
wpctl get-volume @DEFAULT_AUDIO_SINK@
wpctl get-volume @DEFAULT_AUDIO_SOURCE@
```

应出现实际输出/输入节点和 `Volume: ...`。没有麦克风时，麦克风静音会显示不可用，
不会影响输出音量。系统默认设备由 WirePlumber 配置，灵犀不自动改默认路由。

## 内屏背光前提

需要内核在 `/sys/class/backlight` 提供可用设备，以及运行中的 systemd-logind。
标准接口允许活动的本地用户会话调节背光，不需要 sudo 或额外安装工具。
只在用户请求时发现设备和读取状态；缺少设备、会话不活动或系统拒绝时显示不可用，
不影响音量功能。详细职责和硬件选择见 [内屏背光控制](../design/brightness.md)。

## 架构与验证

`media::State` 保存最多 16 个待处理事务，同时最多一个事务在后台执行。同方向连续
音量操作合并；反方向、静音、目标设备类型和提示屏幕变化保持顺序。事务启动至少
相隔 80 ms，避免按键重复触发大量并发进程。

后台使用直接参数调用 `wpctl`，不执行 shell。每次先解析默认节点，再对该节点执行
设置和读取，默认设备变化不会使读回值来自另一台设备。每条命令最多等待 1 秒，输出
分别限制为 32 KiB；超时、取消和 I/O 错误终止并回收独立进程组。返回值必须包含有效
状态；旧版本 `wpctl` 在退出码 0 时打印错误也会被识别。设备拔除等失败不伪造百分比。

默认回归使用假控制通道和临时命令替身，覆盖队列、长按/释放、锁屏、真实 Wayland
菜单抓取、模式保持、暂停/重载取消、错误状态、超时与进程回收；不接触实际音频。
专门的 GPU 回归验证物理缩放、负输出原点、缓存、全屏/锁屏及 Screenshot/ScreenCast
过滤，只打开 render node，不接管物理屏幕。

2026-12-19 在 N100 验证：新增 26 项默认回归，完整 workspace **318 passed / 0 failed /
21 ignored**；另行执行原生 OSD GPU 回归通过，覆盖 100%/150%/200% 缩放、负输出原点、
缓存、全屏/锁屏、光标层级与选区光标开关和截图/共享过滤。现有用户音频设置和桌面会话未用于模拟测试。
发布版 workspace 构建通过，无编译警告；示例配置、N100 现有配置检查及发布程序的安装预览通过。

安装并重启新版后，先在普通窗口测试音量与静音，再在 Firefox 菜单、全屏视频和锁屏
中重复；检查卡片只在活动屏显示，并在截图/会议共享画面中消失。真实扬声器、耳机、
HDMI/Bluetooth 默认设备切换和麦克风需人工验收。
