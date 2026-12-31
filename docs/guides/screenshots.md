# 截图与标注

灵犀内置区域、窗口和屏幕捕获。区域选择与快速复制由合成器完成；复杂标注由同目录的 `lingxi-screenshot` 客户端完成。两者使用同一冻结图像。

## 快捷键

| 按键 | 功能 |
| --- | --- |
| Print | 区域截图 |
| Alt+Print | 当前焦点窗口截图 |
| Ctrl+Print | 鼠标所在屏幕截图 |

若键盘把 Print 放在副功能层，需同时按 Fn。实际快捷键以 `lingxi --list-keybinds` 为准。

## 区域截图

1. 按 Print，按住鼠标左键拖出矩形。
2. 松开左键，选区附近显示 Copy / Annotate / Cancel 工具栏。
3. 按 Ctrl+C 或点击 Copy，复制图片并退出；回到支持图片的应用中粘贴。
4. 需要标注时，按 E 或点击 Annotate 打开编辑器。

可以重新拖动以更新选区。Esc、右键或 Cancel 取消；选区阶段不修改剪贴板。
空选区或单击继续等待选择。Enter 可在已有选区的待操作状态中确认复制。
区域选择限定在一个屏幕内。

窗口和整屏快捷键直接打开编辑器。显式使用区域 `--no-edit` 时，有效拖选松手后直接复制退出。

## 标注编辑器

- V / A / R / T 选择对象、箭头、矩形和文字；文字输入时按文字处理。
- Ctrl+Z / Ctrl+Shift+Z 撤销与重做。
- 工具栏提供颜色、线宽、字号、删除、缩放及 PNG 保存。
- 画布中的 Ctrl+C 复制标注图片，确认剪贴板已发布后关闭编辑器。
- 文字输入框中的 Ctrl+C 复制文字；“完成并复制”按钮始终复制图片并关闭。
- “复制图片”按钮保留编辑器，便于继续修改。

复制失败或确认超时会保留界面，允许重试；取消、锁屏或会话暂停会使旧结果失效。
图片发布使用普通 [剪贴板](clipboard.md) 服务，编辑器关闭后仍可粘贴。

## 命令与状态

```sh
lingxi msg screenshot --kind region
lingxi msg screenshot --kind region --no-edit
lingxi msg screenshot --kind screen --cursor
lingxi msg state
```

捕获种类支持 `region`、`screen` 和 `window`；`--target ID` 指定相应输出或窗口，ID 由 IPC 查询获得。
`state` 中的 `capture.phase` 为 `selecting`、`dragging`、`review` 或 `copying`，结束后为 null。

## 安装与共享

使用 [用户安装](install.md) 部署主程序和截图客户端，并按 [会话启动](session.md) 进入桌面。
普通截图使用合成器的 Wayland 捕获与剪贴板，不依赖 Screenshot Portal。
浏览器屏幕共享另需 [Portal/PipeWire 服务](../design/session-services.md)，其接口与自研截图分别管理。

捕获架构见 [截图、标注与捕获](../design/capture.md)。回归覆盖缩放、负输出原点、重选、取消、复制结果、焦点恢复及编辑器中文输入；日期和测试结果见 [验证历史](../development/validation-history.md)。
