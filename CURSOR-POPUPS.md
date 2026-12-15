# 光标与菜单：架构、实现和 N100 验收

当前版本核对：2026-12-15 main `c46c9e5`。光标、菜单、实际子表面投递与每屏坐标/缩放处理已合入 main。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

本轮针对原生 Wayland 的光标和 XDG popup，沿用 Smithay 的协议、surface tree
和 grab 机制。工作区、窗口身份及输入法授权继续使用已有实现。

```mermaid
flowchart TD
    Client[应用请求] --> Handler[协议 handler]
    Handler --> Cursor[CursorState：应用光标请求]
    Controls[灵犀操作模式与鼠标手势] --> Effective[计算有效光标]
    Cursor --> Effective
    Effective --> Cache[CursorThemeCache：主题、图片、动画帧]
    Cache --> Scene[共享场景：DRM / winit / GPU 离屏]
    Handler --> Popup[PopupPolicy：主窗口身份、定位、生命周期]
    Popup --> Smithay[PopupManager / KeyboardGrab / PointerGrab]
    Smithay --> Target[KeyboardFocus：实际输入投递]
    Target --> Provenance[InputSerials：应用收到的事件凭证]
    Handler --> VK[VirtualKeyboard 协议适配]
    VK --> Wire[原始 wl_keyboard 按键事件]
    Wire --> Provenance
    Provenance --> Popup
    Target --> Focus[实际焦点回调]
    Focus --> State[主窗口激活 / 工作区记忆 / 剪贴板 / 文本输入]
```

## 状态边界

- `compositor::cursor::CursorState` 只保存应用的 Named、Surface、Hidden 请求。
  拖动、调整大小、帮助、退出确认和锁屏的光标由当前操作状态推导，没有第二套
  需要手动配对清除的 override 字段。
- `renderer::cursor::CursorThemeCache` 保存主题图片、别名、热点和动画帧，缓存按
  形状与配置尺寸索引。静态光标不产生额外重绘；动画只在帧索引变化时标脏。
  主题或形状不可用时回退到默认指针，最终使用内置箭头。
- `compositor::popups::PopupPolicy` 保存定位策略及 popup 会话所属的主 surface。
  Smithay 保存实际 popup 树和抓取栈。弹窗不会加入 `ManagedWindow` 或布局树。
- `compositor::focus::KeyboardFocus` 是实际接收按键的 surface，可能是主窗口或菜单。
  在这个最终投递边界记录事件序号。Smithay 0.7 的虚拟键盘绕过该回调，因此另设
  `compositor::virtual_keyboard` 协议适配器，保留 SDK 的 keymap／modifier 处理，
  通过公开协议对象接口发送原始按键并记录准确序号。两条路径共用 InputSerials，
  不修改物理 XKB 状态，不把转发按键再次交给输入法，也不修改 Smithay 依赖。
  收到输入的菜单与所属主窗口是两种身份；子菜单销毁不会丢失会话主窗口身份。
- 实际键盘焦点变化统一更新激活状态、工作区焦点记忆、选择焦点和文本输入。
  Smithay 0.7 的焦点回调持有键盘锁，因此回调不重新获取输入句柄。公开焦点入口
  在调用结束后读回实际焦点，补齐该版本没有通知的 None 焦点变化。

鼠标的相对、绝对输入和场景变化复用指针投影入口。缓存保存最后请求的
surface／原点，实际焦点仍由 Smithay 的 grab 决定；菜单映射、重定位、关闭和
窗口移动改变该投影时，静止鼠标也会收到正确的局部坐标。目标未改变时不发送
重复 motion。模态界面和 seat 暂停时不自动投影，DRM 成功恢复后再恢复输入。

虚拟键盘适配器对 keymap 做限长、不可变快照和 XKB 校验，读取不改变发送者的
文件偏移。keymap／modifier 状态继续由 Smithay 管理；原始键盘事件使用公开
Wayland 对象接口投递并记录准确序号。当前只有一个公布的 seat；将来支持多 seat
时，应在此适配边界扩展键盘资源与 seat 的关联，而不改光标或菜单策略。

