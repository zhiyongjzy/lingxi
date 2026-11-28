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

## Deployment boundary

No deployment, login-session registration, package installation or desktop changes
on the company laptop. Only consider that after N100 testing and the user's explicit,
careful final confirmation. Ubuntu 24.04 needs a compatible build, not an Arch binary.
