---
tags: [irms, native, android, release, log]
date: 2026-12-02
summary: Prepared the first signed Android pre-release APK (1.3.0-beta.20, com.irms.app.native); built and emulator-checked, not published
---

# Android 1.3.0-beta.20: signed APK prepared

Worktree `android-release`, branch `release/android-v1.3.0-beta.20`. Nothing committed, pushed or published.

## Changes

- `IRMS_App_Native/android/build-apk.ps1`: new `-Release` switch (assembleRelease, minify off, id `com.irms.app.native`,
  label "IRMS", versionName from Cargo). Fails before building unless `IRMS_ANDROID_KEYSTORE` (existing file) and
  `IRMS_ANDROID_KEYSTORE_PASSWORD` are set in the process; optional `IRMS_ANDROID_KEY_ALIAS` (default `irms`).
  Output: `android/build/release/IRMS_Android_<version>.apk` plus `.apk.sha256` (git-ignored). Skia hash check unchanged.
- `app/build.gradle.kts`: release signing config reads the env variables only (v2 + v3), id/versionName/versionCode
  from `-PirmsRelease/-PirmsVersion/-PirmsVersionCode`; a Gradle guard rejects release tasks without the signing inputs.
  Debug path unchanged (`.dev` id, label "IRMS Dev", versionCode 1).
- `AndroidManifest.xml`: label via `${appLabel}` placeholder.
- versionCode = ((major*100 + minor)*100 + patch)*100 + slot; no pre-release 99, beta.N = N, rc.N = 50+N.
  1.3.0-beta.20 -> 1030020; 1.3.0 -> 1030099.
- `android/release-notes.md`: GitHub pre-release text.

## Evidence

- APK SHA-256 `34b78f8f050118aabdf5d88da47ca48ee86c716e8eaa681a28fb922095f6d93f`; certificate SHA-256
  `a6688f0859ca46a656b2b2437ee1401f130e3cf92b4ca64b842a2bf99be050c0`; `apksigner verify`: v2 and v3 true.
- `aapt2 dump badging`: id `com.irms.app.native`, versionCode 1030020, versionName 1.3.0-beta.20, minSdk 26, target 35,
  six BLE/INTERNET permissions as in the debug build, native-code arm64-v8a + x86_64, no `debuggable`, allowBackup false.
- Release build without the variables: script throws before any build. (The first release build had only v2; v3 was
  enabled and the APK rebuilt, so the first hash is obsolete.)
- Emulator irms_api34 (x86_64): release APK installs, launches, scan with no device ends in the "not found" notice
  (E-BT02), Home then relaunch returns to the same process. Debug `.dev` build installs beside it. Simulated session
  and CSV export (document picker, 1121-line file) ran on the debug build of the same sources: the release app ignores
  `irms_args` (debuggable builds only), so it has no simulator. Screenshots in `android/build/screenshots/release/`.

## Not verified

arm64 never executed; no physical phone, real Bluetooth, MTU request, Android 13/API 26-30; 16 KB page-size devices
(libraries are 4 KB aligned); Slint licence for mobile unconfirmed; Rust profile is `android-dev` (no LTO), same as the tested build.
