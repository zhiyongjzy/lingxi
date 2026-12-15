# Dialog relationships and menu input

当前版本核对：2026-12-15 main `c46c9e5`。xdg-foreign-v2 与菜单焦点修复已合入 main；历史候选目录不再是日常启动入口。
完整功能和验收范围见 [实现状态](docs/implementation-status.md)；本页标明旧日期的测试数量、hash 与 worktree 路径为历史记录。

The compositor owns placement, visibility, stacking and input routing. Clients
own menu actions; the desktop portal owns cross-process file chooser windows.

## Cross-process dialogs

Publish xdg-foreign-v2 exporter/importer using Smithay's protocol bindings. A client explicitly shares an
opaque exported toplevel handle with the portal; the importer attaches its own
toplevel to that parent. Both ordinary xdg-shell parenting and foreign parenting
enter the same `parent_changed` / `WindowPolicy` path. Never infer a parent from
application names, focus or creation timing.

Before first mapping, inherit the parent's workspace/output and center the
dialog there. On a newly attached parent after mapping, apply the same automatic
placement unless the user has explicitly placed the child. Use existing window
transfer operations to preserve layout/focus invariants; retain dialog geometry
when detaching. Rendering and hit testing continue to use the same ordered
`presented_windows`, with descendants above ancestors and show-desktop filtering. This relationship does not
authorize focus stealing or impose modality on the client.

Smithay 0.7's dispatcher deadlocks for a self-parent request: it enters child
`with_states` and calls `is_valid_parent`, which first reads the parent's role.
If parent equals child, that reacquires the same surface lock. The isolated
self-parent test reproduced this deadlock. It also stores only one requested
child per exported handle, although the protocol allows multiple imports.

`compositor::foreign` therefore owns only protocol handles and relationships.
It uses the SDK's shell validation helpers *before* entering surface locks;
placement still goes through `WindowPolicy`. Handles contain 128 bits from the
OS random source. Exported/imported objects and toplevel/surface destruction
revoke every associated relationship, with destroyed events for importers.
Detaching an old handle cannot clear a child that has been reparented elsewhere.
No toolkit, browser or hardware is identified by name in production logic.
Protocol tests must cover separate connections, early and late attachment,
revocation, invalid handles, explicit placement, hidden parents and outputs.

## Menu investigation

A protocol fixture verifies popup coordinates with window/popup geometry insets
and both mouse button edges, but cannot verify an application's menu action.
Use an isolated Firefox profile/socket and production input adapters to open the
menu, click Settings and inspect the resulting browser page. Frame callbacks and
offscreen capture are supplied by the test harness. The fixture owns and cleans
up its process group and never connects to the user's browser or session bus.
Only change popup/focus behavior after a failing application or protocol case
identifies the cause.

The application trial reproduced Settings clicks failing in a floating Firefox
161 window. Client protocol logs show root keyboard leave / popup keyboard enter
immediately preceding button press; Firefox then destroys the popup and the
release arrives on the root. Ordinary click focus now resolves to the owning
root, while the pointer continues to target the exact hit surface/coordinates.
An explicit PopupKeyboardGrab still chooses keyboard focus. The protocol
regression fails before this change; after it, the real Firefox trial opens
`Settings — Mozilla Firefox`.

## Historical validation (2026-12-04) and current manual check

The user confirmed the floating Ctrl+O chooser and Firefox menu actions work on
N100 and requested committing the complete candidate to main. This includes the
earlier pointer-subsurface fix and native session environment export. Physical
dual-display acceptance remains deferred.

N100 verification: all 150 cases pass (135 main/protocol/application/GPU/IME and
15 algorithms), including environment tests. Fmt and all-target Clippy
correctness/suspicious checks pass; advisory style warnings remain. Logs are in
`/home/jzy/code/lingxi-dialog-menu-validation-20261204`. The real browser test
checks Settings; cross-client protocol cases and the user's real portal trial
confirm Ctrl+O dialog stacking.

Optimized release/configuration checks pass. Release SHA-256:
`07348618e22f5f1bf610bbff4559dc88b923d622136e9319332fb2c2a22e7061`.
During automated validation, the live ac1 process, its preserved copy, the main
binary and Feibai binary were checked by hash and left unchanged.

Based on main `861db2b`, branch `codex/dialog-menu-20261204`. Includes the earlier
pointer-subsurface fix and explicit `--drm --session` environment export. No
commit/main integration or desktop restart was performed during that validation;
the accepted implementation was later integrated and pushed to main.

After saving work and ending the current session (Super+Shift+E, release all
modifiers, Enter), start from a local N100 TTY:

```sh
cd /home/jzy/code/lingxi
./target/release/lingxi --drm --session --config lingxi.toml
```

Start Firefox anew so GTK can discover the foreign globals. In both floating
and tiled mode, Ctrl+O should show a chooser above its browser parent. Clicking
the browser should not place it over the attached chooser. Cancel the chooser,
then test the hamburger Settings/Downloads entries, right-click submenus and
Esc; confirm ordinary titlebar dragging/edge resizing and Chinese input.
Physical dual-display acceptance remains deferred until a second monitor is
available; protocol tests use independent virtual outputs.

The following is a historical rollback example, using its matching old configuration:

```sh
/home/jzy/code/lingxi-pointer-session-validation-20261204/baseline-ac1/lingxi \
  --drm --session \
  --config /home/jzy/code/lingxi-pointer-session-20261204/lingxi.feibai-n100.toml \
  --no-autostart
```

Its SHA-256 is `ac1e63ed25b02210ecd945c193a9b911fe8c5ea8c5c614892795b5c225c3bfc2`.
Full baseline source (including untracked files) is archived locally as
`/mnt/data/code/misc/lingxi-pointer-session-baseline-ac1.tar.gz`.
“Candidate” means a separately testable source/binary based on main; it does not
modify the operating system. Rollback selects the preserved binary rather than
resetting repository history or discarding source.
