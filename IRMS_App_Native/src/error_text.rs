//! The one mapping from an error string to what the window shows: a plain sentence, what to do about
//! it, and a short stable code. Raw library text never reaches the screen; `report` writes it to the
//! log (stderr) instead. Telemetry is not touched here: the BLE layer records its own raw messages.
//!
//! Codes are stable: people quote them when asking for help, so never reuse one for another cause.

use std::collections::HashSet;
use std::sync::Mutex;

/// What the app was doing, which decides the advice for causes the table below does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Connect,
    /// Commands, disconnecting and the notification stream of a connected device.
    Device,
    Sensor,
    FirmwareCheck,
    Ota,
    Update,
    Modules,
    Storage,
    Preferences,
    Export,
    Share,
    Telemetry,
}

impl Op {
    fn bluetooth(self) -> bool {
        matches!(self, Op::Connect | Op::Device | Op::Sensor | Op::Ota)
    }

    fn fallback(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Op::Connect => (
                "E-BT00",
                "藍牙連線發生問題",
                "請確認裝置已通電、電腦藍牙已開啟,再按「連線裝置」",
            ),
            Op::Device => (
                "E-DEV00",
                "裝置沒有正常回應",
                "請重新連線;仍發生時把裝置電源拔掉再插回",
            ),
            Op::Sensor => (
                "E-SEN00",
                "收不到正確的感測資料",
                "請檢查感測器接線後重新連線",
            ),
            Op::FirmwareCheck => ("E-FW00", "無法取得韌體資訊", "請確認網路後再試一次"),
            Op::Ota => (
                "E-OTA00",
                "韌體傳送沒有完成",
                "請讓裝置保持通電並靠近電腦,重新連線後再試",
            ),
            Op::Update => ("E-UPD00", "程式更新沒有完成", "請稍後再按「檢查更新」"),
            Op::Modules => ("E-MOD00", "內容套件處理失敗", "請稍後再檢查更新"),
            Op::Storage => (
                "E-DB00",
                "本機資料無法讀寫",
                "請重新啟動程式;仍發生時確認磁碟空間是否足夠",
            ),
            Op::Preferences => ("E-PREF00", "偏好檔無法讀寫", "可按「重設偏好」重建"),
            Op::Export => (
                "E-CSV00",
                "檔案沒有匯出成功",
                "請換一個資料夾或檔名再匯出一次",
            ),
            Op::Share => ("E-SHR00", "即時分享沒有成功", "請稍後重新開始分享或加入"),
            Op::Telemetry => ("E-TEL00", "遙測上傳失敗", "請確認網路,程式稍後會再試"),
        }
    }
}

/// Sentences the app (or its core) writes itself that are not failures to explain: shown unchanged.
const APP_NOTICES: &[&str] = &[
    "分享碼應為 8 個英數字(例如 AB12-CD34)。",
    "主機已將你移出此分享。",
    "分享已結束。",
    irms_core::share_session::COMMAND_REFUSED,
    "沒有上一版可以退回",
    "沒有已安裝的版本可以停用",
    "請先結束療程並完成儲存",
    "原生版資料庫已有資料,不匯入",
    "Tauri 版資料庫比這個版本新,不匯入",
];

struct Rule {
    /// Any of these appearing in the raw text selects the rule.
    needles: &'static [&'static str],
    /// Restricts the rule to operations over Bluetooth.
    bluetooth_only: bool,
    code: &'static str,
    cause: &'static str,
    hint: &'static str,
}

const fn rule(
    needles: &'static [&'static str],
    code: &'static str,
    cause: &'static str,
    hint: &'static str,
) -> Rule {
    Rule {
        needles,
        bluetooth_only: false,
        code,
        cause,
        hint,
    }
}

const fn ble_rule(
    needles: &'static [&'static str],
    code: &'static str,
    cause: &'static str,
    hint: &'static str,
) -> Rule {
    Rule {
        needles,
        bluetooth_only: true,
        code,
        cause,
        hint,
    }
}

