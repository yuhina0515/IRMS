---
tags: [irms, release, updater, log]
date: 2026-11-30
summary: Tauri 1.2.0-beta.25 updated to native 1.3.0-beta.16 end to end on a real desktop
---

# Tauri to native cutover, first real run

Setup: Windows desktop with Tauri 1.2.0-beta.25. The native app was uninstalled and its data set aside first,
so the machine matched a Tauri-only user. All data and installs were backed up outside the repo.

Result:
- Tauri launched and downloaded 1.3.0-beta.16 from the beta channel; "restart now" was pressed.
- The native app opened by itself within about 15 s. Tauri was removed (files and uninstall entry).
- Native desktop and Start menu shortcuts were created.
- First-launch import: 5 of 5 prescriptions. The Tauri database file hash was unchanged.
- The pre-test native data was restored afterwards.

Not covered:
- The Tauri database held no sessions, readings, ranges, mobility records or calibration profiles,
  so importing those was not exercised on real data.
- The in-app import notice was not checked.
- Appearance was not carried over (Tauri showed dark, the native app opened light).
