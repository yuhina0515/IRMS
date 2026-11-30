---
tags: [irms, native, ui, log]
date: 2026-12-01
summary: Fixed three layout clips at 1024x680 (confirmation card, usage tips, live-share viewer list)
---

# Native layout nits at 1024x680

Closes the three nits left open by the v1.3.0-beta.17 review.

- Confirmation card (`ui/editors.slint`): height follows its content (at least 256px), so a long message plus an
  error no longer pushes the buttons past the card edge.
- Usage tips (`ui/pages.slint`): moved to their own view under Settings -> Modules (「使用提示」), next to
  「內建功能」. Under the built-in list they ran off the screen.
- Live-share viewers (`ui/pages.slint`): paged; the page size follows the height left under the share code and any
  notice. 「停止分享」 now sits beside the share code to free one row of height.

Verification: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Off-screen software
renders at 1024x680 with a temporary test (not committed), before and after, with simulated window state: long
confirmation message plus error; both error banners with 12 tips; both banners, a share notice and 20 viewers.
Clicking through all 7 pages sent a kick for each of the 20 viewers, and shrinking to 18 viewers on the last page
fell back to page 6.

Not verified: a real window, 125%/150% scaling, night colors, a real share session with viewers.

## Review follow-up

Three review findings, fixed on the same branch:

- The viewer model was replaced on every tick, so a click on 「移出」 spanning a tick sent nothing. It is now
  replaced only when the list changes (`share_ui.rs`, covered inside the existing window test).
- The wanted viewer page stayed stale after clamping, so a later join jumped forward. It is clamped when the page
  count changes.
- The confirmation card had no height limit. It now stops 32px short of the window and the message is elided.

Verification: fmt, clippy `-D warnings`, `cargo test`; temporary off-screen renders at 1024x680 (very long CJK and
unbroken Latin names; 9 -> 6 -> 7 viewers from the last page, then 移出 hit the viewer shown on page 2).
Still open: the page size follows the free height, so a notice appearing or clearing also moves rows between pages.