/// First match wins, so the more specific causes come first.
const RULES: &[Rule] = &[
    // Firmware transfer (device reports and the BLE layer's own checks).
    rule(
        &["沒有確認收到資料", "OTA status timeout", "OTA status channel", "太久沒有收到資料"],
        "E-OTA07",
        "韌體傳送中斷,裝置沒有回應",
        "請讓裝置保持通電並靠近電腦,重新連線後再試",
    ),
    rule(
        &["MTU"],
        "E-OTA01",
        "藍牙傳輸單位太小,無法傳送韌體",
        "請中斷後重新連線;仍發生時改用其他藍牙配接器",
    ),
    rule(&["空間不足,無法開始寫入"], "E-OTA02", "裝置沒有足夠空間寫入新韌體", "請回報錯誤代碼給開發者"),
    rule(
        &["啟動參數格式錯誤", "尚未送出 OTA:START"],
        "E-OTA03",
        "裝置不接受這次更新指令",
        "請把裝置電源拔掉再插回,重新連線後再試",
    ),
    rule(
        &["進行中的更新", "OTA update already in progress"],
        "E-OTA04",
        "已有一個韌體更新在進行",
        "請等它結束,或先按中止再試",
    ),
    rule(&["位元組數與宣告"], "E-OTA05", "裝置收到的韌體不完整", "請靠近裝置後再更新一次"),
    rule(&["寫入 flash 失敗"], "E-OTA06", "裝置寫入韌體失敗", "請重新啟動裝置後再更新一次"),
    rule(&["正在確認新韌體"], "E-OTA08", "裝置正在確認剛更新的韌體", "請等幾秒再試"),
    rule(&["OTA update aborted"], "E-OTA09", "韌體更新已中止", "需要時可以重新開始更新"),
    rule(&["裝置回報錯誤"], "E-OTA10", "裝置回報更新錯誤", "請把裝置電源拔掉再插回後再試"),
    // Bluetooth.
    ble_rule(
        &["No Bluetooth adapter"],
        "E-BT01",
        "找不到藍牙配接器",
        "請確認電腦有藍牙且已開啟(飛航模式關閉),再按「連線裝置」",
    ),
    ble_rule(
        &["not found within scan window"],
        "E-BT02",
        "找不到裝置",
        "請確認裝置已通電並靠近電腦;若 Windows 藍牙清單顯示 IRMS_Device 已連線,請先移除它並重插裝置電源",
    ),
    ble_rule(
        &["NotConnected", "Not connected"],
        "E-BT04",
        "找到了裝置但連不上",
        "請重插裝置電源後再試;仍不行時到 Windows 藍牙設定移除舊的 IRMS_Device",
    ),
    ble_rule(
        &["timed out"],
        "E-BT03",
        "裝置沒有回應",
        "請確認裝置已通電並靠近電腦,重插電源後再試;仍不行時到 Windows 藍牙設定移除舊的 IRMS_Device",
    ),
    ble_rule(
        &["Permission denied", "Access denied"],
        "E-BT05",
        "Windows 拒絕使用藍牙",
        "請到 Windows 隱私權設定確認允許應用程式使用藍牙",
    ),
    ble_rule(
        &["notification stream failed"],
        "E-BT06",
        "收不到裝置傳來的資料",
        "請中斷後重新連線",
    ),
    ble_rule(
        &["裝置回饋佇列已滿"],
        "E-BT07",
        "裝置來不及處理指令,連線已停止",
        "請重新連線",
    ),
    ble_rule(
        &["characteristic not found"],
        "E-BT08",
        "裝置缺少需要的藍牙功能",
        "請確認連到的是 IRMS 裝置,並檢查韌體版本",
    ),
    ble_rule(&["裝置未連線"], "E-BT09", "裝置未連線", "請先連線裝置再試"),
    // Live share: what the collector answers.
    rule(
        &["telemetry run is not live"],
        "E-SHR02",
        "伺服器還沒收到這台電腦的即時資料",
        "請確認遙測上傳已開啟且有資料送出,再開始分享",
    ),
    rule(
        &["no such share code", "bad share code"],
        "E-SHR01",
        "找不到這組分享碼",
        "請向主機確認分享碼是否正確、分享是否仍在進行",
    ),
    rule(&["too many active shares"], "E-SHR03", "目前同時分享的人數已滿", "請稍後再試"),
    rule(&["viewer limit reached"], "E-SHR04", "這個分享的觀看人數已滿", "請主機移除不用的觀看者"),
    rule(
        &["share ended", "share closed", "no longer live"],
        "E-SHR05",
        "分享已經結束",
        "需要時請主機重新開始分享",
    ),
    rule(&["rate limited"], "E-SHR06", "操作太頻繁,伺服器暫時拒絕", "請等一分鐘再試"),
    // Verification of downloads and packs.
    rule(
        &["簽章", "公鑰", "bad public key", "雜湊", "SHA-256", "MD5", "清單不符"],
        "E-SIG01",
        "下載內容沒有通過安全驗證,已拒絕使用",
        "請稍後再試;持續發生時請回報錯誤代碼",
    ),
    rule(
        &["需要較新的程式版本", "比這個程式支援的更新"],
        "E-MOD02",
        "這個套件需要較新的程式",
        "請先更新程式",
    ),
    rule(
        &["清單格式錯誤", "清單版本", "清單過大", "清單大小", "清單的", "清單項目", "格式錯誤"],
        "E-SRV01",
        "發布站的資料格式不正確",
        "請稍後再試;持續發生時請回報錯誤代碼",
    ),
    // Database.
    rule(
        &["database is locked", "Cannot acquire database lock"],
        "E-DB01",
        "資料庫正被其他程式使用",
        "請關閉其他開著的 IRMS 視窗後再試",
    ),
    rule(
        &["malformed", "not a database"],
        "E-DB02",
        "資料庫檔案已損壞",
        "請保留該檔案並回報錯誤代碼,不要直接刪除",
    ),
    rule(
        &["requires a separate database"],
        "E-DB03",
        "不能使用 Tauri 版的資料庫",
        "請指定另一個資料庫檔案",
    ),
    // Files.
    rule(
        &["os error 32)", "os error 33)"],
        "E-FILE04",
        "檔案正被其他程式使用",
        "請關閉開著該檔案的程式(例如 Excel)後再試",
    ),
    rule(
        &["os error 5)", "readonly database", "Permission denied", "Access is denied"],
        "E-FILE02",
        "沒有寫入或讀取這個位置的權限",
        "請換一個資料夾,或檢查檔案是否為唯讀",
    ),
    rule(
        &["os error 112)", "disk is full", "disk full", "storage full"],
        "E-FILE03",
        "磁碟空間不足",
        "請清出空間後再試",
    ),
    rule(
        &["os error 2)", "os error 3)", "unable to open database"],
        "E-FILE05",
        "找不到需要的檔案或資料夾",
        "請確認位置仍然存在後再試",
    ),
    // Network.
    rule(
        &["伺服器回應", "發布站回應"],
        "E-NET02",
        "伺服器回覆失敗",
        "請稍後再試",
    ),
    rule(
        &["無法連線", "error sending request", "下載中斷", "下載失敗", "網路暫時", "live share:", "HTTP client", "timed out", "error decoding response"],
        "E-NET01",
        "無法連上伺服器",
        "請確認網路連線後再試",
    ),
    rule(
        &["寫入失敗", "無法寫入", "無法建立", "無法儲存", "無法讀取", "無法清除", "缺少"],
        "E-FILE00",
        "檔案讀寫失敗",
        "請確認磁碟空間與資料夾權限後再試",
    ),
];

