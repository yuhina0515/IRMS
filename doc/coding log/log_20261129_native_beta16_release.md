---
tags: [irms, native, firmware, release, log]
summary: Released native v1.3.0-beta.16 and firmware 1.0.1-beta.4; fixed the 2D side view leaving its stage (unreleased)
date: 2026-11-29
---

# Native beta.16 and firmware 1.0.1-beta.4

Owner: stomp check on the desk board looked normal, release.

- IRMS-Firmware #4 merged, tag `v1.0.1-beta.4`, CI signed and published, `beta-latest` points to it.
  The released image (sha256 `95e99313...`) is on the desk board; static capture normal.
- IRMS #32 merged; installer built and signed; `test-installer.ps1` 13/13; `v1.3.0-beta.16` published,
  `beta-latest` updated. The desktop's reinstalled beta.15 updated itself in 35 s, then connected to the board.
- Previous channel pointers and app data copy: `IRMS_firmware_backup\2026-11-29\`.

## Found after the release
The 2D side view drew outside its card when the units lie on a desk (large thigh angle; older code).
`limb_path` now shifts the figure to stay on the stage. Merged after beta.16, so it ships with the next release.
