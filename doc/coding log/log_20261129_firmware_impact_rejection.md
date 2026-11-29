---
tags: [irms, firmware, hardware, log]
summary: Stomping made angles jump; firmware now streams gyro-propagated gravity (IRMS-Firmware #3, merged, unreleased)
date: 2026-11-29
---

# Impact rejection in the firmware

Owner: stomping makes the readings spike up and down. Cause: `V:` was the current accelerometer sample, and
calibrated angles come from `V:`. Fix in IRMS-Firmware #3 (details and numbers in the PR).

## Found on the bench
- The shin accelerometer reads 1.15 g at rest, so a "1 g" gate would have been wrong; each unit learns its value.
- Stomping saturated ±500 dps and ±4 g; now ±1000 dps and ±8 g.
- The T/S complementary filter had its gyro axes swapped (invisible at rest).
- The first ~3 s after boot stream all-zero packets (older behaviour, unchanged).

## State
- Desktop board runs the merged code but still reports `1.0.1-beta.3` (no bump). The released beta.3 differs.
- Backup before flashing: `IRMS_firmware_backup\2026-11-29\full_flash_before_impact_fw.bin`.
- Not done: stomp run on the final build, worn test, version bump, tag and release.
- Issue #20 (CSV in Excel), #21-#23 still need a person.
