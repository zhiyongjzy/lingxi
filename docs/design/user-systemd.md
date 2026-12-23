# 用户 systemd 的 D-Bus 会话控制

用户 systemd 管理正式的 `lingxi.service`，PAM worker 管理登录会话。两者位于不同进程树和 cgroup，启动桥负责把用户服务的生命周期反馈给登录管理器。

## 职责

- [systemd.rs](../../src/session/systemd.rs)：持久 D-Bus 连接、类型化状态与环境、服务任务和状态订阅、超时。系统总线连接仅用于只读诊断。
- [login.rs](../../src/session/login.rs)：启动锁、私有 PAM 会话上下文、用户服务归属、就绪确认、等待退出和有界重连。
- [owner.rs](../../src/session/owner.rs)：本次登录的临时服务 drop-in，只移除匹配的归属标记。
- [signal.rs](../../src/session/signal.rs)：信号处理器写 eventfd，唤醒异步等待；运行期没有固定间隔轮询。
- [report](../../src/session/report.rs)：只读检查用户服务、系统登录、logind 身份、通知与捕获能力。

```mermaid
flowchart TD
    Login[系统登录管理器] --> PAM[PAM worker]
    PAM --> Bridge[普通权限的 lingxi session start]
    Bridge -->|D-Bus 管理请求| User[用户 systemd]
    User --> Desktop[lingxi.service / 合成器]
    User -->|任务与状态事件| Bridge
    Bridge -->|就绪和退出信息| PAM
```

启动桥直接调用 `org.freedesktop.systemd1`；代码不再启动 `systemctl`、`busctl` 或 `dbus-update-activation-environment` 作为会话控制客户端。管理员仍可使用这些标准命令查看或控制服务。

## 启动、运行和退出

1. 先用 `LoadUnit` 加载磁盘上的服务定义，建立监听并用 `RefUnit` 保留单元，再检查 `LoadState` 和现有图形会话。`GetUnit` 只查询已经加载的单元；冷启动或退出后被回收的单元不能因此判为未安装。
2. 获取启动锁、登记本次登录 owner 并重载服务配置；沿用预检查时建立的 `JobRemoved` 和 `PropertiesChanged` 订阅，再调用 `StartUnit`。任务信号可能早于方法回复，因此必须按返回的任务对象关联结果。
3. 服务使用 `Type=notify`。启动任务成功且状态为 `active` 后，发送本次 `InvocationID` 给 PAM worker，确认桌面就绪。
4. 启动桥继续等待服务最终进入 `inactive` 或 `failed`。正常退出和崩溃依据服务结果区分；启动完成不会提前关闭 PAM 会话。
5. 退出时只清理匹配 owner/InvocationID 的服务及临时标记，随后由 PAM worker 关闭本次登录会话。

从安装预检查到运行期结束，使用同一观察器的 `RefUnit` 保持单元可读，避免验证后或快速退出后被 systemd 回收而丢失状态；观察结束释放引用，连接断开也会自动释放。加载和观察单元不会启动桌面，仍须先完成 PAM 认证与设备交接。

每次属性调用和连接建立有 3 秒上限；桌面启动最多等待 70 秒；停止任务最多等待 25 秒。状态读取失败与监听中断共用恢复路径，最多用 10 秒重新连接、订阅并读取状态，不重复发起启动请求。取消由信号 FD 唤醒。

## 归属与环境

三个身份分工如下：

| 身份 | 用途 |
| --- | --- |
| logind session ID | PAM 创建的真实登录会话、用户、seat 和 VT |
| `LINGXI_LOGIN_OWNER` | 本次登录管理器启动用户服务的归属标记 |
| systemd `InvocationID` | 用户服务每次启动的独立实例身份 |

读取 Unit 和 Service 属性后再次核对实例身份，避免快速重启时混合不同实例的数据。旧登录的清理不会停止一个已被替换的活动实例。

用户服务管理器和 D-Bus 激活环境分别更新。退出时先核对 `LINGXI_SESSION_ID` 与 `XDG_CURRENT_DESKTOP`，仅清理本次导出的显示、IPC 和桌面环境；PAM 登录身份和其他用户环境保留。

`ExecStopPost` 在清理环境后显式请求停止 `graphical-session.target`。这里仅排入停止任务，不等待它完成，避免与正在退出的 `lingxi.service` 形成相互等待。

## 诊断与验证

`lingxi session check` 只读检查完整链路，不自动激活 Portal、通知或登录服务。JSON 同时保留屏幕共享字段并增加系统登录、用户桌面和 logind 会话信息。

私有总线测试覆盖冷启动、退出后单元回收、缺少服务定义、快速任务、失败、超时、环境值、取消、正常退出、崩溃、实例替换和重连；命令行集成测试禁止使用外部服务客户端。真实系统服务和物理设备的恢复仍单独验收。

具体命令见 [开发与验收](../development/testing.md)，实机部署见 [系统登录](../guides/login.md)。接口依据为 [systemd D-Bus API](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.systemd1.html)。
