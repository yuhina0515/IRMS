---
tags: [coding-log, native, ui]
date: 2026-11-29
summary: "原生版介面放回 IRMS Logo:頂列、關於視窗與視窗圖示"
---

# 原生版放回 Logo

## 要求
讓團隊 Logo 回到專案。原生版只有執行檔與安裝程式圖示使用 Logo,介面內只有「IRMS」文字。

## 變更
- `IRMS_App_Native/ui/assets/logo.png`:由 `IRMS_App_Tauri/src/assets/logo-icon-only.png` 縮為 128px。
- `ui/app.slint`:新增 `LogoMark`,用於頂列與「關於」視窗;設定視窗 `icon`。
- 夜間配色在 Logo 後墊白底,深藍線條才看得清楚。

## 驗證
- `cargo build` 通過;`cargo test`(IRMS_App_Native)75 通過、1 略過。
- 模擬模式 + 暫存資料庫截圖:日、夜配色的頂列顯示正常。
- 未檢查:「關於」視窗、工作列圖示、安裝版、實體螢幕上的 GL 算繪。
- 未發版。
