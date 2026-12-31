# Dialog relationships and menu input

xdg-foreign-v2 与菜单焦点修复已合入 main；历史候选目录不再是日常启动入口。
当前功能与限制见 [实现状态](../development/status.md)，历次测试结果见 [验证历史](../development/validation-history.md)。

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

## Validation

Protocol and isolated application tests cover cross-process parenting, stacking, valid/invalid handles, actual popup input and focus restoration. Historical results are recorded in [validation history](../development/validation-history.md).

For manual checks, enter the desktop using [session startup](../guides/session.md). In floating and tiled modes, test a client's file chooser and menu actions, then ordinary titlebar movement, resizing and input-method behavior.
