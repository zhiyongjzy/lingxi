# Lingxi stabilization on N100

This project remains an independent Smithay compositor. No niri implementation is copied.

Development branch: `codex/stabilize-n100-20261128`. The original N100 checkout and
its uncommitted changes remain intact; builds use a separate checkout.

## First milestone

- Bound layout geometry; correct animation sampling and honor animation settings.
- Make map/unmap, workspace ownership, focus and visible stacking consistent.
- Isolate lock input, remove password logging, and authenticate off the event thread.
  Do not advertise incomplete external session-lock or unrestricted input injection.
- Fix shutdown, nested child environment, resize and render retries.
- Add regression tests using actual Wayland clients, then an isolated N100 rendering
  test that does not replace the user's TTY or desktop session.

## Later milestones

Actual DRM/TTY operation, pause/resume, output hotplug and multi-monitor scaling;
complete external session-lock with presentation confirmation; XWayland; input
method authorization; screencopy/portal integration; suspend and reconnect recovery;
long-running daily application tests. Position animations and client resize behavior
must be evaluated separately; unit tests do not demonstrate smooth visuals.

## Second milestone (2026-11-30)

Implemented: immutable WindowId leaves; registry-owned lifetime/ownership state;
workspace-owned floating geometry; model invariant checks and lifecycle stress;
strict/cached configuration bindings; native activation; layer exclusive-zone
layout; stable decoration damage; shared nested/headless runtime data; headless
GPU CLI and repeatable native Firefox/Alacritty capture. See N100-TESTING.md.

The following milestone is physical N100 interaction and recovery acceptance,
followed by the remaining desktop features above. No laptop deployment is performed.

## Deployment boundary

No deployment, login-session registration, package installation or desktop changes
on the company laptop. Only consider that after N100 testing and the user's explicit,
careful final confirmation. Ubuntu 24.04 needs a compatible build, not an Arch binary.

The 2026-11-30 shortcut revision is documented in KEYBINDINGS.md and N100-TESTING.md.
It adds per-node split ratios, spatial navigation/movement, MRU switching, configurable
mouse actions, repeat/release tracking, visible resize/help/quit UI and confirmed quitting.
Internal locking is disabled by default pending physical acceptance.

The native input method revision adds explicit executable authorization shared by all
backends, text-input focus cleanup, inactive IM grab release, modal/lock virtual-key
isolation and candidate placement/frame callbacks. It keeps Feibai independent and
requires no Feibai source changes; see INPUT-METHOD.md.
