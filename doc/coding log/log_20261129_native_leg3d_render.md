---
tags: [irms, native, ui, 3d, log]
summary: Native 3D pose view redrawn like the v2 Three.js view (CPU render, orbit, opt-in roll)
date: 2026-11-29
---

# Native 3D pose view, modelled on `Leg3D.tsx`

The native 3D view was one polyline in a fixed projection. The owner asked to follow the v2 technique.

- New `IRMS_App_Native/src/leg3d.rs` draws on the CPU (tapered shaded capsules, joint spheres, depth
  buffer, floor grid), so it works with the default software renderer. No new dependency, no GPU path.
- Drag orbits, wheel zooms, double click resets. Angles ease toward new samples; a sensor fault freezes
  the pose. In the target zone the whole leg turns the theme's "good" color.
- Roll is no longer drawn by default, matching the Tauri view: it reflects wearing, not anatomy
  (2026-09-25 device finding). The "顯示側向" button shows it as a wearing diagnostic. Not persisted.
- Fixed: the old projection looked up from under the floor, and a raised straight leg left the stage.

Checks: `cargo test` 73 passed, 1 ignored; clippy and fmt clean; simulator run with an isolated `--db`,
toggle and drag driven by window messages.

Not checked: real device, wheel zoom and double click, dark and other themes, high-DPI screen, release
build frame cost, Slint license or installer (unchanged).
