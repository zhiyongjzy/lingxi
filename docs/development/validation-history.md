# 验证历史

历史记录保留测试当时的环境、代码和部署状态；当前能力以 [实现状态](status.md) 为准。

## 2026-12-30 HP 笔记本部署与亮度验收

- 功能提交 `7a0fba4` 在 N100 的 main 提交并 push；HP ZBook 使用 Ubuntu 24.04.5 和已有 Rust 1.97.1 原机构建两程序，最高 GLIBC 2.39，动态库检查通过。
- 编译开发文件在用户临时 SDK 中解包；依赖缓存来自 N100，457 个包均按 Cargo.lock 校验后离线构建。没有安装系统软件包。
- NVIDIA RTX A2000 私有离屏启动和壁纸快照验证通过；版本链接切换为 `releases/7a0fba440499`，配套个人配置逐字节保留，壁纸、飞白和既有 GDM 入口保持原配置。
- Edge 使用现有公司 PAC 的用户级启动入口适配；独立浏览器对照确认原入口走 DIRECT 超时，适配后采用 PAC 并经公司代理成功访问测试页。代理配置属于个人部署资料，不属于灵犀源码。
- 用户已确认整机重启后亮度调节和 Edge 均正常。源码、部署和人工反馈分别核对；笔记本多屏与恢复场景仍按实际硬件验收。

## 2026-12-29 内屏背光控制

- 完整 workspace **377 passed / 0 failed / 24 ignored**，新增 10 项默认回归。覆盖私有 logind D-Bus 事务、无背光设备、硬件选择与量化、身份/拒绝/超时、长按队列、锁屏输入隔离和音量独立性。
- 原有安装测试在一轮并行执行中遇到临时可执行文件 `ETXTBSY`；安装目标单独执行 8 项通过，随后完整 workspace 复跑全部通过。
- 显式执行原生 OSD GPU 回归通过，覆盖音量与亮度的 100%/150%/200% 缩放、负输出原点、缓存和截图/共享过滤。
- N100 临时用户服务只读验证 `/org/freedesktop/login1/session/auto` 解析为当前本地、活动的 Wayland 会话；探测单元执行后回收。N100 没有背光设备，硬件事务默认使用临时目录与私有总线验证。
- Rust 格式、Git 空白和文档链接检查通过。日志位于 N100 `~/.local/state/lingxi/brightness-20261229/`；图片仅保留为测试产物。
- 完整 release workspace 构建通过，无编译警告；沿用 crates.io 的 Smithay 0.7，没有增加依赖。
- HP 笔记本此前已更新可选 GDM 会话并由用户确认登录与壁纸正常。本轮 SSH 未连通，真实背光和新版安装尚待实机验收。

## 2026-12-23 冷启动登录回归修复

- 用户安装 `a384a57` 后，重启 N100 输入正确密码仍无法进入桌面。PAM 日志确认认证与会话登记通过；启动桥报 `The Lingxi user service is not installed`，但磁盘上实际存在完整服务定义，桌面服务尚未启动。
- 根因是把 `GetUnit` 返回“尚未加载”当成“没有安装”。`GetUnit` 只查询 systemd 已加载的单元，不能作为磁盘安装状态的证明；冷启动和上次退出后单元被回收都会出现该状态。
- 修复在预检查前通过 `LoadUnit` 加载服务定义，建立观察器并用 `RefUnit` 保留；安装状态验证、启动与运行期沿用同一观察器，避免验证后又被回收。没有主动启动未认证的桌面，也没有修改密码认证或设备交接流程。
- 新增私有 CLI 回归覆盖冷启动与缺少定义，重复登录用例增加上次退出后单元被回收的情形。已安装的旧二进制在新增冷启动用例中复现原错误，新实现通过。
- 完整 workspace **367 passed / 0 failed / 24 ignored**：主程序 315、算法 15、安装 CLI 8、会话 CLI 12、图像模型 4、登录管理器 8、共享协议 5。显式执行的真实用户 systemd 独立单元回归通过，确认服务文件已存在而 `GetUnit` 尚不可见，再加载、观察并完成退出。
- 最终 release workspace 构建通过，无编译警告；新 release 二进制的 **12 项私有会话 CLI 回归通过**，包括冷启动和退出后单元回收。全仓库 Rust 格式、Git 空白与文档链接检查通过。
- 临时加载并保留原服务定义后，用户已确认正常进入桌面。辅助进程在桌面就绪后释放引用并退出；实际 `session check` 确认系统登录、PAM/实例归属、通知与共享接口就绪。此阶段验证运行的是 `a384a57`，随后再安装永久修复。
- 新 release 程序对该现有会话的只读 JSON 检查也通过，桌面、通知与共享均就绪，错误列表为空；检查没有替换运行中的启动桥或桌面。
- 日志在 N100 `/tmp/lingxi-cold-start-20261223-old-cli.log`、`/tmp/lingxi-cold-start-20261223-workspace.log`、`/tmp/lingxi-cold-start-20261223-real-user-manager.log`；测试命令见 [开发与验收](testing.md)。
- 发布构建、release CLI 与只读检查分别记录在 N100 `/tmp/lingxi-cold-start-20261223-release.log`、`/tmp/lingxi-cold-start-20261223-release-cli.log` 和 `/tmp/lingxi-cold-start-20261223-live-check.json`。

