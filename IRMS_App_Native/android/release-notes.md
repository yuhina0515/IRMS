# IRMS for Android 1.3.0-beta.20 (pre-release)

> **Read this first.** This is an early test build of the native IRMS app for Android.
> - It has **never been run on a physical phone**, and **never talked to a real sensor over Bluetooth**.
>   Everything below was checked on an Android emulator with the built-in simulator only.
> - The **arm64-v8a** code (what almost every real phone runs) was **built but never executed**.
> - **Do not use it on a wearer.** It is not a medical device and its alarms and LED control are untested on hardware.
> - It is **not signed by an app store** and is not published on one. It is signed with the project's own key and installed by sideloading.

## What it is

The Rust/Slint native IRMS rehab-monitoring app (same program core as the Windows beta) packaged for Android: connect an
ESP32 IRMS sensor pair over Bluetooth LE, calibrate, run a session, review history, export a session as CSV.
Application id `com.irms.app.native`, version name `1.3.0-beta.20`, version code `1030020`, minimum Android 8.0 (API 26).
The APK contains both `arm64-v8a` and `x86_64`.

## Install (sideload)

1. Download `IRMS_Android_1.3.0-beta.20.apk` and check it against `IRMS_Android_1.3.0-beta.20.apk.sha256`
   (`certutil -hashfile <apk> SHA256` on Windows, `sha256sum` elsewhere).
2. Copy it to the phone and open it, allowing your file manager or browser to "install unknown apps", or from a computer:
   `adb install IRMS_Android_1.3.0-beta.20.apk`.
3. This is a clean install: it does not read data from the old Tauri app or from the `.dev` test build. Its id differs
   from the debug build (`com.irms.app.native.dev`), so both can be installed side by side.
4. Updates must be signed with the same key. If a later build is signed differently, Android refuses to update it, and
   uninstalling deletes the session records stored on the phone, so export what you need first.

## Checksums

- APK SHA-256: `34b78f8f050118aabdf5d88da47ca48ee86c716e8eaa681a28fb922095f6d93f`
- Signing certificate SHA-256: `a6688f0859ca46a656b2b2437ee1401f130e3cf92b4ca64b842a2bf99be050c0`
  (check with `apksigner verify --print-certs`; APK Signature Scheme v2 and v3).

## Permissions

- **Nearby devices** (`BLUETOOTH_SCAN`, `BLUETOOTH_CONNECT`): find and connect to the sensor. Not used to derive location.
- **Bluetooth, Bluetooth admin, fine location**: requested only on Android 11 and older, where scanning needs them.
  Android 11 and older also need Location services switched on.
- **Internet**: module index and content packs over HTTPS.
- No storage, camera, microphone or contact permissions. Backup is off; records stay on the phone.

## Behaviour to know

- **Leaving the app ends the session.** Pressing Home, switching apps, locking the screen or removing the task ends and
  saves the running session, switches the LED and alarm off, and disconnects the sensor. There is no foreground service yet.
- Back on the first screen is held while a session runs and otherwise keeps the app alive.
- Portrait only.
- CSV export uses the Android file picker (Settings or history, "export CSV"); it is refused while a session,
  connection or measurement is running.

## Disabled on Android

Program self-update, firmware installation, live share, voice cues, import of Tauri data, landscape orientation.

## Known limits

- The release app has no simulator switch: its test runs on the emulator (launch, scan with no device, Home and
  resume) were done on the release APK, while simulated sessions and CSV export ran on the debug build of the same code.
- No physical-phone, real-Bluetooth, real-sensor, notification-throughput (MTU 517 request) or reconnect testing.
- arm64-v8a never executed. API 26-30 permission path and Android 13 not run (emulator image was API 34 only).
- Native libraries are 4 KB page-aligned: phones that run with 16 KB pages may fail to load them.
- Exceptions raised inside the Bluetooth Java layer on a real phone could still close the app.
- Release build has no code shrinking (minification off) and uses the same Rust profile as the tested debug build.
- Slint licence coverage for the mobile build is not yet confirmed by the owner.
- Pre-release: expect changes, and report problems with the app version and Android version.
