---
tags: [irms, native, release, log]
summary: Prepared native v1.3.0-beta.17 (interface redesign, logo A2) on feat/native-ia; installer built unsigned and tested 13/13; not pushed, not published
date: 2026-11-30
---

# Native beta.17 prepared, not published

Contents: [[log_20261129_native_ia_redesign]] plus the 2D side view fix merged after beta.16.

- Version bumped to `1.3.0-beta.17`; release notes added. The root README says prepared, not published.
- Modules page: the stale line saying a Windows OTA had never been seen to finish is corrected, based on
  [[log_20261128_bench_device_no_wearer]] (full update from Settings on a desktop against the real board).
  The "experimental" chip stays.
- `cargo test`: native 79 passed, 1 ignored; core 236 passed, 6 ignored. Clippy with warnings denied: clean.
- `build-installer.ps1`: `IRMS_1.3.0-beta.17_x64-setup.exe`, 7,060,049 bytes, SHA-256
  `bcfa732354aeaa1fa400f118c637c46ebb3ee1d49fdafa1731e03253419ecc81`. Not signed for the updater.
- `test-installer.ps1` (released beta.16 to this build): 13/13.
- Desktop: the running beta.16 was closed normally, its data copied to
  `IRMS_firmware_backup\2026-11-30-beta17\` (10 files, 45,852 bytes, hashes equal), the data folder moved
  aside during the test, then the released beta.16 reinstalled, the folder verified unchanged and the app reopened.

Not checked: a device with a wearer, 125%/150% scaling, switching the Windows theme while running.

Still stale: `IRMS_App_Native/README.md` and a comment in `src/firmware_ui.rs` say OTA is not validated on a
physical device.
