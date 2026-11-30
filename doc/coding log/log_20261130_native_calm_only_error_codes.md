---
tags: [irms, native, ui, log]
summary: Native app keeps only the calm companion appearance, and every on-screen error is now a plain sentence, a hint and a stable code; not released
date: 2026-11-30
---

# One appearance, readable errors (branch `fix/native-calm-style-error-codes`)

## Appearance

- Removed the Workbook and dark studio styles: the picker in Settings, their palettes, `Theme.style`, the
  `--style` switch and the `style` preference field. Day / night / follow Windows are unchanged.
- A preference file that stored another style still loads (the unknown field is ignored) and shows calm
  companion; the next save drops the field.

## Errors

- A connection failure banner showed Rust `Debug` text of a Windows error (`HRESULT(0x800710DF)`).
- `IRMS_App_Native/src/error_text.rs` is now the one mapping from an error string to screen text:
  plain sentence, what to do, error code. Windows failures show their HRESULT; other causes have stable
  `E-...` codes; unknown errors get a per-operation generic sentence and code. Nothing from the raw text
  is copied except the HRESULT and the firmware's own `ERR:n`.
- Covered: connect, reconnect (now keeps the last attempt's cause), device commands and disconnect,
  sensor faults, firmware check and OTA, program update, content packs, storage, preferences, CSV export,
  live share and the telemetry status line.
- Raw detail goes to stderr and to `irms-errors.log` next to the database, once per distinct message
  (256 KiB, one rotated copy `.1`, never uploaded, nothing for `--db :memory:`). Settings -> data and
  privacy shows where it is. `IRMS_Core` is unchanged, so what telemetry
  records is unchanged; the live snapshot still carries the raw fault string.
- The coaching band grows when its message needs two lines.

## Checks

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean for both crates.
- `cargo test`: native 87 passed, 1 ignored; core 236 passed, 6 ignored.
- Snapshots at 1024x680 with an in-memory database: connect banner (day and night), storage notice and
  the display settings page. Errors were injected with a temporary, uncommitted startup hook.
- Not checked: no Bluetooth or device run; the Tauri crate was not rebuilt (the core did not change).

## Review fixes (same day)

- Loose needles (such as the word for "missing") gave file-error advice to unrelated causes. Every message
  the app and core write now has its own rule, checked by a table test.
- The "turn telemetry on first" instruction passes through unchanged.
- The first cause of a composed message is classified before the cleanup failure appended to it.
- The corrupt-database message names the file.
- A failed slip-correction save was cleared right after being shown.
- After these: native 94 passed, 1 ignored; core 236 passed, 6 ignored; fmt and clippy clean. Rendered the
  data and privacy page at 1024x680, and opened a deliberately corrupt scratch database to see the log
  written.

## Left alone

- The Tauri app still shows the core's connect text, raw part included.
- No log file when the database is refused for being the Tauri one, so that folder stays untouched.