永久修复 `b928114` 已按 [N100 系统登录升级](../guides/login.md#n100-升级已启用的登录系统) 完成用户与系统前端安装，用户确认重新登录成功。编译产物和两份安装程序的 SHA-256 完全一致；实际 `session check --json` 的桌面、登录归属、通知与共享检查均通过，错误列表为空，日志在 N100 `/tmp/lingxi-cold-start-20261223-installed-check.json`。

临时辅助进程已退出，当前会话使用正式安装程序。修复后的整机冷启动与其他恢复场景在后续正常使用中继续验收。

## 2026-12-23 登录与会话管理收尾

- N100 完整 workspace 回归 **365 passed / 0 failed / 24 ignored**：主程序 315、算法 15、安装 CLI 8、会话 CLI 10、图像模型 4、登录管理器 8、共享协议 5。忽略项仍按所需环境显式验收，不计入默认通过数。
- 用户 systemd 控制统一使用类型化 D-Bus；监听和状态读取中断共用恢复路径。私有总线覆盖快速任务、延迟 READY、失败/超时、正常退出、崩溃、取消、实例替换、再次登录、管理器重启与读取中断后的重连。命令行夹具禁止外部服务客户端，确认没有重复启动桌面或清理被替换的新实例。
- 显式执行的 **真实用户 systemd 独立单元回归通过**：订阅任务、确认实例归属、等待快速退出后的终态，`RefUnit` 保持结果可读；结束时删除自己的临时单元。当前桌面实例和用户管理器环境保持原值。
- 最终 release workspace 构建通过，无编译警告；全仓库 Rust 格式、Git 空白和 Markdown 布局/链接检查通过。文档入口统一为 [文档导航](../README.md)，旧验证记录保留日期与环境。
- 新 release 程序对已运行会话的 `session check` 和 `--json` 均通过：系统登录 `active/enabled`，logind 用户会话为 `wayland/seat0/tty7`，PAM worker、runtime owner 与服务实例匹配；桌面、原生通知与共享接口就绪，ScreenCast source types 为 3，错误列表为空。
- 只读检查前后的实际桌面 PID、InvocationID、重启计数和用户管理器环境完全一致。验证期间没有安装新程序或重启实际桌面；现有个人 TOML 的校验和保持原值。
- 日志位于 N100 `/tmp/lingxi-session-dbus-20261223-workspace-tests.log`、`/tmp/lingxi-session-dbus-20261223-release-build.log` 和 `/tmp/lingxi-session-dbus-20261223-live-check.{txt,json}`。测试方法见 [开发与验收](testing.md)。

本轮改动包含用户程序和 root 拥有的启动前端副本，升级步骤见
[N100 系统登录升级](../guides/login.md#n100-升级已启用的登录系统)。新会话控制的实际
注销/重登、登录界面与锁屏中的 TTY 恢复以及物理多屏验收，在安装后继续完成；
只读接口检查不代替真实会议视频流测试。公司笔记本继续等待用户最终明确确认。

## 2026-12-21 系统登录实机部署补记

- 用户已完成用户程序和系统登录组件安装，启用 `lingxi-login.service`。
- 正确密码登录进入桌面、重启后自动出现登录界面已由用户确认通过。
- 2026-12-23 只读检查：登录管理器和用户桌面自 12 月 21 日下午连续运行约 44 小时，重启计数均为 0。
- 普通桌面 TTY 切换、USB 耳机出声与音量操作已有此前用户反馈；多屏、锁屏/greeter 中恢复仍需分别验收。

## 2026-12-21 及此前开发验证

2026-12-21 自研系统登录的 N100 验证：

- 完整 workspace **346 passed / 0 failed / 23 ignored**：主程序 306、算法 15、安装 CLI 8、图像模型 4、登录管理器 8、共享协议 5。
- 私有 PAM 模块验证可见/隐藏多提示、提示编号、取消、认证/账户拒绝和 credentials/session 关闭；进程测试验证卡住时终止、回收与 PID 复用保护。没有使用真实账户的失败认证作为测试。
- 显式执行的 **原生 greeter GPU 回归通过**：100%/150%/200% 输出缩放、负输出原点、重复场景零损伤、输入只重画卡片、其他屏幕只显示背景、主屏移除后迁移并清空旧认证。
- 最终 workspace 发布构建通过，无编译警告；Rust 格式、Git 空白、正式/示例 TOML 检查通过。用户安装 dry-run 和系统登录安装预览通过，系统安装未应用。root 组件的依赖图没有图像、字体或图形后端。
- 正式程序的图片壁纸/头像导入、纯色切换与 headless GPU 画面导出通过，预览仅使用自生成测试图片，产物在 N100 `/tmp/lingxi-login-preview-20261221/`，图片不提交 Git。
- PAM/pam_systemd 的真实会话登记、独立 TTY 设备交接、正确密码、注销/再登录和冷启动仍需用户验收；N100 的系统登录服务未启用，公司笔记本未部署。步骤见 [系统登录](../guides/login.md)。


2026-12-19 媒体键与原生音量提示的 N100 验证：

- 完整 workspace **318 passed / 0 failed / 21 ignored**：主程序 291、算法 15、安装 CLI 8、图像模型 4。
- 新增 **26 项默认回归**：有界队列、合并顺序、后台唤醒、进程回收、真实 Wayland 输入/菜单、模式保持、锁屏隔离、暂停/重载取消和媒体 IPC。
- 另行执行的 **原生 OSD GPU 回归通过**：100%/150%/200% 缩放、负输出原点、缓存、全屏/锁屏、光标层级、选区光标开关和 Screenshot/ScreenCast 过滤。
- 最终发布版 workspace 构建通过，无编译警告；两份 TOML、安装预览、Rust 格式和 Git 空白检查通过。安装预览只更新两个程序，现有配置和会话资源继续适用。
- N100 的系统音频缺少 `pipewire-audio`，默认节点不存在；音频组件安装和真实扬声器/麦克风验收留给用户。没有自动改变音频路由。
- 示例配置已增加 `[media]`，现有 TOML 使用默认值即可；旧外部 OSD 默认调用已删除。配置、安装和测试命令见 [MEDIA.md](../guides/media.md)。

2026-12-18 原生通知的 N100 验证：

- 完整 workspace 回归 **292 passed / 0 failed / 20 ignored**：主程序 265、算法 15、安装 CLI 8、图像模型 4。
- 新增 **23 项默认回归**，包含真实 Wayland 输入和激活，以及私有 D-Bus 的通知替换、图片、动作信号、关闭、服务退出与名字冲突。
- 专门执行的 **真实 GPU 通知测试通过**：150% 缩放、负输出原点、图标像素、缓存复用、原生截图/共享过滤和锁屏隐藏。
- 发布版 workspace 构建通过，无编译警告；新版程序的 **18 个私有会话场景通过**，覆盖退出、崩溃、重启、启动/清理 CLI 和排队 Portal 退出冲突。实际用户会话环境保留，产物位于 N100 `/tmp/lingxi-native-notifications-session-20261218-final/`。
- 示例 TOML 和 N100 现有个人配置通过发布程序检查；安装预览确认配置及会话文件无需改动，Rust 格式检查通过。
- 通知使用内置模块与标准 D-Bus；没有安装第三方通知程序或修改飞白。
- 实际飞书/浏览器消息、会议对端共享和物理多屏需继续交互式验收。完整说明见 [NOTIFICATIONS.md](../guides/notifications.md)。

2026-12-17 用户安装入口的 N100 验证：

- **8 项真实 CLI 安装回归通过**：只读预览、重复安装、配置/后端/库目录继承、托管与直接运行进程拒绝、缺少截图程序、符号链接目标保护，以及写入/服务重载失败恢复程序、权限、配置和会话文件。
- 完整 workspace 回归 **269 passed / 0 failed / 19 ignored**：主程序 242、算法 15、安装 CLI 8、图像模型 4。新增的两项安装参数单测计入主程序。
- 发布版 workspace 构建通过，无编译警告；全仓库格式检查和 Git 空白检查通过。
- 原有私有会话验证 **18 个场景通过**：正常/崩溃/重启 3、启动 CLI 5、清理 CLI 8、排队 Portal 退出冲突 2；真实用户激活环境保留。
- 安装用例只写入临时目录并使用私有服务替身；会话验证使用私有名称。日志位于 N100 `/tmp/lingxi-install-20261217-focused.log` 和 `/tmp/lingxi-install-20261217-validation.log`，私有会话产物位于 `/tmp/lingxi-install-session-20261217/`。
- N100 实际配置的 `install --dry-run` 通过：仅主程序计划更新，截图程序、配置和会话文件均匹配现状；配置、已安装程序、profile 和用户单元校验和保持不变。日志位于 `/tmp/lingxi-install-20261217-preview.log`。
- 实际主目录安装需用户先退出灵犀，再运行新入口；当前桌面未被自动替换或重启。

2026-12-17 原生 TTY 切换的 N100 验证：

- 新增 **7 项真实 Wayland 输入回归**与 **2 项键值匹配回归**，全部通过。覆盖 F1–F12、重复按键、配置/模态优先级、popup 键盘抓取、锁屏、暂停后的迟到释放，以及丢失释放后的下一次普通按键。
- `cargo test --offline --locked --workspace -j 2 -q -- --test-threads=2`：主程序 240、算法 15、图像模型 4，共 **259 passed / 0 failed / 19 ignored**；专门环境用例保持显式跳过。
- `cargo build --offline --locked --workspace --release -j 2` 通过，无编译警告；全仓库格式检查与 Git 空白检查通过。两处旧截图文件仅整理格式。
- 自动回归通过模拟输入与独立 Wayland 连接验证请求和状态，未执行实际 TTY 切换；当前 N100 桌面保持运行。真实 libseat 切走/返回、锁屏中切换及物理输出恢复仍待人工验收。
- 日志位于 N100 `/tmp/lingxi-tty-20261217-focused.log` 与 `/tmp/lingxi-tty-20261217-validation.log`。

2026-12-16 会话退出修复的 N100 验证：

- 工作区测试 **250 passed、0 failed、19 ignored**：主程序 231 项、算法 15 项、图像模型 4 项。
- 旧版已在私有 systemd 单元中复现：GTK 服务保持启动任务时，图形 target 自动停止事务被拒绝，退出后仍保持 active。
- 会话验证 **18 个场景通过**：正常/崩溃/重启 3 项、启动 CLI 5 项、退出 CLI 8 项，以及环境已清空/仍由本实例持有的实际排队冲突 2 项。新旧实例、其他桌面、交接和环境清理失败均覆盖。
- 离线发布构建通过，无编译警告；修改的 Rust 文件通过格式检查。
- 所有 systemd 单元使用私有名称；实际桌面 target 和用户激活环境未被测试修改。源代码及日志在 N100 `/home/jzy/code/lingxi-session-exit-20261216/`，具体私有单元产物路径记录在 `validation-session-artifacts.txt`。

2026-12-16 核心修复的 N100 验证：

- 工作区测试 **249 passed、0 failed、19 ignored**：主程序 230 项、算法 15 项、图像模型 4 项。
- 另显式运行 **11 项 GPU 回归**，全部通过：装饰热重载/窗口捕获/前景对话框 3 项，已有的多屏/光标/锁屏/截图/显示桌面 8 项。
- 离线发布构建通过，无编译警告；修改的 Rust 文件通过格式检查。
- 覆盖先确认后热插拔、几何/对象替换、资源失效/恢复、认证取消和迟到结果。GPU 测试比较实际像素并检查重复场景零损伤。
- 验证源码与日志位于 N100 `/home/jzy/code/lingxi-core-fixes-20261216/`。输出变化由模拟输出和资源代次测试；没有替换当前桌面，物理拔插与 VT/挂起仍待人工验收。

2026-12-15 会话服务的 N100 验证：

- 工作区测试 **241 passed、0 failed、16 ignored**：主程序 222 项、算法 15 项、图像模型 4 项。
- 最终发布版构建无编译警告；格式与 Git 空白检查通过。真实启动 CLI 的五个私有夹具场景通过，覆盖登录身份传入、首次启动、失败恢复、重叠图形会话、未授权后端和 SSH 拒绝。
- systemd 私有 unit 测试通过：就绪顺序、正常退出、崩溃、重复启动，图形服务和所属子进程回收，音频服务及真实会话环境保留。
- 真实安装入口生成临时 XDG 配置，私有 D-Bus 自动激活公共 Portal/wlr/GTK；ScreenCast 发布屏幕与窗口，FileChooser v4 可用。
- SHM 与 DMA-BUF 的屏幕/窗口流通过；持续共享 300 帧、299 次内容变化；取消、再次共享、缩放/旋转重新协商和锁屏停止通过。
- 原来运行的 DRM 灵犀实例没有被替换，隔离共享测试结束后没有该私有 runtime 的残留进程。

对应产物为 `/tmp/lingxi-session-units-20261215-04/` 和
`/tmp/lingxi-session-capture-20261215-01/`。真实 DRM 标准入口重启、具体 Firefox/Teams
通话对端，以及物理多屏/恢复仍需人工验收。

上一轮锁屏清理基线 `c46c9e5` 的 N100 自动验证：

- 工作区测试 **231 passed、0 failed、16 ignored**：主程序 212 项、算法 15 项、图像模型 4 项。
- 另显式运行 `native_wallpaper_gpu`，通过。
- 发布版构建无编译警告，Rust 格式和 Git 空白检查通过。
- 发布版原生锁屏离屏验证通过：覆盖确认、壁纸压暗、界面显示、锁定时拒绝截图/改锁屏配置、未提交密码时无认证进程。
- 发布版剪贴板验证通过：来源退出后文字保留、后台监听、截图 PNG、清空。

16 个默认忽略项包含需要现有 GPU/浏览器/飞白/编辑器的环境用例，以及一个仅由测试
父进程启动的认证子进程夹具。它们不是失败项，也不能算作本次全部通过；部分已在
更早的指定环境中显式运行。旧外部锁屏的测试和其上游问题排除项已删除。

最近一次清理验证产物位于 N100：

```text
/tmp/lingxi-lock-cleanup-native-20261215-01
/tmp/lingxi-lock-cleanup-clipboard-20261215-01
```

用户已反馈正常的场景包括终端启动、窗口操作、Firefox 菜单/文件对话框、飞白自启动、
截图以及原生锁屏。实际双屏因没有连接第二块屏幕而后置。用户试用反馈、协议模拟、
GPU 离屏结果分别记录，不能互相替代。

自动认证测试使用私有 PAM 目录和测试模块，没有修改系统 PAM 或尝试用户真实密码。
具体历次日志和 hash 见 [N100 历史验证记录](validation-history.md)。

## 更早的 N100 验证记录

## 标准会话服务验证 — 2026-12-15

会话服务基于 main 3ffc777 实现，开发验证目录为 `/home/jzy/code/lingxi-session-integration-20261215`。
工作区回归 241 passed、0 failed、16 ignored（主程序 222、算法 15、图像模型 4）。
标准安装/start/check、图形 target、D-Bus 后端激活与环境归属清理的设计见
[会话服务](../design/session-services.md)。原来的手动服务和配置脚本已经删除。

systemd 私有 unit 验证通过正常退出、崩溃、再次启动、就绪顺序，以及图形服务/子进程
回收、独立音频服务和真实用户环境保留。使用模拟主进程，没有接管物理座席。
产物：`/tmp/lingxi-session-units-20261215-04/`。

最终发布版的五个真实 CLI 夹具场景通过：首次启动、失败恢复、已有图形会话、未授权
后端、SSH 启动拒绝；验证只传入原登录会话/座席/VT 身份。产物为
`/tmp/lingxi-session-cli-20261215-final/`，完整最终回归日志为
`/tmp/lingxi-session-final-tests-20261215.log`。发布版构建无编译警告；格式与空白检查通过。

新安装入口生成临时 XDG 文件，私有 D-Bus 自动激活公共 Portal、wlr 和 GTK 后端。
ScreenCast 来源位图为 3，GTK FileChooser v4 可用；屏幕/窗口的 SHM 和 DMA-BUF 流、
取消/重试、缩放旋转重新协商、持续 300 帧（299 次变化）和锁屏停止均通过。
产物：`/tmp/lingxi-session-capture-20261215-01/`。

真实 DRM 会话保持原来的实例运行，没有自动安装软件包或修改用户的真实会话配置。
具体 Firefox/Teams 通话及新的标准入口重启需用户实测；公司笔记本部署仍待最终确认。

日常从 main 主仓库重新编译，安装缺少的后端/会话管理器并登记用户配置：

```sh
cd /home/jzy/code/lingxi
cargo build --workspace --release --locked -j 2
sudo pacman -S --needed xdg-desktop-portal-wlr wireplumber
./target/release/lingxi session install --config /home/jzy/code/lingxi/lingxi.toml --apply
```

安装不结束当前桌面。保存工作并退出旧灵犀后，在本地 TTY 的主仓库目录执行
`./target/release/lingxi session start`；进入新会话后用
`./target/release/lingxi session check` 检查，再实测 Firefox/Teams。

## 上一轮原生锁屏清理验证 — 2026-12-15

代码基线 c46c9e5，已推送。当前能力、未完成功能和优先级见 [实现状态](status.md)。
主仓库是 /home/jzy/code/lingxi；日常启动使用 main 与 lingxi.toml，旧 worktree 只用于复现对应旧版本。

最近工作区回归：231 passed、0 failed、16 ignored（主程序 212、算法 15、图像模型 4）。
另外显式运行 native_wallpaper_gpu 通过；发布版编译无警告，格式与 Git 空白检查通过。
发布版独立原生锁屏和剪贴板 smoke 均通过，产物在：

```text
/tmp/lingxi-lock-cleanup-native-20261215-01
/tmp/lingxi-lock-cleanup-clipboard-20261215-01
```

16 个默认忽略项需要特定 GPU/应用夹具或仅供子进程测试入口使用；不能算作本次全部通过。
旧外部锁屏实现、客户端运行文件和专用测试已删除，不再保留其上游问题排除项。
PAM 自动测试使用私有配置和测试模块，不修改系统认证配置，也不尝试用户密码。

用户已有正常反馈：终端/窗口操作、Firefox 菜单和 Ctrl+O、飞白自启动、截图、原生锁屏。
实际双屏、拔插/VT/挂起恢复及数小时/数日运行仍需人工验收。当前 DRM 没有主动处理
Ctrl+Alt+F1–F12 切换，恢复处理已有实现；用 OUTPUTS.md 的系统 chvt 方法分别测试。
Portal 捕获链路已实现，常规会话服务管理仍待完善。公司笔记本没有部署，继续等待最终确认。

## 历史环境与集成

以下章节保留其当时的版本、配置、统计和 hash。“未实现”“默认禁用”“未合入”等描述
只适用于标明日期的阶段；不得用于判断当前 main。历史二进制应配当时配置，新字段可能使旧程序拒绝启动。

Test machine: Intel N100, Arch Linux x86_64, Rust 1.100.0, existing Mesa/GBM/EGL,
Wayland, libinput and libseat libraries. No system packages were installed or
upgraded. No company laptop files or desktop configuration were changed.

During the initial stabilization, `/home/jzy/code/lingxi` was preserved at `39b01e2`.
Its existing focus edits were recorded in `752d8e4`. After N100 acceptance, the
complete history was integrated into its `main` at `167d0f6` and pushed to GitHub.
The original `.bak2` files remain intact; persistent backup:
`/home/jzy/code/lingxi-pre-main-20261130-t7e04a2x`. Subsequent development uses an
isolated Git worktree during validation. Accepted source changes are integrated
into main separately, without replacing the current executable.

## 运行时配置、IPC 和输出规则 — 2026-12-04

验收补充（2026-12-08）：用户已启动优化候选，确认运行与 IPC 查询正常，并授权提交/合入 main。SSH 会话不会继承合成器子进程的 LINGXI_SOCKET；fish 可用当前会话的 set -gx 设置实际 socket，或传 --socket。人工双屏、模式/设备恢复与 NVIDIA 验收仍保持后置。

基线 cfc85a7；开发分支 codex/runtime-config-20261204，worktree `/home/jzy/code/lingxi-runtime-config-20261204`。提供每实例私有 Unix socket、只读查询、完整候选配置校验/重载，以及按连接器的显示模式/启停/缩放/旋转/位置规则。IO 与解析线程通过 Calloop 类型化命令桥接，主线程独占修改模型，慢客户端/超时请求仍计全局未完成预算，空闲不轮询。

完整 **177 tests passed，0 failed，0 ignored**（162 main/GPU/IME/Firefox + 15 algorithms）；fmt/all-target Clippy correctness/suspicious、优化发布构建和配置检查通过。新 wl_compositor-v6 preferred-buffer 通知与 fractional-scale、晚建 popup/cursor/IME、winit flip、按键释放、动画关闭、隐藏窗口、错误配置及设备准备故障都有回归。connected 能力先完整读取，启用子集再分配 CRTC。硬件失败无法承诺旧资源永在：先回滚旧计划，回滚也失败则保留旧配置/revision、撤无效输出并进入既有恢复路径。

真实 Alacritty 端到端验收两轮通过，最终 release hash：`b91f772c93c4bfa572ef9a4dd4d0851d7a32df9bca272d46183c5a6a4d93dccf`。记录 `/home/jzy/code/lingxi-runtime-config-review-20261204`，脚本 `scripts/config-smoke.py`。主分支和旧二进制保留，真实双屏、物理模式/VT/设备恢复及 NVIDIA 仍需以后独立验收。完整设计与手动操作见 RUNTIME-CONFIG.md。

## Cross-process dialogs and ungrabbed menu input — 2026-12-04

Acceptance: the user restarted the candidate and confirmed the floating Ctrl+O
dialog and Firefox menu actions work, then requested committing all candidate
changes to main. The pointer/session changes are included. Physical dual-monitor
testing remains deferred until another monitor is available.

The user confirmed Ctrl+O works after the earlier session environment repair.
Remaining symptoms: the portal chooser appears under a floating Firefox, and
hamburger menu actions do nothing. The current worktree is on
`codex/dialog-menu-20261204`, retaining every pointer/session change based on
main `861db2b`. Main integration and a running desktop restart are separate.

The portal reported `Failed to associate portal window with parent window` and
`Unhandled parent window type`; no foreign globals existed. Added xdg-foreign-v2
with a protocol adapter feeding the existing WindowPolicy. Parent attachment
before/after mapping shares workspace/output placement and descendant stacking.
Explicit user placement is retained; handles and all related imports are revoked
on object/toplevel/surface destruction. The N100 GTK library exposes both v2
exporter/importer interfaces. A protocol test exposed a self-parent deadlock in
Smithay 0.7's dispatcher, so shell validation runs outside surface locks. This
adapter also tracks multiple children per handle rather than a single child.

An independent Firefox 161 profile reproduced Settings clicks failing. The
pointer hit the popup with correct coordinates, but the compositor moved keyboard
focus from root to popup before button press. Firefox destroyed the popup and
received release on its root. Ordinary click focus now selects the root while
pointer events still select the hit leaf; explicit popup grabs retain their focus.
The new protocol case fails before the fix; the actual browser trial opens the
Settings page afterward. Production logic has no Firefox/toolkit/hardware name
conditions.

All **150 tests pass**: 135 main/protocol/GPU/IME/application tests and 15 algorithms,
including all ignored environment tests run sequentially on N100. Six new foreign
cases cover separate clients, early/late attachment, negative/secondary outputs,
hidden parents, explicit placement, invalid handles, self-parent rejection,
revocation and multiple dialogs sharing a handle. Existing nested popup,
hardware-rendering, input-method and frame scheduling cases pass. Fmt and Clippy
correctness/suspicious pass; advisory style warnings remain.

Artifacts: `/home/jzy/code/lingxi-dialog-menu-validation-20261204`.
Optimized release and configuration checks pass; candidate SHA-256:
`07348618e22f5f1bf610bbff4559dc88b923d622136e9319332fb2c2a22e7061`.
During automated validation, the live process remained on ac1; main and Feibai
binary hashes were unchanged.
The previous ac1 binary is separately preserved at
`/home/jzy/code/lingxi-pointer-session-validation-20261204/baseline-ac1/lingxi`;
its full source including untracked files is archived locally. The new source
includes every earlier candidate change. No system packages or Feibai source
were modified. The user subsequently confirmed real Ctrl+O stacking after restart.
Physical dual-monitor testing remains deferred. See DIALOG-MENU.md
for startup and rollback instructions.

## Render-subsurface gestures and native session environment — 2026-12-04

Worktree `/home/jzy/code/lingxi-pointer-session-20261204`, branch
`codex/pointer-session-20261204`, based on main `861db2b`. The user reports that
native dragging/resizing, maximize and fullscreen work on the previous candidate.
Launching Firefox opens a new window on the current workspace, which the user
explicitly prefers. This behavior is retained; explicit xdg activation remains
separate from ordinary creation.

Super mouse gestures were reproduced failing when a real client subsurface was
hit; the old direct root registry lookup returned no window. The fix uses the
existing surface_window ownership resolver. Two new real Wayland tests cover
Super move/resize without leaking buttons and native subsurface dragging with
its complete button pair. The window model/input coordinate chain is unchanged.

Ctrl+O correlated with xdg-desktop-portal-gtk failing because the user service
activation environment lacked WAYLAND_DISPLAY. Current N100 D-Bus/systemd user
environment was updated and the failed GTK portal reset/started. It is active,
and a public Settings.Read request succeeds. No packages were installed and the
live compositor/browser were not restarted; actual Ctrl+O retry remains manual.

The candidate adds explicit --drm --session export, after the Wayland socket is
registered and before autostart. A dedicated adapter invokes the existing helper
with literal argv, exports only session display/type/desktop values, bounds startup
waiting to two seconds and reaps timeout failures. Headless/winit/default starts
and configuration checks do not export. Three isolated helper tests and a CLI
scope test run without changing the real user service environment.

All **141 tests pass**: 126 main/protocol/GPU/input-method tests and 15 algorithms.
Validation artifacts: `/home/jzy/code/lingxi-pointer-session-validation-20261204`.
Architecture and manual startup are documented in SESSION-ENV.md.
Format, all-target, Clippy correctness/suspicious and release configuration checks
pass; advisory warnings remain. A 30-second isolated Firefox/Alacritty trial retains
both mapped clients with 308 dispatches. Idle and callback pacing retain the
previous one-draw idle and 178-callback/two-draw results. Release SHA-256:
`ac1e63ed25b02210ecd945c193a9b911fe8c5ea8c5c614892795b5c225c3bfc2`.


## Native window behavior and activation — 2026-12-04

The accepted multi-output change was committed as `3972970` and fast-forwarded
into both local and N100 `/home/jzy/code/lingxi` main at the user's request.
This integration preserved the existing main executable and running candidate.
Development uses `/home/jzy/code/lingxi-window-behavior-20261204`, branch
`codex/window-behavior-20261204`, based on that exact commit. Architecture was
written in [WINDOW-BEHAVIOR.md](../guides/windows.md) before implementation.

All **135 tests pass**: 120 main/protocol/GPU/input-method cases and 15 algorithms.
Fifteen new cases cover floating geometry through tiling/unmap/output replacement,
parent-owned initial placement and stacking, fixed-size windows and explicit
placement, parent hide/remap/destroy, family workspace/output moves including
unmapped children, independently moved children, capability publication,
tiled/resizing/maximized/fullscreen state, native drag provenance/release,
single-edge resize/cancel/unmap, initial fullscreen intent, hidden-window activation,
pending-map activation, invalid/expired/replayed tokens, bounded credentials and
pause/lock invalidation, and avoiding configure feedback on unchanged maximized
commits/layouts. Existing GPU/Feibai/multi-output regressions pass.

Format/all-target compilation and Clippy correctness/suspicious checks pass;
advisory style warnings remain. Validation artifacts:
`/home/jzy/code/lingxi-window-validation-20261204`. Physical single-display acceptance
of the new candidate is pending, and true dual-display testing remains deferred
until the user has a second monitor. The user authorized committing and integrating
this candidate into main before manual testing; acceptance will be recorded separately.

The final optimized release passes isolated headless and nested Winit Alacritty
hardware EGL trials (Intel ADL-N). Eight idle seconds have one dispatch/one draw;
a frame-only client receives 178 callbacks with two draws. The final 30-second
Firefox/Alacritty trial retains both mapped clients with 316 dispatches. An initial
trial exposed repeated maximize configuration, now fixed and regression-tested.
These controlled samples are not a general performance benchmark.
Release SHA-256: `4dcb61aad67678028132dc664e3221e9c10bc623e850a5c79514675d631a872b`.

## Synchronized multi-output workspaces — 2026-12-04

Worktree `/home/jzy/code/lingxi-multi-output-20261203`, branch
`codex/multi-output-20261203`, based on accepted main `ef06e4e`. The user selected
one global workspace, presented through separate per-output layouts. Design was
written before implementation in [MULTI-OUTPUT.md](../design/multi-output.md).

All **120 tests pass**: 105 main/protocol/GPU/input-method cases and 15 algorithms.
New tests exercise synchronized workspace selection, creation output and delayed
mapping, per-output fullscreen and explicit requested output, cross-output focus,
slot swapping, moving to empty outputs, floating drag, retaining output on workspace
moves, migration of visible and hidden layouts, fullscreen conflicts, no-output
clients and reconnect, nonprimary layer reservations/popups and independent
callbacks. Subtree merge and identity replacement retain persistent ratios.

Real GPU tests draw two differently colored windows with negative output origins
and simulated scales 1, 2 and 1.5. Exported pixels, physical surface extents and
actual client pointer events agree; cursor hotspots and popup coordinates follow
the same conversion. Unchanged windows/shadows/help HUD retain zero damage.
An additional Feibai trial uses its unchanged executable and isolated configuration,
checking negative nonprimary candidate bounds, bottom-edge avoidance and Chinese
commit after cross-output movement.

Format/all-target checks, Clippy correctness/suspicious checks, release compilation
and both example/test configuration checks pass; advisory style warnings remain.
The optimized release passes isolated hardware-EGL Alacritty trials on headless
and nested Winit backends (Mesa Intel ADL-N). Eight seconds of an empty scene has
one dispatch/one draw; a frame-only client receives 178 callbacks with two draws.
A 30-second Firefox/Alacritty trial retains both mapped clients and exports its
snapshot. These are smoke/regression results, not general performance benchmarks.

Release SHA-256: `191087f98c2d8e0179be9c6aed2975ab44a06927abe6838d47d0247906591758`.

Artifacts: `/home/jzy/code/lingxi-multi-validation-20261204`. Physical dual-monitor
acceptance is deferred until a second display is available. Automated validation preserved
the previous running desktop and main executable.
Current DRM outputs use automatic horizontal placement at scale 1. Full output
configuration, client fractional-scale feedback, rotation/mirroring, independent
workspace switching, device-specific absolute input mapping and GPU migration
remain outside this phase. Manual multi-screen steps are in MULTI-OUTPUT.md.

The user manually restarted the candidate and reported normal initial use on a
single display. Read-only inspection confirmed the running executable is
`/home/jzy/code/lingxi-multi-output-20261203/target/release/lingxi` with the exact
validated release SHA above. No second monitor is currently available; real
dual-monitor interaction and hotplug acceptance are explicitly deferred.
This observation does not establish long-duration stability or multi-screen acceptance.

## Output lifecycle, first stage — 2026-12-03

Worktree `/home/jzy/code/lingxi-output-lifecycle-20261203`, branch
`codex/output-lifecycle-20261203`, based on accepted main `2dacc13`.
The architecture was written in [OUTPUTS.md](../design/outputs.md) before changing Rust code.

This stage introduces a shared logical output registry, compatible unique CRTC
allocation, staged KMS resource generations, coalesced hotplug requests and VT
restoration retries. Output removal retains windows/workspaces, closes output
layers and delays protocol-global reclamation. Zero connected outputs is an idle
state. Pointer and fullscreen/tiling geometry support nonzero origins.

**107 tests** include 94 protocol/main cases and 13 algorithms. New cases exercise
real global removal and a racing bind, reconnect/callback progress, stable output
and window identity, hidden floating-window recovery, layer closure, offset
geometry, all 512 three-connector compatibility graphs, and device transitions.
The ignored read-only DRM probe checks actual N100 connectors without taking DRM
master or creating scanout surfaces. Existing Feibai tests use its unchanged
executable and isolated per-test configuration.

Validation artifacts: `/home/jzy/code/lingxi-output-validation-20261203`.
The user restarted the physical DRM release and reported normal initial use, then
authorized committing, integrating into `/home/jzy/code/lingxi` main and pushing.
Read-only inspection confirmed the exact release hash, Intel GPU activity in
Lingxi/Alacritty and Feibai's native input-method/virtual-keyboard connection.
Unplug/reconnect and VT recovery remain separate manual acceptance cases. Source
integration does not replace the running executable. Independent per-output
workspaces, scaling controls and complete renderer migration between GPUs are
outside this stage.

## Event runtime and output scheduling — 2026-12-03

Worktree `/home/jzy/code/lingxi-runtime-scheduling-20261203`, branch
`codex/runtime-scheduling-20261203`, based on accepted main `6c1fb3e`.
See [RUNTIME.md](../design/runtime.md) for ownership, SDK research and manual acceptance.

All **94 tests pass**: 81 main/protocol/GPU/Feibai tests and 13 algorithm tests.
The new cases cover actual Wayland readiness, an invalid peer alongside a healthy
client, process exit, background completion, independent refresh deadlines,
pending-frame work, retry backoff, visual timers, callback output ownership and
hidden workspaces. Existing cursor/menu/IME/input/GPU behavior remains covered.
Clippy correctness/suspicious checks and release compilation pass; advisory style
warnings remain.

An eight-second isolated empty scene reduced dispatches from approximately 500
to one, while drawing its initial scene once in both versions. A mapped SHM
client requested frame callbacks for three seconds without changing pixels:
about 178 callbacks completed, with two total scene redraws over the eight-second
session. This is an event/pacing regression test, not a general CPU benchmark.

Alacritty and nested Winit release trials confirmed Intel hardware EGL and
retained mapped clients. An isolated Firefox/Alacritty release trial also passed.
Logs and JSON live in `/home/jzy/code/lingxi-runtime-validation-20261203`.
The user restarted this release on physical DRM and reported no apparent issues
in initial use, then authorized integration into `/home/jzy/code/lingxi` main.
Read-only inspection confirmed the exact validated executable, Intel GPU activity
in Lingxi/Alacritty, and Feibai's native input-method/virtual-keyboard bindings.
The terminal's SSH session was producing output during inspection, so those CPU
samples do not establish physical-desktop idle savings. Actual VT recovery and
long-duration usage still require acceptance. Automated validation and source
integration did not replace the running executable.

## Renderer device feedback — 2026-12-02

The accepted cursor/popup change was committed as `d9d85a8` and fast-forwarded
into `/home/jzy/code/lingxi` main; this commit has not been pushed. GPU development
uses `/home/jzy/code/lingxi-dmabuf-feedback-20261202` on
`codex/dmabuf-feedback-20261202`, based on that exact commit.

All **83 tests pass**, including seven new device-policy and real Wayland
feedback tests, the existing GPU tests, Feibai composition/menu recovery,
cursor/popups, key provenance, lifecycle and layout regressions. Clippy
correctness/suspicious checks and the optimized release build pass.

The three backends now share active-EGL device discovery and import-format
publication. Smithay publishes DMA-BUF v5 with default and surface feedback,
including correct device identifiers and sampling formats/modifiers. Legacy v3
clients receive the same main-tranche formats. No vendor-specific code or fixed
device path is used; missing device metadata and explicit software rendering
have documented fallback behavior. See [GPU.md](../design/gpu.md).

Isolated 1280×720 offscreen-output validation confirmed both headless and nested Winit
provide Intel ADL-N EGL to Alacritty, and advertised feedback matches the actual
renderer device. One eight-second, 30 Hz text-output sample measured Alacritty
CPU at 73.87% before the change (llvmpipe), 2.62% after it (headless), and 2.87%
in nested Winit. All three static terminal samples were 0.00%. CPU percentages
use one logical core as 100%; this controlled comparison is not a general
benchmark. Other vendors remain untested. All clients stayed mapped through
offscreen capture. Persistent logs and JSON:
`/home/jzy/code/lingxi-gpu-validation-20261202/comparison-final`.

Final release binary: 9,693,608 bytes, SHA-256
`153ca9b7e43b45922cea1d341a391dfba06adcbc4bbd3e3fe5f24d8463b43d79`.

This validation did not restart the live N100 session, replace its executable,
install packages, or modify Feibai/company-laptop files. Physical DRM runtime
acceptance and restarting real applications remain manual steps in GPU.md.

## Cursor and popup architecture — 2026-12-02

Worktree `/home/jzy/code/lingxi-cursor-popup-20261202`, branch
`codex/cursor-popup-20261202`, based on the accepted complete `167d0f6` revision.
This change is now committed as `d9d85a8` and integrated into main.
See [CURSOR-POPUPS.md](../design/cursor-popups.md) for state boundaries and manual acceptance.

All **76 tests pass**, including real Wayland clients, three offscreen GPU tests,
real independent Feibai composition and menu-recovery trials, virtual-keyboard
event provenance, and immutable keymap snapshots that preserve the sender's FD
offset. Existing lifecycle/layout/shortcut/activation/IME tests remain covered.

The shared logical cursor accepts named, surface and hidden requests; gesture
appearance is derived from control state, with cached theme animation and cursor
surface frame callbacks. Popup policy owns parent identity and constraints while
Smithay owns the tree/grabs. Delivered keyboard focus updates window activation
and selection/text focus consistently. Ordinary keys and the Smithay 0.7 raw virtual
keyboard path share exact event provenance; no framework source changes are used.

Menu tests cover child destruction, keyboard focus restoration, outside-click
consumption, positioner constraints, one reposition/configure pair per token,
reactive movement, layer-shell attachment, owner unmap/destroy, workspace movement,
seat pause, internal lock and modal controls. GPU tests render the scaled client
cursor, check hotspot changes without pointer movement, verify unchanged cursor
scenes have no damage, and compare rendered popup points with real client motion.

Persistent logs: `/home/jzy/code/lingxi-cursor-popup-validation-20261202`.
Automated validation does not restart or interact with the current N100 desktop.

The shared pointer projection handles relative/absolute input and scene changes.
Stationary pointers update when a popup appears, moves or disappears; unchanged
targets produce no extra motion events. Cached requested projection is distinct
from Smithay's grab-filtered focus. Seat pause suppresses automatic projection
and virtual input; successful DRM reactivation resumes it. Tests cover popup
mapping/repositioning without mouse movement, static idle, modal exit and resume.

Final Clippy correctness/suspicious checks pass; existing advisory style warnings
remain. The optimized release passed both configuration checks and a 30-second
isolated Firefox/Alacritty trial with both native clients mapped.
Release binary: 9,641,168 bytes, SHA-256
`b6643b4efbd006f25b7cad29e49b68ee385061bafe20b2ca1bfb9f162872e900`.
Source and binary validation summary: `lingxi-cursor-popup-validation-20261202/summary.json`.

## Pointer geometry correction — 2026-11-30

Isolated repair checkout: `/home/jzy/code/lingxi-pointer-fix-20261130`, based on
the complete HJKL/native-IME revision `b3c341a`.

Window hit testing now uses the root-surface origin, matching the renderer:
`space.element_location(window) - window.geometry().loc`. Previously, nonzero
client decoration/shadow offsets displaced pointer coordinates and input bounds.
Zero-origin windows, including typical fullscreen clients, hid the defect.

All **61 tests pass**, including the existing Feibai/GPU tests and two new pointer
regressions. The new tests fail on the old implementation with an error exactly
equal to the geometry offset. They verify real Wayland client coordinates through
both relative and absolute input routes, geometry changes, fullscreen/restoration,
floating placement, all four surface edges, outside-surface rejection and clicks.
The GPU regression obtains its screen position from the production render element
and compares it with the client's actual `wl_pointer` events. Clippy correctness
and suspicious-use checks pass.

The repair release also passed a 30-second isolated Firefox/Alacritty trial with
both native clients mapped. Binary: 9,547,408 bytes, SHA-256
`3f1c193de387582e704203a9761959650886556710e53e22d78fc215a21203a5`.

Validation logs: `/tmp/lingxi-pointer-fix-validation-rcbf8e8n`.
Automated validation kept the previous session and its executable intact. To try the repair,
end the old session with Super+Shift+E, release modifiers, then press Enter. From
a local available TTY:

```sh
cd /home/jzy/code/lingxi-pointer-fix-20261130
./target/release/lingxi --drm --config lingxi.feibai-n100.toml --no-autostart
```

Open Firefox and another window, then verify tab-close buttons, text selection,
menus and scrollbars in the tiled Firefox window. Repeat after entering and
leaving fullscreen. The user confirmed that the reported Firefox pointer offset
is resolved in the repair version on the N100 desktop.

## HJKL defaults — 2026-11-30

Branch `codex/hjkl-20261130`, isolated checkout `/home/jzy/code/lingxi-hjkl-20261130`,
based on the complete native-IME revision. Default focus/move now supports HJKL and
arrows together; Shift keeps its existing movement meaning. Lock reservation moves
from Super+L to Super+Alt+L; internal locking remains disabled by default.

All **59 tests pass**, including native Feibai/GPU verification. Clippy correctness
and suspicious-use checks pass; advisory style warnings are retained.

Regression tests cover all four letter directions, all four tiled swaps, floating
movement and held-key repeat, consumed releases, custom unbind and application
Ctrl+L/Alt+H delivery. Native Feibai testing also exercises desktop Super/Shift chords in both modifier
press/release orders,
then confirms Chinese composition resumes and commits `你好`. The keyboard router
updates XKB before coordinating text input and forwarding, so the IM grab cannot
interpret desktop Shift chords as a language toggle. Super chords end pending preedit;
already committed text is retained. No Feibai source or user configuration changes.

HJKL release binary: 9,547,312 bytes, SHA-256
`41358a6c98affcf878ce500b0f1d31aa114627644434180c2085ade45d0deca0`.
CLI checks confirm both HJKL and arrow aliases, Super+Alt+L lock reservation, and
valid default/native-Feibai configurations. Full validation logs are in
`/tmp/lingxi-hjkl-validation-20261130`.
Firefox and Alacritty also passed a 30-second release trial, with both clients mapped;
artifacts are in `/tmp/lingxi-hjkl-release-final-20261130`.

## Native input method revision — 2026-11-30

Branch `codex/feibai-20261130`, isolated checkout `/home/jzy/code/lingxi-feibai-20261130`.
Only Lingxi changed. Feibai remains an independently started program on its original
source commit and executable. The prior Lingxi checkouts/binaries and original repository remain intact.

**57 tests pass**, including the existing GPU test and real independent Feibai integration.
The latter uses an isolated minimal dictionary/profile/socket to verify composition and
`nihao → 你好`, virtual Ctrl+C forwarding, focus transitions and ordinary keys without text input,
re-enabling composition, candidate placement during floating moves, bottom-edge avoidance,
modal input suspension and recovery after Feibai disconnects. Separate tests verify the
configured executable sees both privileged managers while other programs do not, and
virtual keys do not reach applications during quit/help UI or internal lock.

Full logs and a real Feibai candidate GPU screenshot are in
`/tmp/lingxi-feibai-validation-20261130`. Clippy correctness/suspicious checks pass.
Use `lingxi.feibai-n100.toml` to enable the current Feibai executable explicitly;
`lingxi.example.toml` keeps the whitelist empty by default. See [INPUT-METHOD.md](../guides/input-method.md).

Native IM release: 9,552,888 bytes, SHA-256
`eca9230ff2becee927472cbb6eb0a6d8f63368ef21a0d181a5f7c65b485e41a2`.
The subsequent Firefox/Alacritty release trial passed for 30 seconds with both clients
mapped, 1,845 loops and 71 damaged frames. Sampled compositor RSS was 120,736 KiB.
Artifacts: `/tmp/lingxi-feibai-release-smoke-20261130`. These are idle-trial observations.
Feibai stayed clean on `b47acc2`; its existing executable was used throughout.

## Default shortcut revision — 2026-11-30

New branch: `codex/keybindings-20261130`, based on `bfaff44`.
New isolated checkout: `/home/jzy/code/lingxi-keybindings-20261130`.
The preceding isolated release and its running session remain intact; the original
checkout is still untouched. No display-manager configuration or system packages changed.

`cargo test --offline --locked -- --include-ignored`: **52 passed, 0 failed**.
The new tests cover directional focus/swap, frozen MRU history and held-key repeat,
local split resizing, right/bottom child signs and recursive minima, floating XDG
min/max constraints, mouse resize/cancel and tiled drag/swap through production
pointer routing, one-shot close with real client event capture, consumed releases,
ordinary Ctrl+C and right-click delivery, configuration merge/override/unbind,
quit confirmation requiring a fresh unmodified Enter, and seat-pause cleanup.

The GPU test additionally renders resize, quit and help text, verifies readable pixels,
checks unchanged overlays produce no damage and that dismissing the overlay restores
the prior scene. UI captures are in `/tmp/lingxi-keybinding-ui-20261130`.
Clippy correctness/suspicious checks and CLI configuration/list/version/error paths pass.
Full logs are in `/tmp/lingxi-keybindings-validation-20261130`.

Release binary: `/home/jzy/code/lingxi-keybindings-20261130/target/release/lingxi`,
9,517,520 bytes. SHA-256:
`a8388de2c258fe52784fe696e4cf1ea4c511a760101f984457f4158636db13fc`.

Firefox and Alacritty also passed a 30-second isolated **release** trial. Both clients
stayed mapped; 1,844 loops and 70 damaged frames were recorded, with sampled compositor
RSS 118,780 KiB (about 116 MiB). These are short idle-trial observations, not a benchmark.
The inspected screenshot and logs are in `/tmp/lingxi-keybindings-release-smoke-20261130`.
An additional GPU run with no `fc-match` available passed using the bitmap font fallback;
its resize/quit/help screenshots are in `/tmp/lingxi-keybinding-ui-fallback-20261130`.

For the **new** release:

```sh
cd /home/jzy/code/lingxi-keybindings-20261130
./target/release/lingxi --list-keybinds --config lingxi.example.toml
# After manually ending the old session, from a local available TTY:
./target/release/lingxi --drm --config lingxi.example.toml --no-autostart
```

New exit shortcut: **Super+Shift+E**, then release modifiers and press Enter.
Esc or clicking cancels. **Super+R** enters width/height adjustment, **Super+F1** shows
help. See [KEYBINDINGS.md](../guides/keybindings.md) for all bindings and migration instructions.
This is a historical release record. Current main uses native locking via Super+Alt+L;
see [NATIVE-LOCK.md](../guides/lock-screen.md) for configuration and physical acceptance.

## Previous stabilization verification

The following records describe the previous release in `lingxi-stabilize-20261128`.

`cargo test --locked -- --include-ignored`: **39 passed, 0 failed**, including:

- Real Wayland clients: delayed mapping into a background workspace, background
  destruction, null-buffer unmap/remap, focus on empty workspaces, moving windows,
  floating raise/visibility/retile and committed fullscreen state.
- Production input router: lock-time key releases update XKB modifiers, locked
  pointer input cannot focus clients, ordinary floating clicks do not drag,
  Super + click starts dragging, quit sets the flag checked by both manual loops.
- Lock state: protocol unlock cannot clear an internal lock; new clients cannot
  receive focus; simulated authentication failure stays locked and success restores
  focus. **These simulations do not validate the machine's real PAM password policy.**
- Algorithms: normal/dense/tiny layout bounds, leaf counts, persistent ratio updates,
  CSS diagonal Bézier, underdamped spring response, linear/zero-duration endpoints,
  animation cancellation and immediate geometry when animations are disabled.
- PAM callback malformed-count and echo-on prompt rejection; invalid configuration.
- Stable WindowId across unmap/remap and fresh IDs after destruction; mapping out
  of creation order; moving floating metadata and replacing target fullscreen intent.
- Thirty cycles of cross-workspace map/unmap/remap/floating/move/destruction, with
  model invariants checked at every dispatch boundary.
- Layer-shell reservations and restoration, exclusive layer focus, XDG activation,
  immediate floating moves during animation and one-pixel geometry updates.
- CLI option validation; strict configuration keys, actions, ranges and duplicate binds.
- Actual N100 GPU: GBM/EGL context on `/dev/dri/renderD128`, successful custom shader
  compilation, rendering a real wl_shm client's pixels to an offscreen framebuffer,
  reading them back, and confirming those pixels are absent from the lock scene.
  A repeated unchanged normal or locked scene produces no GPU output damage.

Clippy correctness and suspicious-use checks pass:

```sh
cargo clippy --locked --all-targets -- -D clippy::correctness -D clippy::suspicious
```

Clippy still reports style suggestions, such as collapsing nested conditionals;
these checks do not claim that every advisory style lint is resolved.

This GPU test uses only the render node. It does not modeset a display, replace the
active TTY, or start a desktop session. Real monitor behavior has not been tested.

## Real native applications

Firefox and Alacritty ran together against the headless backend for 30 seconds,
with separate runtime/config/cache directories and a fresh Firefox profile in
offline mode. Both clients remained mapped until capture. The test saved PPM/PNG,
logs and a machine-readable result, then stopped only its own process groups.

The corrected debug-build run in `/tmp/lingxi-smoke-liv1gx33` reported 1,816 loop
iterations and 66 damaged frames, with sampled compositor RSS around 124 MiB.
The static Firefox page and terminal text were inspected in the screenshot.
These numbers describe this short, mostly idle test; they are not a desktop
performance benchmark or a result for physical monitors.

Final release validation for source commit `8250c43` also passed. The 30-second
run in `/tmp/lingxi-smoke-p5h84epq` kept both clients mapped, produced 1,839 loop
iterations and 70 damaged frames, and sampled compositor RSS at 115,352 KiB
(about 113 MiB). Its screenshot was inspected after export to PNG. Version/help,
example-config checking, invalid-duration and missing-config exit paths passed.

Release binary: `target/release/lingxi`, 9,128,112 bytes.
SHA-256: `93baa5f7f4d00e99eafc9e39c706b44553fe5df096d890fdc7601c8c8ba45aea`.

## Trial commands

From the isolated checkout:

```sh
cargo test --locked
cargo test --locked n100_offscreen_gpu -- --ignored --nocapture
cargo build --locked --release
./target/release/lingxi --check-config --config lingxi.example.toml
python3 scripts/headless-smoke.py --seconds 30
```

The smoke script needs the already installed `firefox` and `alacritty`. It creates
its own artifact directory and prints its location. To choose a new directory:

```sh
python3 scripts/headless-smoke.py --artifact-dir /tmp/lingxi-my-trial --seconds 30
```

For a bare compositor capture, without launching applications:

```sh
./target/release/lingxi --headless --config test-config.toml --exit-after 10 --snapshot /tmp/lingxi.ppm
```

In an **existing graphical desktop**, run the nested backend first:

```sh
./target/release/lingxi --winit --config test-config.toml --no-autostart
```

To assess animation feel, use `lingxi.example.toml` instead. The test configuration
disables animation intentionally so geometry and pixel tests are deterministic.
The compositor logs its socket name. Start trial applications with that exact
`WAYLAND_DISPLAY`; shortcuts and autostart already pass its own socket to children.

Only for a later physical N100 trial, from an available local TTY:

```sh
./target/release/lingxi --drm --config test-config.toml --no-autostart
```

For that previous release, exit with Super + Shift + Q. Establish TTY/SSH recovery before testing input,
VT transitions, reconnects or locking. No display-manager session entry is installed.

## Historical remaining acceptance work (2026-11-28)

- Physical DRM output and input; real VT pause/resume (code added, not exercised);
  GPU failure/retry, disconnect/reconnect and suspend/resume.
- Multi-monitor geometry, scale/HiDPI, connector allocation and hotplug.
- Window-size animation is not yet rendered as interpolation of client content.
  Close-animation settings remain reserved because closing snapshots are absent.
- Native lock presentation/output coverage and authorized input methods;
  XWayland, screencopy/portals, IPC and config reload.
- Browser/terminal/clipboard/menu interactions and several hours of continuous use.

The first milestone supplies a tested development baseline, not niri-level desktop
completeness. Laptop deployment is deferred and requires the user's explicit final
confirmation plus an Ubuntu 24.04-compatible build.

See [ARCHITECTURE.md](../design/architecture.md) for the current model. Configuration parsing
now rejects unknown fields and invalid bindings rather than silently ignoring
them. Remove obsolete `layout.default_layout` and `layout.master_ratio` keys from
old configurations; the updated example is validated by tests. An invalid existing
default configuration now exits with an error instead of silently replacing the
user's key bindings with defaults.

## Reproducibility

Source hashes were compared across hosts. Their clocks differ, so source transfers
use N100's extraction time (`tar -m`) to avoid Cargo treating updated files as older
than previous build artifacts. The original review snapshot is unchanged.
The final integrity check matched all 16 original Rust source files against the
initial snapshot; the original checkout still points to `39b01e2`.
