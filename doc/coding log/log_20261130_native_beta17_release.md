---
tags: [irms, native, release, log]
date: 2026-11-30
summary: Published native v1.3.0-beta.17 (interface redesign and new logo) to the beta channel
---

# Native v1.3.0-beta.17 release

- PR #36 merged (c5f652d). Pre-release v1.3.0-beta.17 published with installer, SHA-256 and signed latest.json;
  `beta-latest` now serves 1.3.0-beta.17. PR #34 closed as superseded.
- Before release: CI passed (native-app, tauri-app, telemetry); native tests 79 passed / 1 ignored, core 236 / 6 ignored;
  installer test 13/13 from beta.16; independent review found no blockers.
- Not verified: device with a wearer, 125%/150% scaling, switching the Windows theme while running,
  the automatic update from beta.16 to beta.17.
- Open nits from the review: confirmation card height with long messages (`ui/editors.slint`), tips panel clipping
  with two error banners, live-share viewer list has no paging.

Note (2026-12-01): superseded by v1.3.0-beta.18, which is now the latest release on the beta channel.
