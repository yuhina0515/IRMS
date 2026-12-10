---
tags:
  - irms
  - native
  - bugfix
date: 2026-12-01
summary: Native window parts that were off screen stayed white after moving into view; repaint the whole window on position change.
---

# Native: white area after a window clipped by the screen edge

- Symptom (user report): a window created partly off screen shows the clipped part white until resized.
- Cause: the software renderer presents only changed regions (`BitBlt` of damage rects). Pixels lost
  while off screen are never presented again, because the buffer is still considered current.
- Fix: reuse the existing restore-from-minimize `repaint-nudge`; it now also fires when the window
  position changes (`IRMS_App_Native/src/main.rs`).
- Verification: scripted reproduction with `--db :memory: --simulate` (resize while clipped, move back,
  `PrintWindow` capture). beta.19 build stays white; fixed build repaints fully. `cargo test --release`
  94 passed, 1 ignored.
- Not covered: manual dragging on the user's real screen, scaling above 100%, and exposure without a
  window move (for example a display layout change that leaves the window where it is).
- Not released.
