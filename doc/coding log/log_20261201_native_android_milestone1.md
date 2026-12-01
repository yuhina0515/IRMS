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
A stop that lands before the connect task starts could still let that connection proceed.

## Disabled on Android
Self-update, CSV export, firmware install, live share, voice, Tauri import, landscape.

## Open decisions
Final application id and release signing; Slint licence for mobile; foreground service;
CSV export by 12-10.