/// A Windows failure HRESULT (`0x8…` or `0xC…`, eight hex digits) inside the text.
fn hresult(raw: &str) -> Option<u32> {
    raw.match_indices("0x").find_map(|(at, _)| {
        let digits: String = raw[at + 2..]
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .collect();
        (digits.len() == 8)
            .then(|| u32::from_str_radix(&digits, 16).ok())
            .flatten()
            .filter(|v| matches!(v >> 28, 0x8 | 0xC))
    })
}

fn hresult_text(op: Op, value: u32) -> (&'static str, &'static str) {
    match value {
        // ERROR_DEVICE_NOT_AVAILABLE ("device not ready"): usually the radio, but not certainly.
        0x8007_10DF => (
            "Windows 回報裝置尚未就緒",
            "常見原因是藍牙沒有開啟:請到 Windows 設定確認藍牙已開啟、飛航模式已關閉,再按「連線裝置」",
        ),
        0x8007_0005 => (
            "Windows 拒絕存取",
            "請檢查 Windows 隱私權與權限設定後再試",
        ),
        _ if op.bluetooth() => (
            "Windows 藍牙回報錯誤",
            "請關閉再開啟電腦藍牙、重插裝置電源後再試;仍發生時重新啟動電腦",
        ),
        _ => {
            let (_, cause, hint) = op.fallback();
            (cause, hint)
        }
    }
}

