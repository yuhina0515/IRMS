---
tags: [irms, native, release, log]
summary: Prepared native v1.3.0-beta.19 (layout and live-share fixes); installer built unsigned and tested 13/13; not published
date: 2026-12-01
---

# Native beta.19 prepared

Contents: [[log_20261201_native_layout_nits]].

- Version bumped to `1.3.0-beta.19`; release notes added. The root README already says released,
  dated 2026-12-01, because this branch is to merge right before publishing.
- `cargo test`: native 94 passed, 1 ignored; core 236 passed, 6 ignored. fmt and clippy (native, warnings
  denied): clean.
- `build-installer.ps1`: `IRMS_1.3.0-beta.19_x64-setup.exe`, 7,076,413 bytes, SHA-256
  `459e8d59a3a404b710b6e7419c76c36bd67cc7f711c185789d4d23912bc95f15`. Not signed for the updater.
- `test-installer.ps1` (released beta.18 to this build): 13/13.
- Desktop: beta.18 was installed and not running. Data copied to
  `IRMS_firmware_backup\2026-12-01-beta19\` (11 files, 46,380 bytes, hashes equal), moved aside for the
  test, then the released beta.18 reinstalled and the data restored (hashes equal). Not relaunched.

Not checked: a real window or share session, a device, a wearer, 125%/150% scaling. Not pushed, merged,
signed or published.
