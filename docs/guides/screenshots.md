# 截图交互优化

当前版本核对：2026-12-15 main `c46c9e5`。区域松手显示工具栏、Ctrl+C 复制退出已经实现并有用户试用反馈。
完整功能和验收范围见 [实现状态](../development/status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

基线 main 416ebb3。默认区域截图改为：Print（本机 Fn+Print）→ 拖选 → 松手显示小工具栏 → Ctrl+C 复制并退出；只有选择 Annotate / E 才启动独立标注客户端。选区阶段不写剪贴板；Esc/右键取消保留旧内容。空选区或单击继续等待选择，已有选区可重新拖选。

冻结截图控制器新增明确阶段：Selecting、Dragging、Review、Copying。渲染和命中测试共用同一工具栏几何，在输出局部逻辑坐标计算位置，再统一转成物理坐标；工具栏在选区附近且保持在屏幕内。复制完成事件由主循环先发布 image/png，再结束模态输入并恢复原焦点；编码失败回到 Review，取消/锁屏/暂停使过期结果失效。

复杂标注继续在独立 Rust 客户端完成，共用同一冻结图像。新私有复制确认扩展在现有 image/PNG 管道上协商，不改变公共 Wayland 协议。客户端复制后等待合成器确认剪贴板已发布，再关闭；超时或错误保留编辑器。文字输入框内 Ctrl+C 继续复制文字，按钮始终复制图片。

开发在独立 worktree，N100 复用已有构建缓存，不安装本地环境、不自动重启当前物理会话，不修改飞白。

验证覆盖鼠标释放、空选区/重选、工具栏点击与取消、缩放和负输出原点、剪贴板成功/失败/过期结果、锁屏/暂停、焦点与按下释放配对、真实编辑器确认及中文文字复制行为。对应历史验证记录如下。

## 历史实现与验证（2026-12-11）

候选目录 `/home/jzy/code/lingxi-capture-ux-20261211`，分支 `codex/capture-ux-20261211`。
2026-12-11 合入 N100 main，2026-12-15 已随最新 main 推送。
开发目录保留已验证的二进制与配置；当前物理桌面和 main 二进制未被自动替换，飞白代码未改动。

N100 完整回归：**208 passed，0 failed**（189 项主程序/协议/GPU/真实客户端，15 项布局算法，4 项图像模型/私有确认协议）。与基线相同，三个已知 Smithay 0.7 锁屏问题明确排除，不计入通过数。日志为 `/tmp/lingxi-capture-ux-full-tests-20261211.log`。上述排除项所属外部锁屏路径已从当前源码删除；当前测试统计见实现状态。

新增验证包括鼠标释放直接到 Review、点击/空选区不会输出、重选、取消按钮按下/释放匹配、Ctrl+C 成功后恢复焦点及实际 PNG 粘贴、错误后保留 Review、取消/锁屏忽略过期结果、1.5 倍缩放和负输出原点的命中、显式 `--no-edit` 松手直接复制，以及实际子进程等待合成器发布确认。

真实 Rust 编辑器在 Intel GPU 上验证飞白“你好”输入、文本框 Ctrl+C 输出文字、标注图片 Ctrl+C 复制/确认/关闭、恢复原应用、关闭后独立应用收到 PNG。修正了旧版用整个 GUI 键盘焦点阻止快捷键，以及只检查 C 按键、漏掉框架 `Event::Copy` 的问题。

GPU 小工具栏的像素位置与鼠标命中位置一致，产物为候选 `target/ux-review-artifacts/review.png`。发布构建、配置和 Rust 格式检查通过；Clippy correctness/suspicious 通过，风格建议仍保留。

发布 SHA-256：

- lingxi：`daaf71bb5d9f887886b21429a5736be1ac9c1885e89f41e753a4d86d98c5d5b9`
- lingxi-screenshot：`8ffa2a741836c1238b0bb69d7df496e1f5dd61f85313b8143dc3db7be612f2e4`

## 当前 main 试用

普通截图使用当前正式 lingxi.toml，同目录的 lingxi-screenshot 负责标注。
共享试用另需准备依赖、捕获授权和 Portal 服务；按 CAPTURE.md 的当前步骤处理，不把旧候选配置当作现成主配置。

自行保存工作并退出旧会话后，在本地 TTY 启动：

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

已有最小自启动脚本会启动飞白。验证顺序：

1. Fn+Print，拖出选区，松开左键应立即显示小工具栏，且不打开编辑器。
2. Ctrl+C，截图界面退出，回到原窗口；在支持图片的应用中 Ctrl+V。
3. 再框选一次，重新拖选应更新范围；Esc 或右键取消不改剪贴板。
4. 再框选，点击 Copy 验证鼠标出口；按 E 或点击 Annotate 才打开编辑器。
5. 添加箭头/矩形/中文文字。文本框中 Ctrl+C 复制文字；回到画布后 Ctrl+C 复制图片并关闭。

也可以用 `lingxi msg state` 查看 `capture.phase`：`selecting`、`dragging`、`review`、`copying`，结束后为 null。框选确认只需要鼠标释放；Enter 保留为选区待操作状态中的复制备用键。

窗口/整屏快捷键仍沿用首版直接打开编辑器的行为；这轮改变的是区域选择和编辑器复制退出。显式 `msg screenshot --kind region --no-edit` 在有效拖选后直接复制退出。实际双屏/物理 VT、具体会议应用仍需单独实测。

共享使用 [标准会话服务](../design/session-services.md)：一次性安装用户配置，随后用
`lingxi session start` 启动。Portal 和共享后端由 systemd/D-Bus 管理。
