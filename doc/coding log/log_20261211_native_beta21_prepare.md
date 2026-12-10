---
tags: [irms, native, release, log]
summary: Prepared native v1.3.0-beta.21 (full-window repaint after a move, PR #41); installer built and signed for the updater; scripted repaint check passed; installer test not run; not published
date: 2026-12-11
---

# Native beta.21 prepared

Contents: [[log_20261201_native_offscreen_repaint]] (PR #41, merged as 31d6b4e). Previous: [[log_20261202_native_beta20_prepare]].

- Branch `release/native-v1.3.0-beta.21` from `origin/main` 31d6b4e. Same files bumped as beta.20
  (Cargo.toml/lock, both READMEs, packaging README, build-installer.ps1 check, installer.nsi
  `VIProductVersion 1.3.0.21`, release notes). The root README date (2026-12-11) assumes publication
  that day. The Android line is not bumped.
- Checks: `cargo fmt --check` (core, native) clean; clippy `--locked --all-targets -D warnings` (core,
  native) clean; core 237 passed, 6 ignored; native 99 passed, 1 ignored; `cargo check --locked` for
  `IRMS_App_Tauri/src-tauri` clean.
- `build-installer.ps1 -SkipBuild` after `cargo build --release --locked -j 1` (built in the worktree
  `IRMS-wt\beta21` from the same tree): `IRMS_1.3.0-beta.21_x64-setup.exe`, 7,110,418 bytes, SHA-256
  `b068fb9a8ea1c2851c084ce454ba4845ccf0cd81a555e6c8eb704c76c4287a59`; exe ProductVersion
  `1.3.0-beta.21`. Output: `IRMS-wt\beta21\IRMS_App_Native\target\installer\`.
- Signed with `cargo tauri signer sign` (key and password file from `IRMS_secrets`, password only in
  `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, removed afterwards). Trusted comment names the beta.21 file.
  Hand-built `latest.json` beside the installer, same shape as beta.20. Signature not re-verified
  against the public key here.
- Repaint check (scripted, `--simulate --db :memory:`, so no app data is read or written): window moved
  with its right part past the screen edge, resized there, moved fully back, then only the IRMS window
  captured with `PrintWindow`. Unpainted pixels in the formerly off-screen part: installed beta.20
  100%, beta.21 build 0% (full UI visible).
- `test-installer.ps1` not run: beta.20 is installed on this desktop, the script refuses in that case,
  and its relaunched app would use the real data folder. Run it on a machine without a native beta.

Not checked: hand-dragging on a real screen, scaling above 100%, a device, upgrading an installed
beta.20 through the updater. Nothing uploaded or published.
