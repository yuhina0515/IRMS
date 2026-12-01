---
tags: [coding-log, android, native]
date: 2026-12-01
summary: "Native Android milestone 1: Slint + IRMS_Core debug APK on the emulator, lifecycle safety fixes; no physical phone test"
---

# Native Android milestone 1

Android was restarted on 2026-12-01 on the Slint + IRMS_Core stack (owner's choice).
Detail: `doc/plans/2026-12-01-native-android-milestone1.md`. Draft PR #42, branch `feat/native-android`.

## Done
- Debug APK (arm64-v8a, x86_64) via `IRMS_App_Native/android/build-apk.ps1`; phone portrait layout.
- Shared code moved from `main.rs` to `lib.rs`; `main.rs` is a thin desktop wrapper.
- Safety: activity stop ends and saves a session, cancels connect/wizard/measurement, sends alarm OFF
  before LED OFF and releases any live link, idle ones included (bounded 3 s). No auto-reconnect
  between stop and resume; the wearer reconnects by hand.

## Verification (reported by the engineering worker)
- fmt and clippy clean; Core 236 passed (6 ignored), Native 96 passed (1 ignored).
- Desktop release build has version resource, icon, GUI subsystem; installer builds (not installed).
- Emulator API 34 with simulated data.
- Independent QA ran tests, release build, APK build and emulator checks on 1cc167d (no bugs found);
  CI passed on 1cc167d. The four fixes that followed were not re-checked by QA.

## Not verified
Real BLE (connect, OFF, disconnect), arm64 runtime, Android 8-11 and 13, desktop window,
`test-installer.ps1`, save-pending hint, range-measurement cancel, HOME during wizard capture.
(The stop-before-connect-task race listed here earlier is fixed, see below.)

## Disabled on Android
Self-update, firmware install, live share, voice, Tauri import, landscape.

## Open decisions
Final application id and release signing; Slint licence for mobile; foreground service.

## Follow-up: connect race, CSV export, bench checklist (uncommitted)
- Connect attempts (manual and auto-reconnect) are reserved when requested, so a later stop or
  cancel retires them (`ble_reserve_connect` in `IRMS_Core`).
- CSV export through `ACTION_CREATE_DOCUMENT`, one at a time; refused while a session, connection or
  measurement is under way. An idle link still drops when the picker opens (stop notice says so).
- Phone bench checklist: `doc/plans/2026-12-01-native-android-phone-bench-checklist.md`.
- Independent QA ran on the export/race change and found: double-tap stacked two pickers on one
  pending file (reproduced, 0-byte file); the pending file could be truncated during the copy; the
  checklist's LED checks would pass without the stop (rep completion turns the LED off), and `$adb`
  was undefined in its second window; `save_csv_path` unused on Android. All fixed; QA has not
  re-checked the fixes.
- Verification (engineering worker): fmt, clippy clean; Core 237 passed (6 ignored), Native 99
  passed (1 ignored); desktop build and `build-apk.ps1` succeeded. Emulator: double tap opens one
  picker and saves a full file; HOME then relaunch reports cancel and a new export opens. Export of a
  simulator session was byte-identical to the desktop export (before the guard change).
- Not verified: physical phone, real BLE, cloud document providers.
