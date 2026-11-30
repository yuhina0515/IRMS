---
tags: [irms, native, release, log]
summary: Prepared native v1.3.0-beta.18 (one appearance, error codes, local error log); installer built unsigned and tested 13/13; not published
date: 2026-12-01
---

# Native beta.18 prepared

Contents: [[log_20261130_native_calm_only_error_codes]].

- Version bumped to `1.3.0-beta.18`; release notes added. The root README already says released,
  dated 2026-12-01, because the branch (PR #38) merges right before publishing.
- `cargo test`: native 94 passed, 1 ignored; core 236 passed, 6 ignored. fmt and clippy with warnings
  denied: clean.
- `build-installer.ps1`: `IRMS_1.3.0-beta.18_x64-setup.exe`, 7,068,302 bytes, SHA-256
  `4bf9e5b661d184cbee38b64607fa195eb295df4677c3a3cf444386385a7b5b16`. Not signed for the updater.
- `test-installer.ps1` (released beta.17 to this build): 13/13.
- Desktop: beta.17 was installed and not running. Data copied to
  `IRMS_firmware_backup\2026-12-01-beta18\` (10 files, 45,875 bytes, hashes equal), moved aside for the
  test, then the released beta.17 reinstalled and the data restored (hashes equal). Not relaunched.

Not checked: a device, a wearer, 125%/150% scaling. Not pushed, merged, signed or published.
