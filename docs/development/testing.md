# 开发与验收

在已有编译环境的仓库根目录运行。N100 的主仓库为 `/home/jzy/code/lingxi`；本机开发副本用于编辑，提交在 N100 主仓库完成。图片不提交 Git。

## 基本检查

```sh
cargo fmt --all -- --check
git diff --check
python3 scripts/check-docs.py
cargo test --offline --locked --workspace -j 2 -- --test-threads=2
cargo build --offline --locked --workspace --release -j 2
```

`--offline` 使用已有缓存；新开发环境先按 [安装指南](../guides/install.md) 准备依赖。默认忽略的 GPU、浏览器和物理环境用例须显式运行，不能计入默认通过数量。

## 会话控制

```sh
cargo test --offline --locked --bin lingxi session::systemd::tests -- --test-threads=2
cargo test --offline --locked --test session -- --test-threads=2
cargo test --offline --locked --test install -- --test-threads=2
```

这些用例使用真实的私有 D-Bus 总线和测试 systemd 服务，地址显式传给测试程序。所有状态、任务、环境和文件都属于夹具；不会重启当前登录管理器或桌面。命令行夹具拒绝外部 `systemctl` 等客户端，以验证产品实际走 D-Bus。

重点覆盖：冷启动时服务定义尚未加载、退出后单元被回收、真正缺少定义、启动信号早于方法回复、延迟 READY、启动失败、取消、正常退出、崩溃、实例替换、再次登录、连接恢复和安装回滚。

可选的真实用户 systemd 检查使用私有单元名：

```sh
cargo test --offline --locked --bin lingxi \
  session::systemd::tests::real_user_manager_keeps_a_private_unit_observable_through_exit \
  -- --ignored --exact --nocapture
python3 scripts/session-smoke.py --artifact-dir /tmp/lingxi-session-smoke-UNIQUE
```

前一项先确认磁盘上的私有服务文件还没有被加载，再通过真实 `LoadUnit` 加载并观察任务、实例归属和快速退出后的终态，结束时删除自己的临时单元；同时确认当前桌面实例和用户环境保持原值。
脚本使用测试进程和独立图形 target，验证真实 systemd 的就绪与退出规则。`--binary PATH` 额外调用私有 D-Bus 的命令行回归，不通过 PATH 假客户端映射实际桌面单元。

## 运行中的只读检查

```sh
lingxi session check
lingxi session check --json
systemctl status lingxi-login.service
systemctl --user status lingxi.service
loginctl list-sessions
journalctl -u lingxi-login.service -b
journalctl --user -u lingxi.service -b
```

检查结果区分系统登录管理器、当前 PAM/logind 身份、用户桌面、通知和共享能力。`Ready` 证明接口与归属就绪，实际会议对端的视频流仍需真实应用测试。

## 实机边界

N100 已完成系统登录安装、正确密码和冷启动验收。普通桌面 TTY 切换、USB 音频与基础共享也有用户反馈。

新版本安装后分别验收：注销/重登、登录界面和锁屏中的 TTY 切换、显示器拔插、多屏不同缩放、挂起恢复以及共享开始/取消/停止/再次共享。保存工作后再执行会结束会话的场景；公司笔记本部署须用户最终明确确认。

当前结论见 [实现状态](status.md)，具体日期和历史产物见 [验证历史](validation-history.md)。