fn line(cause: &str, hint: &str, code: &str) -> String {
    format!("{cause}。{hint}(錯誤代碼 {code})")
}

/// What to show for `raw`, an error met while doing `op`. Nothing of `raw` is copied into the result
/// except a Windows HRESULT.
pub fn describe(op: Op, raw: &str) -> String {
    if APP_NOTICES.contains(&raw) {
        return raw.to_string();
    }
    if let Some(value) = hresult(raw) {
        let (cause, hint) = hresult_text(op, value);
        return line(cause, hint, &format!("0x{value:08X}"));
    }
    let hit = RULES.iter().find(|r| {
        (!r.bluetooth_only || op.bluetooth()) && r.needles.iter().any(|n| raw.contains(n))
    });
    match hit {
        Some(r) => line(r.cause, r.hint, r.code),
        None => {
            let (code, cause, hint) = op.fallback();
            line(cause, hint, code)
        }
    }
}

/// `describe`, and writes the untouched detail to the log once per distinct message (some callers
/// run on every UI tick).
pub fn report(op: Op, raw: &str) -> String {
    static SEEN: Mutex<Option<HashSet<(Op, String)>>> = Mutex::new(None);
    let text = describe(op, raw);
    if text != raw {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let seen = seen.get_or_insert_with(HashSet::new);
        if seen.len() >= 256 {
            seen.clear();
        }
        if seen.insert((op, raw.to_string())) {
            eprintln!("[error] {op:?}: {raw}");
        }
    }
    text
}

/// A sensor fault as kept by the window: a device code such as `ERR:1`, or the reason no usable
/// sample arrived.
pub fn sensor_fault(raw: &str) -> String {
    const CHECK: &str = "請檢查感測器接線後重新連線";
    if device_code(raw) {
        return line("裝置回報感測器異常", CHECK, raw);
    }
    match raw {
        "無效的角度封包" => line("收到無法判讀的資料", CHECK, "E-SEN01"),
        "等待新的量測" => line("正在等待新的量測", CHECK, "E-SEN02"),
        _ => report(Op::Sensor, raw),
    }
}