## 坐标约定

| 数据 | 坐标系 |
|---|---|
| `pointer_location` | 全局逻辑坐标 |
| `space.element_location(window)` | 窗口可见 geometry 的全局原点 |
| `window_surface_origin(window)` | 根 surface 全局原点：可见原点减客户端 geometry 偏移 |
| popup positioner / configure geometry | 父窗口 window geometry 的局部坐标 |
| 光标 hotspot | 光标 surface 的局部逻辑坐标 |

渲染、命中检测和输入法候选框共用根窗口原点入口。popup 的锚点定位另外使用父
window geometry 原点；子菜单沿已提交的 popup geometry 累加。光标热点只用于绘制
定位，输入给应用的逻辑指针位置保持原值。客户端光标的 buffer scale 由 Smithay
surface 渲染处理，不把 buffer 像素误当成热点的逻辑坐标。

## 交互规则

标准形状支持主题名称与传统别名；客户端图片支持热点变化、buffer scale、销毁恢复
和 frame callback。鼠标手势结束、取消和 seat 暂停后恢复正常光标路径。winit 隐藏宿主
窗口光标，使用共享软件绘制路径。

菜单抓取使用应用收到的有效事件序号，并检查对应客户端、所属窗口和当前焦点。
普通点击只选择所属根窗口作为键盘焦点，鼠标继续命中实际菜单／子表面。
显式 PopupKeyboardGrab 才负责选择菜单键盘焦点；避免非抓取菜单因主窗口失焦而关闭。
事件凭证采用有界记录；合成器消费的快捷键不作为应用的抓取凭证。注册、定位和
输入抓取是独立步骤，非抓取 tooltip 不会抢键盘焦点。layer-shell popup 等待父层
附着后再配置。

定位按 positioner 的许可规则执行 flip、slide、resize。菜单可以超出父窗口，约束
范围为输出的可用区域。重定位只发送一组包含 token 的配置事件；reactive popup 在
父窗口移动或约束改变时更新，未改变的几何不重复发送。

菜单外点击关闭整条菜单链，并消费这一对鼠标按下、释放；后续点击再作用于后台
窗口。菜单内的方向键、Enter、Esc 等送给应用，由应用决定具体选项行为。子菜单
关闭立即恢复父菜单焦点；主窗口隐藏、销毁、工作区变化、seat 暂停和合成器模态
操作会清理菜单会话及相关抓取。菜单期间暂停文本输入，关闭后恢复输入法。

## 验证与试用

自动回归使用真实 Wayland 连接，覆盖光标形状、非法序号、隐藏、热点变化、图片
销毁、手势取消、菜单嵌套、外部点击、定位、重定位 token、reactive 更新、主窗口
生命周期、layer-shell、虚拟键盘凭证和飞白的暂停／恢复。离屏 GPU 验证实际绘制
位置与客户端收到的指针坐标，并检查静态光标的重复场景没有输出损伤。

N100 开发 worktree：`/home/jzy/code/lingxi-cursor-popup-20261202`，属于原仓库的
`codex/cursor-popup-20261202` 分支。日志保存在持久目录
`/home/jzy/code/lingxi-cursor-popup-validation-20261202`。构建和自动验证不接管当前桌面。

当前使用软件光标。每屏坐标与缩放已有实现和协议/GPU 回归，实际双屏仍待验收。
原生锁屏已实现；硬件光标未接入，XWayland 后置。飞白源码保持独立。

保存工作并退出原会话后，在 N100 本机 TTY 运行：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

人工验收：Firefox 的文字／链接光标；右下角右键菜单及子菜单；键盘选择、Esc 和
菜单外点击；半屏／全屏切换；菜单打开期间切工作区或关闭窗口；菜单关闭后中文
输入继续正常。GTK 应用和嵌套模式也需实机交互验收。
