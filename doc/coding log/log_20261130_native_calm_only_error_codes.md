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
- Raw detail goes to stderr, once per distinct message. `IRMS_Core` is unchanged, so what telemetry
  records is unchanged; the live snapshot still carries the raw fault string.
- The coaching band grows when its message needs two lines.

## Checks

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean for both crates.
- `cargo test`: native 87 passed, 1 ignored; core 236 passed, 6 ignored.
- Snapshots at 1024x680 with an in-memory database: connect banner (day and night), storage notice and
  the display settings page. Errors were injected with a temporary, uncommitted startup hook.
- Not checked: no Bluetooth or device run; the Tauri crate was not rebuilt (the core did not change).

## Left alone

- The Tauri app still shows the core's connect text, raw part included.
- Release builds have no console, so the stderr detail is only visible when stderr is redirected.