/// The firmware's own short codes (`ERR:1`) are already stable and safe to show.
pub fn device_code(raw: &str) -> bool {
    raw.strip_prefix("ERR:").is_some_and(|n| {
        !n.is_empty() && n.len() <= 8 && n.chars().all(|c| c.is_ascii_alphanumeric())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORTED: &str = r#"Error { code: HRESULT(0x800710DF), message: "裝置尚未就緒。" } [Other("Error { code: HRESULT(0x800710DF), message: \"裝置尚未就緒。\" }")]"#;

    fn clean(text: &str) {
        for bad in [
            "Error", "HRESULT", "Other(", "{", "}", "[", "]", "\"", "\\", "::",
        ] {
            assert!(!text.contains(bad), "{bad:?} in {text}");
        }
        assert!(text.contains("錯誤代碼 "), "{text}");
        assert!(
            text.chars().count() <= 130,
            "too long for the banner: {text}"
        );
    }

    #[test]
    fn the_reported_banner_text_becomes_a_sentence_a_hint_and_the_hresult() {
        let text = describe(Op::Connect, REPORTED);
        clean(&text);
        assert!(text.starts_with("Windows 回報裝置尚未就緒。常見原因是藍牙沒有開啟"));
        assert!(text.ends_with("(錯誤代碼 0x800710DF)"));
        // The same through the core's retry and cleanup wrapping.
        let wrapped = format!("{REPORTED}; disconnect cleanup failed: x");
        assert_eq!(describe(Op::Connect, &wrapped), text);
    }

    #[test]
    fn other_hresults_keep_their_hex() {
        let text = describe(Op::Device, "The object has been closed. (0x80000013)");
        clean(&text);
        assert!(text.contains("藍牙") && text.contains("0x80000013"));
        let text = describe(Op::Storage, "failed (0x80004005)");
        clean(&text);
        assert!(text.contains("本機資料") && text.contains("0x80004005"));
        // A success code or a short hex number is not an error code.
        assert_eq!(hresult("0x00000001 0x1F 0x800710DF00"), None);
    }

    #[test]
    fn known_causes_have_their_own_codes() {
        for (op, raw, code) in [
            (Op::Connect, "No Bluetooth adapter found", "E-BT01"),
            (
                Op::Connect,
                &irms_core::ble::describe_connect_error("Device not found within scan window"),
                "E-BT02",
            ),
            (
                Op::Connect,
                &irms_core::ble::describe_connect_error("Connect timed out after 10 s"),
                "E-BT03",
            ),
            (
                Op::Connect,
                &irms_core::ble::describe_connect_error("NotConnected [NotConnected]"),
                "E-BT04",
            ),
            (Op::Ota, "OTA status timeout", "E-OTA07"),
            (Op::Ota, "OTA update aborted", "E-OTA09"),
            (
                Op::Update,
                "無法連線到更新伺服器: error sending request",
                "E-NET01",
            ),
            (Op::Update, "更新伺服器回應 404 Not Found", "E-NET02"),
            (Op::Update, "安裝程式的簽章驗證失敗,拒絕安裝", "E-SIG01"),
            (Op::Modules, "寫入失敗: 拒絕存取。 (os error 5)", "E-FILE02"),
            (Op::Modules, "1.0.0: 需要較新的程式版本", "E-MOD02"),
            (Op::Storage, "database is locked", "E-DB01"),
            (
                Op::Export,
                "The process cannot access the file (os error 32)",
                "E-FILE04",
            ),
            (
                Op::Share,
                "no such share code (it may have ended)",
                "E-SHR01",
            ),
            (
                Op::Share,
                "網路暫時無法連線:live share: error sending request",
                "E-NET01",
            ),
            (Op::Telemetry, "伺服器回應 HTTP 503", "E-NET02"),
        ] {
            let text = describe(op, raw);
            clean(&text);
            assert!(
                text.ends_with(&format!("(錯誤代碼 {code})")),
                "{raw}: {text}"
            );
        }
    }

    #[test]
    fn an_unknown_error_gets_a_generic_sentence_and_the_operation_code() {
        for (op, code) in [
            (Op::Connect, "E-BT00"),
            (Op::Device, "E-DEV00"),
            (Op::Sensor, "E-SEN00"),
            (Op::FirmwareCheck, "E-FW00"),
            (Op::Ota, "E-OTA00"),
            (Op::Update, "E-UPD00"),
            (Op::Modules, "E-MOD00"),
            (Op::Storage, "E-DB00"),
            (Op::Preferences, "E-PREF00"),
            (Op::Export, "E-CSV00"),
            (Op::Share, "E-SHR00"),
            (Op::Telemetry, "E-TEL00"),
        ] {
            let text = describe(op, "Weird { thing: \"x\" } [Other]");
            clean(&text);
            assert!(!text.contains("Weird"));
            assert!(text.ends_with(&format!("(錯誤代碼 {code})")), "{text}");
        }
    }

    #[test]
    fn every_rule_fits_the_banner() {
        for r in RULES {
            clean(&line(r.cause, r.hint, r.code));
        }
    }

    #[test]
    fn the_apps_own_notices_pass_through() {
        for notice in APP_NOTICES {
            assert_eq!(describe(Op::Share, notice), *notice);
        }
    }

    #[test]
    fn sensor_faults_show_device_codes_but_not_library_text() {
        assert!(sensor_fault("ERR:1").ends_with("(錯誤代碼 ERR:1)"));
        assert!(sensor_fault("無效的角度封包").ends_with("(錯誤代碼 E-SEN01)"));
        let text = sensor_fault("notification stream failed: Other(\"x\")");
        clean(&text);
        assert!(text.ends_with("(錯誤代碼 E-BT06)"));
        assert!(!device_code("ERR:{x}"));
    }
}
