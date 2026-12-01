---
tags: [android, native, slint, ble]
date: 2026-12-01
summary: Native Android milestone 1 - state, verification evidence, gaps and open decisions
---

# Native Android, milestone 1

Branch `feat/native-android` (from `a45f8fd`), uncommitted. Build: `IRMS_App_Native/android/build-apk.ps1`.

## Verified on the emulator (AVD irms_api34, API 34, x86_64, 1080x2400)

Screenshots: `IRMS_App_Native/android/build/screenshots/` (git-ignored; removed by a Gradle clean).

| Check | Result | Screenshot |
| --- | --- | --- |
| First launch, schema migrations 1-10, UI shown | pass | 01, 02 |
| Database, preferences, error log, content packs under app-private `files/` | pass (`run-as`) | - |
| Signed module index fetched over HTTPS (bundled webpki roots) | pass | 44, 54 |
| Permission denied, then connect: notice and re-prompt | pass after fix | 03, 04 |
| Permission granted: BLE scan registers, runs, stops, reports "not found" | pass | 05, 06 |
| Bluetooth off: notice | pass | 07 |
| Session blocked until calibrated | pass | 12 |
| Wizard (simulator): zero, two movements, review, apply | pass | 20-24 |
| Session start and end, history, review, system back | pass | 25-29 |
| Back at the top level keeps the process alive | pass | - |
| Editor, soft keyboard, back closes keyboard then editor | pass | 31-35 |
| Settings pages, tools, about, night mode, 3D view | pass | 4x, 5x |
| Task removed during a session: session saved, clean exit | pass | 70, 71 |
| 360x640 dp | usable, pose area collapses to a strip | 60-62 |

Screenshots 01-29 were taken before the status-bar strip and the layout fixes below.

## Defects found in the earlier work and fixed

1. Connect without the Bluetooth permission aborted the process (`SecurityException` inside
   btleplug's JNI call). `platform::bluetooth_ready` now checks permission and adapter first.
2. Process exit crashed in the emulator's EGL destructors (`std::process::exit`); now `_exit`.
3. White status bar icons on a light background: dark strip behind the status bar.
4. Editor fields stretched far from their labels.
5. `wrap` plus `elide` drew only the last line on Android (delete confirmation, review summary,
   tips). The phone has its own full-screen confirmation.
6. `IRMS_Core` and Tauri `Cargo.lock` lacked the new `webpki-root-certs` edge (`--locked` failed).
7. Range tool lacked the "peak this time" chip.

## Desktop checks

- `IRMS_Core`: fmt, `cargo test --locked` 236 passed / 6 ignored, clippy `-D warnings` clean.
- `IRMS_App_Native`: fmt, `cargo test --locked` 94 passed / 1 ignored, clippy `-D warnings` clean,
  `cargo build --locked` succeeded.
- `IRMS_App_Tauri/src-tauri`: `cargo check --locked` succeeded. Frontend `npm run ci` not run.
- The desktop window was not launched; desktop `.slint` files are unchanged.

## Not verified

- Anything needing a radio and a device: finding, connecting, the MTU request patch,
  notifications, calibration on real data, wearing check, auto-reconnect.
- arm64-v8a runtime (built and packaged only). API 26-30 location-permission path.
- Independent review of the diff.

## Not available on Android

Program self-update, CSV export (no file picker), firmware installation, live share, voice cues,
Tauri data import, landscape.

## Known gaps

- No foreground service: a session in the background may be throttled or killed. If Android
  destroys the activity, the program saves the session and exits.
- Some error texts still say "computer" / "Windows Bluetooth settings" (e.g. E-BT02).
- One unexplained activity teardown seconds after the first launch on a freshly booted emulator
  (it hit the old exit crash); not reproduced afterwards.
- Native libraries are 4 KB aligned; 16 KB page-size devices need `-z max-page-size=16384`.
- Desktop cargo commands now warn that `src/main.rs` is in two targets (bin and Android example).
- Other btleplug Java exceptions on a real phone could still abort a debug build.

## Decisions for the owner

- Final application id, release signing, distribution.
- Whether the Slint licence in use covers the mobile build as intended (README says "desktop").
- Whether a background session (foreground service) and CSV export are required by 2026-12-10.
- Physical-phone installation and the first test with the device.
