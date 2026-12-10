---
tags: [irms, native, release, log]
summary: Prepared native v1.3.0-beta.20 (lib/launcher split, BLE connect cancel fix); installer built, signed for the updater, tested 13/13; not published
date: 2026-12-02
---

# Native beta.20 prepared

Contents: [[log_20261201_native_beta19_prepare]].

- Branch `release/native-v1.3.0-beta.20` (HEAD `89c9318`, version bump and release notes). Nothing committed
  by this step, nothing pushed, uploaded or published.
- Checks: `cargo fmt --check` (core, native) clean; clippy `--all-targets -D warnings` (core, native) clean;
  core 237 passed, 6 ignored; native 99 passed, 1 ignored; `cargo check --locked` for
  `IRMS_App_Tauri/src-tauri` clean.
- `build-installer.ps1`: `IRMS_1.3.0-beta.20_x64-setup.exe`, 7,110,598 bytes, SHA-256
  `3d2319867e72c0c26ff586a87eea8d3e6b309ffac779ed362d5a5ccf2d5f0d1d`. The script wrote the `.sha256`
  asset. Output folder: `IRMS_App_Native\target\installer\`.
- Signed with `cargo tauri signer sign` (updater key and password file from `IRMS_secrets`, password only
  in an env var, node's folder prepended to PATH). The `.sig` trusted comment names the beta.20 file, the
  same shape as beta.19's. Hand-built `latest.json` (version, notes, pub_date, `windows-x86_64`
  signature and URL) sits beside the installer. The signature was not re-verified against the public key here.
- `test-installer.ps1` (released beta.19, hash equal to the local beta.19 build, to this build): 13/13.
- Desktop: beta.18 was installed (not running). Data (11 files, 46,380 bytes) and the installed app copied to
  `IRMS_firmware_backup\2026-12-02-beta20\` with a hash manifest, the released beta.18 and beta.19
  installers kept there. Data moved aside and beta.18 uninstalled for the test, then the same released
  beta.18 reinstalled and the data restored: data and app files hash-equal to the backup. Not relaunched.
- Note: `build-installer.ps1` fails at `Get-AuthenticodeSignature` when started from the Bash tool
  (the Security module does not load); run it from PowerShell (`-SkipBuild` after a cargo build).

Not checked: a real window, a device, a wearer. The Android release is a separate pre-release and is not
part of this installer.
