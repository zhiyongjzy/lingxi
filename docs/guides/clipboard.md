# 剪贴板

当前版本核对：2026-12-15 main `c46c9e5`。最后一项内容保留、后台工具授权与锁屏隔离已实现；最近清理版本的剪贴板回归通过。
完整功能和验收范围见 [实现状态](../development/status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

灵犀提供标准 Wayland 剪贴板和中键粘贴（primary selection）。普通应用的复制、
粘贴需要窗口焦点，无需额外授权；文字和图片均可传递。

## 普通使用

```sh
printf '你好，灵犀' | wl-copy
wl-paste
wl-paste --list-types
wl-paste --type image/png > /tmp/clipboard.png
wl-copy --clear
```

Alacritty 通常使用 Ctrl+Shift+C / Ctrl+Shift+V。截图的复制入口保持不变。

## 内容保留

复制时，灵犀异步读取来源声明的 MIME 格式；全部读取成功后，由灵犀接管并提供
同一项内容。因此来源应用退出后仍可粘贴。文字、HTML、PNG 或其他 MIME 字节
按原格式提供，不做转换，也不只保留纯文本。

缓存仅保留最后一项，位于内存中；不记录历史，不写入磁盘。显式清空或下一次
复制会释放旧缓存。`wl-copy` 默认启动后台进程保存内容，命令返回本身不代表
来源退出。

限制：最多 16 种不同 MIME 格式，每个名称最多 256 字节，一项所有格式合计
最多 64 MiB，读取总超时 5 秒。旧任务在新复制或清空后取消；待处理任务只保留
最新一个。缓存及仍在传递的内容共用 128 MiB 的数据预算。

来源尚未提供完整内容便退出、超出限制或超时，灵犀不会用不完整的缓存替换
来源；此时仍可在来源存活时正常粘贴，但不能保证退出后保留。某些格式仅在
特定条件下由应用提供，也可能使整项缓存失败。

## 后台工具授权

灵犀同时提供 `ext_data_control_manager_v1` 和 `zwlr_data_control_manager_v1`
（版本 2），支持剪贴板及 primary selection。两者共用普通应用的选择内容。
这是额外的后台访问权限：不需要窗口焦点，能够读取复制内容和设置选择。

默认授权列表为空。要让 `wl-copy` / `wl-paste` 使用后台接口，在实际加载的
配置文件中添加已安装程序的绝对路径：

```toml
[clipboard]
trusted_executables = ["/usr/bin/wl-copy", "/usr/bin/wl-paste"]
```

N100 的 [正式配置 lingxi.toml](../../lingxi.toml) 已填写这两个路径，可直接指定
`--config lingxi.toml` 使用。

每个路径必须是已存在的可执行文件。授权使用内核提供的连接凭据、同用户 UID
和可执行文件的设备号/inode；不依赖进程名称、窗口标题或 app_id。其他剪贴板
工具可按同样方式添加自己的可执行文件。

授权修改需要重启灵犀；配置热重载会明确拒绝该修改。更新已授权程序后可能
需要重启以刷新文件身份。

```sh
# 输出每次复制的文字；在独立终端测试，以 Ctrl+C 结束。
wl-paste --type text --watch cat
```

缓存接管会再次发布选择，所以后台监听可能收到同一内容的两次通知；历史管理
工具应按内容去重。这不会使普通粘贴重复插入内容。

锁屏时停止未完成的缓存读取和传递，并断开已有的授权后台工具连接；锁屏期间
新连接不获得后台访问权限。已缓存的一项仍保留，解锁后可正常粘贴。后台监听
工具需要在解锁后重新启动/连接。

## 状态与验证

```sh
lingxi msg state
```

返回的 `clipboard` 包含 `cached`、`mime_types` 和 `bytes`，不包含复制内容。
普通来源在缓存读取期间，`cached` 为 false；接管成功后为 true。

1. 在应用中复制文字，等缓存完成，完全退出来源应用，再在另一个应用粘贴。
2. 连续复制两段内容，确认只粘贴出最后一段。
3. 截图后复制，关闭编辑器，确认仍可粘贴 PNG。
4. 执行 `wl-copy --clear`，确认旧内容不再可粘贴。
5. 配置后台工具授权并重启，验证没有窗口焦点时也可复制和监听。

实现位于 `compositor::clipboard` 与 `clipboard_io`，独立于截图工作线程；
截图仅调用同一套内容发布服务。Smithay 使用未修改的 crates.io 0.7，未新增
补丁、fork 或独立剪贴板守护进程。

已有 GPU render node 和 wl-clipboard 的开发机可运行独立验证，不访问正在使用
的桌面剪贴板，也不接管物理显示器或 TTY：

```sh
python3 scripts/clipboard-smoke.py --binary target/debug/lingxi \
  --artifact-dir /tmp/lingxi-clipboard-smoke-new
```

测试目录必须尚不存在；结果及私有测试截图保存在该目录中。
