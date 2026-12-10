---
tags: [irms, native, android, release, log]
date: 2026-12-02
summary: "Published native v1.3.0-beta.20 (Windows) and android-v1.3.0-beta.20; Android never run on a physical phone"
---

# beta.20 release (Windows and Android)

Preparation: [[log_20261202_native_beta20_prepare]], [[log_20261202_android_beta20_prepare]].

- PR #42, #43, #44 merged into main (064d40f).
- Windows `v1.3.0-beta.20` pre-release (tag target a9a408a). Downloaded installer hash matched
  3d2319867e72c0c26ff586a87eea8d3e6b309ffac779ed362d5a5ccf2d5f0d1d. Updater signature verified
  against the built-in public key. `beta-latest` latest.json updated to beta.20.
- Android `android-v1.3.0-beta.20` pre-release (tag target 064d40f), separate from the updater channel.
  Downloaded APK hash matched 34b78f8f050118aabdf5d88da47ca48ee86c716e8eaa681a28fb922095f6d93f.

Not verified: any machine upgrading to beta.20; real window or device on Windows; physical phone,
arm64 or real Bluetooth on Android.

Next: phone bench test, sensor not worn: `doc/plans/2026-12-01-native-android-phone-bench-checklist.md`.
Open: Slint licence on mobile, foreground service, 16 KB page size, PR #41.
