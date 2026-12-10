# Smithay 0.7.0 session-lock patch

`vendor/smithay-0.7.0` is the released Smithay 0.7.0 crate source, used through
`[patch.crates-io]`. The original MIT license and crate metadata are retained.
Only `src/wayland/session_lock/{mod,lock,surface}.rs` are changed. This avoids
upgrading the DRM/rendering stack and the new Dispatch2 API as part of locking.

Upstream basis: [Smithay PR #2127](https://github.com/Smithay/smithay/pull/2127),
merged at `fea33c8f163a8bf820f1ce97947fbff44747e55d`:

- Record the exact successful lock resource in manager state. Invalid unlocks
  return after posting an error and never invoke the compositor's unlock handler.
- Keep output ownership per lock instance, make rejected/destroyed instances
  inert, and mark an abandoned owner defunct without unlocking.
- Expose a lock surface's owning lock resource so compositor policy can reject
  surfaces from a different in-flight instance.

The patch is adapted to the released 0.7 Dispatch API rather than copied from
upstream master. Additional protocol/lifetime corrections are local:

- Compare canonical `Output` identity instead of `wl_output` bindings, preventing
  aliases from creating two live lock surfaces for one output. Expose that
  identity to compositor policy so retired surfaces are never assigned to a
  replacement protocol output merely because the connector key matches.
- Release an output's occupancy when its lock surface is destroyed; replacing
  a destroyed surface is permitted. Related upstream report:
  [#2315](https://github.com/Smithay/smithay/issues/2315).
- Commit hooks refer to the specific role resource and stop after that role or
  lock instance is destroyed. Reused surface attributes start with fresh state.

Real-client regression tests live in `src/compositor/session_lock_tests.rs`.
They test unauthorized unlocks, output aliases, surface replacement, completion
ordering and pixel coverage; authentication is kept in external clients.
See [SESSION-LOCK.md](SESSION-LOCK.md) for policy and physical validation limits.

Keep these changes separate from unrelated framework fixes. When a suitable
Smithay release incorporates the required behavior, replace the path patch and
remove the vendored source after the same regressions pass. The original
`.cargo_vcs_info.json` describes the upstream crate, not this locally patched
tree.
