//! The one mapping from an error string to what the window shows: a plain sentence, what to do about
//! it, and a short stable code. Raw library text never reaches the screen; `report` writes it to
//! stderr and to a small local log file next to the database (never uploaded). Telemetry is not
//! touched here: the BLE layer records its own raw messages.
//!
//! Codes are stable: people quote them when asking for help, so never reuse one for another cause.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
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
    crate::platform::BLUETOOTH_PERMISSION_NOTICE,
    crate::platform::BLUETOOTH_OFF_NOTICE,
    crate::platform::LOCATION_PERMISSION_NOTICE,
    crate::platform::LOCATION_OFF_NOTICE,
    "分享碼應為 8 個英數字(例如 AB12-CD34)。",
    "主機已將你移出此分享。",
    "分享已結束。",
    irms_core::share_session::COMMAND_REFUSED,
    "沒有上一版可以退回",
    "沒有已安裝的版本可以停用",
    "請先結束療程並完成儲存",
    "原生版資料庫已有資料,不匯入",
    "Tauri 版資料庫比這個版本新,不匯入",
    "需先在「設定 → 資料與隱私」開啟即時遙測上傳,並等待資料開始上傳後再分享。",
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
    // Content packs: causes the module registry writes itself.
    rule(
        &["上一版也無法通過驗證"],
        "E-MOD12",
        "上一版套件也無法通過驗證",
        "可在模組頁全部還原,改用內建內容",
    ),
    rule(
        &["缺少簽章清單", "缺少清單簽章", "缺少檔案", "簽章清單沒有這個版本", "版本號不合法"],
        "E-MOD08",
        "已安裝的內容套件不完整或已損壞",
        "程式會改用上一版或內建內容;可再按「檢查更新」",
    ),
    rule(
        &["active.json 損毀"],
        "E-MOD06",
        "套件設定檔損毀,已改用內建內容",
        "可再按「檢查更新」重新安裝",
    ),
    rule(
        &["tips.json 的 schema", "這個版本不認得模組", "不支援的模組清單版本"],
        "E-MOD03",
        "這個程式版本還不支援新的內容套件格式",
        "請先更新程式",
    ),
    rule(
        &["tips.json 格式", "tips.json 的提示", "tips.json 含有", "套件缺少"],
        "E-MOD05",
        "內容套件的內容不正確,沒有啟用",
        "這不是這台電腦的問題,請回報錯誤代碼",
    ),
    rule(
        &["版本比本機已驗證的更舊"],
        "E-MOD04",
        "遠端清單比本機已驗證的版本舊,已拒絕使用",
        "目前的內容不受影響;持續出現時請回報錯誤代碼",
    ),
    rule(&["沒有模組資料夾"], "E-MOD07", "這次執行不會保存內容套件", "請用一般方式啟動程式後再試"),
    rule(&["清單中沒有可用的"], "E-MOD09", "清單裡已經沒有這個套件", "請重新按「檢查更新」"),
    rule(&["拒絕降級"], "E-MOD10", "不會安裝比目前更舊的套件", "目前版本可以繼續使用,不需要處理"),
    rule(&["已經安裝"], "E-MOD11", "這個版本已經安裝", "不需要處理"),
    rule(&["不符合自動更新條件"], "E-MOD13", "這個套件目前不自動更新", "需要時可手動按「更新」"),
    // Program and firmware releases.
    rule(
        &["不是官方發布頁面"],
        "E-SIG02",
        "下載位置不是官方發布頁面,已拒絕下載",
        "請不要自行下載安裝,並回報錯誤代碼",
    ),
    rule(
        &["正式版頻道收到測試版韌體"],
        "E-FW01",
        "正式版頻道出現測試版韌體,已拒絕更新",
        "裝置不受影響,請等發布端修正",
    ),
    rule(
        &["韌體版本在下載前已變更"],
        "E-FW02",
        "下載前發布站換了新版韌體",
        "請按「檢查韌體」後再更新一次",
    ),
    rule(
        &["沒有 Windows x64"],
        "E-UPD01",
        "這次發布沒有適用這台電腦的安裝程式",
        "請等下一個版本",
    ),
    // Verification of downloads and packs.
    rule(
        &[
            "簽章",
            "公鑰",
            "bad public key",
            "雜湊",
            "SHA-256",
            "MD5",
            "清單不符",
            "缺少下載檔案",
        ],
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
        &[
            "清單格式錯誤",
            "清單版本號",
            "清單的版本號",
            "清單過大",
            "清單大小不合理",
            "清單項目不合法",
            "大小異常",
        ],
        "E-SRV01",
        "發布的資料不正確,已拒絕使用",
        "這不是網路或這台電腦的問題,請回報錯誤代碼",
    ),
    // Addresses and limits of live share and telemetry.
    rule(
        &["伺服器網址"],
        "E-NET03",
        "伺服器網址無效",
        "請檢查啟動參數 --telemetry-endpoint",
    ),
    rule(&["body too large"], "E-SHR07", "分享的資料超過大小上限", "請回報錯誤代碼"),
    rule(&["分享已結束("], "E-SHR05", "分享已經結束", "需要時請主機重新開始分享"),
    // Preferences.
    rule(
        &["偏好檔超過大小上限"],
        "E-PREF01",
        "偏好檔大小異常",
        "可按「重設偏好」重建",
    ),
    rule(
        &["不支援的偏好檔版本"],
        "E-PREF02",
        "偏好檔版本不支援,可能由較新的程式寫入",
        "請更新程式;按「重設偏好」會覆蓋原設定",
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
    // Import from the Tauri app (after the file errors, which say more when they apply).
    rule(
        &["無法讀取 Tauri 版資料庫"],
        "E-IMP01",
        "讀不到 Tauri 版的資料庫",
        "請關閉 Tauri 版程式後重新啟動本程式",
    ),
    rule(
        &["無法升級 Tauri 版資料庫副本"],
        "E-IMP02",
        "無法轉換 Tauri 版的資料庫",
        "Tauri 版資料沒有被更動,請回報錯誤代碼",
    ),
    rule(
        &["匯入筆數不符"],
        "E-IMP03",
        "匯入的筆數和來源不一致,已取消匯入",
        "Tauri 版資料沒有被更動,請回報錯誤代碼",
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
        &["寫入失敗", "無法寫入", "無法建立模組", "無法建立暫存", "無法儲存安裝程式", "無法讀取安裝程式", "無法清除"],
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

/// The first cause inside a composed message: the BLE layer appends cleanup failures after it, and
/// puts "cancelled" in front of whatever failed while cancelling.
fn primary(raw: &str) -> &str {
    let raw = raw
        .strip_prefix(irms_core::ble_lifecycle::CANCELLED)
        .and_then(|rest| rest.strip_prefix("; "))
        .unwrap_or(raw);
    ["; disconnect cleanup failed", "; stop_scan failed"]
        .iter()
        .filter_map(|marker| raw.find(marker))
        .min()
        .map_or(raw, |at| &raw[..at])
}

fn classify(op: Op, text: &str) -> Option<String> {
    if let Some(value) = hresult(text) {
        let (cause, hint) = hresult_text(op, value);
        return Some(line(cause, hint, &format!("0x{value:08X}")));
    }
    RULES
        .iter()
        .find(|r| {
            (!r.bluetooth_only || op.bluetooth()) && r.needles.iter().any(|n| text.contains(n))
        })
        .map(|r| line(r.cause, r.hint, r.code))
}

/// The texts above are worded for the Windows program; these replacements, applied in order, name
/// the phone and its settings instead.
const PHONE_WORDS: &[(&str, &str)] = &[
    (
        "請到 Windows 隱私權設定確認允許應用程式使用藍牙",
        "請到系統設定的應用程式權限允許藍牙相關權限",
    ),
    (
        "請關閉其他開著的 IRMS 視窗後再試",
        "請完全關閉 App 後重新開啟",
    ),
    (
        "請關閉開著該檔案的程式(例如 Excel)後再試",
        "請關閉使用該檔案的 App 後再試",
    ),
    ("電腦有藍牙且已開啟", "手機藍牙已開啟"),
    ("Windows 藍牙清單", "手機藍牙清單"),
    ("Windows 藍牙設定", "手機藍牙設定"),
    ("Windows 設定", "手機設定"),
    ("Windows 隱私權與權限設定", "手機權限設定"),
    ("這台電腦", "這支手機"),
    ("電腦", "手機"),
    ("Windows ", "系統"),
];

fn for_phone(text: String) -> String {
    PHONE_WORDS
        .iter()
        .fold(text, |text, (from, to)| text.replace(from, to))
}

/// What to show for `raw`, an error met while doing `op`. Nothing of `raw` is copied into the result
/// except a Windows HRESULT.
pub fn describe(op: Op, raw: &str) -> String {
    if APP_NOTICES.contains(&raw) {
        return raw.to_string();
    }
    let text = classify(op, primary(raw))
        .or_else(|| classify(op, raw))
        .unwrap_or_else(|| {
            let (code, cause, hint) = op.fallback();
            line(cause, hint, code)
        });
    if cfg!(target_os = "android") {
        for_phone(text)
    } else {
        text
    }
}

/// The log and its one rotated copy each stay under this size.
const LOG_LIMIT: u64 = 256 * 1024;
const LOG_NAME: &str = "irms-errors.log";
/// The database of this run; `None` until it is known, and for `--db :memory:`.
static DATABASE: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Tells the log where the database is. Until then, and for `:memory:`, nothing is written to disk.
pub fn set_database(location: &str) {
    let path = (location != ":memory:").then(|| PathBuf::from(location));
    *DATABASE.lock().unwrap_or_else(|e| e.into_inner()) = path;
}

fn database() -> Option<PathBuf> {
    DATABASE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn log_file(database: &Path) -> PathBuf {
    database.with_file_name(LOG_NAME)
}

/// A path as shown on screen: under the local app data folder it starts with `%LOCALAPPDATA%`, which
/// Explorer understands and which does not spell out the Windows account name.
pub fn shown_path(path: &Path) -> String {
    std::env::var_os("LOCALAPPDATA")
        .and_then(|base| path.strip_prefix(base).ok())
        .map_or_else(
            || {
                let text = path.display().to_string();
                text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
            },
            |rest| format!(r"%LOCALAPPDATA%\{}", rest.display()),
        )
}

/// Where to find the raw detail, for the settings page.
pub fn log_note() -> String {
    database().map_or_else(
        || "這次執行不寫入錯誤紀錄檔。".into(),
        |db| format!("錯誤詳情只記在本機,不會上傳:{}", shown_path(&log_file(&db))),
    )
}

/// Appends one line, first moving a full log aside (replacing the previous copy). Failures are
/// ignored: reporting an error must never raise another one.
fn append(file: &Path, limit: u64, entry: &str) {
    let size = std::fs::metadata(file).map_or(0, |m| m.len());
    if size > 0 && size + entry.len() as u64 + 1 > limit {
        let mut old = file.as_os_str().to_owned();
        old.push(".1");
        if std::fs::rename(file, old).is_err() {
            return; // never grow past the limit
        }
    }
    if let Ok(mut out) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        let _ = writeln!(out, "{entry}");
    }
}

/// Writes the untouched detail once per distinct message (some callers run on every UI tick).
pub fn log(op: Op, raw: &str) {
    static SEEN: Mutex<Option<HashSet<(Op, String)>>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(HashSet::new);
    if seen.len() >= 256 {
        seen.clear();
    }
    if !seen.insert((op, raw.to_string())) {
        return;
    }
    eprintln!("[error] {op:?}: {raw}");
    if let Some(db) = database() {
        // One entry per line, and no single entry may fill the file.
        let detail: String = raw.chars().take(8 * 1024).collect();
        let detail = detail.replace(['\r', '\n'], " ");
        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        append(&log_file(&db), LOG_LIMIT, &format!("{at} {op:?}: {detail}"));
    }
}

/// A corrupt database must be kept, so its message names the file.
fn with_file(text: String, database: Option<&Path>) -> String {
    match database {
        Some(db) if text.ends_with("E-DB02)") => format!("{text}\n檔案:{}", shown_path(db)),
        _ => text,
    }
}

/// `describe`, with the detail logged.
pub fn report(op: Op, raw: &str) -> String {
    let text = describe(op, raw);
    if text == raw {
        return text;
    }
    log(op, raw);
    with_file(text, database().as_deref())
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
        "缺少校準所需的重力向量" => line(
            "收到的資料缺少校準需要的數值",
            "請確認裝置韌體是最新版本,並檢查感測器接線後重新連線",
            "E-SEN03",
        ),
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

    fn ends(op: Op, raw: &str, code: &str) {
        let text = describe(op, raw);
        clean(&text);
        assert!(
            text.ends_with(&format!("(錯誤代碼 {code})")),
            "{raw}: {text}"
        );
    }

    #[test]
    fn a_missing_something_is_not_always_a_file_error() {
        assert!(sensor_fault("缺少校準所需的重力向量").ends_with("(錯誤代碼 E-SEN03)"));
        ends(Op::Preferences, "缺少或不支援的偏好檔版本", "E-PREF02");
        ends(Op::Modules, "缺少檔案 tips.json: (os error 2)", "E-MOD08");
        ends(
            Op::Modules,
            "缺少下載檔案 session-tips-1.0.0-tips.json",
            "E-SIG01",
        );
        ends(Op::Modules, "套件缺少 tips.json", "E-MOD05");
        ends(Op::Share, "無法建立分享(409)", "E-SHR00");
    }

    #[tokio::test]
    async fn sharing_with_telemetry_off_keeps_the_instruction() {
        let host = irms_core::share_session::Host::new(tokio::runtime::Handle::current());
        host.start("https://example.invalid".into(), "run".into(), false);
        let raw = host.state().error.expect("refused");
        assert!(raw.contains("開啟即時遙測上傳"));
        assert_eq!(describe(Op::Share, &raw), raw);
    }

    #[test]
    fn every_message_the_app_writes_gets_advice_that_fits_it() {
        use Op::*;
        for (op, raw, code) in [
            (
                FirmwareCheck,
                "最新韌體版本在下載前已變更,請重新檢查",
                "E-FW02",
            ),
            (FirmwareCheck, "正式版頻道收到測試版韌體,拒絕更新", "E-FW01"),
            (FirmwareCheck, "韌體清單簽章格式錯誤", "E-SIG01"),
            (FirmwareCheck, "韌體清單簽章驗證失敗,拒絕更新", "E-SIG01"),
            (FirmwareCheck, "韌體清單格式錯誤: x", "E-SRV01"),
            (FirmwareCheck, "韌體清單版本號格式錯誤", "E-SRV01"),
            (FirmwareCheck, "韌體清單大小不合理", "E-SRV01"),
            (
                FirmwareCheck,
                "下載的韌體大小與清單不符,拒絕更新",
                "E-SIG01",
            ),
            (
                FirmwareCheck,
                "下載的韌體 SHA-256 與清單不符,拒絕更新",
                "E-SIG01",
            ),
            (
                FirmwareCheck,
                "下載的韌體 MD5 與清單不符,拒絕更新",
                "E-SIG01",
            ),
            (FirmwareCheck, "無法連線到韌體發布站: x", "E-NET01"),
            (FirmwareCheck, "韌體發布站回應 500", "E-NET02"),
            (Update, "無法讀取安裝程式: x", "E-FILE00"),
            (Update, "更新清單過大,拒絕處理", "E-SRV01"),
            (Update, "更新清單格式錯誤: x", "E-SRV01"),
            (Update, "更新清單的版本號無效", "E-SRV01"),
            (Update, "更新清單沒有 Windows x64 的安裝程式", "E-UPD01"),
            (
                Update,
                "更新清單的下載位置不是官方發布頁面,拒絕更新",
                "E-SIG02",
            ),
            (Update, "下載位置不是官方發布頁面,拒絕更新", "E-SIG02"),
            (Update, "簽章編碼錯誤: x", "E-SIG01"),
            (Update, "公鑰無效: x", "E-SIG01"),
            (Update, "安裝程式大小異常,拒絕下載", "E-SRV01"),
            (Update, "下載失敗,伺服器回應 500", "E-NET02"),
            (Update, "下載中斷: x", "E-NET01"),
            (Update, "無法建立暫存資料夾: x", "E-FILE00"),
            (Update, "無法儲存安裝程式: x", "E-FILE00"),
            (Modules, "模組清單項目不合法(a): id", "E-SRV01"),
            (
                Modules,
                "模組 a 的下載位置不是官方發布頁面,拒絕採用",
                "E-SIG02",
            ),
            (Modules, "模組清單過大,拒絕處理", "E-SRV01"),
            (Modules, "模組清單簽章驗證失敗,拒絕採用", "E-SIG01"),
            (Modules, "模組清單格式錯誤: x", "E-SRV01"),
            (Modules, "不支援的模組清單版本 2", "E-MOD03"),
            (Modules, "tips.json 格式錯誤: x", "E-MOD05"),
            (Modules, "tips.json 的 schema 2 不支援", "E-MOD03"),
            (Modules, "tips.json 的提示數量不合理", "E-MOD05"),
            (Modules, "tips.json 含有空白或過長的提示", "E-MOD05"),
            (Modules, "這個版本不認得模組 a", "E-MOD03"),
            (Modules, "1.0.0: active.json 損毀,改用內建內容", "E-MOD06"),
            (Modules, "沒有模組資料夾", "E-MOD07"),
            (Modules, "版本號不合法", "E-MOD08"),
            (Modules, "缺少簽章清單: x", "E-MOD08"),
            (Modules, "缺少清單簽章: x", "E-MOD08"),
            (Modules, "簽章清單沒有這個版本", "E-MOD08"),
            (Modules, "檔案 a 的雜湊與清單不符", "E-SIG01"),
            (Modules, "套件整體雜湊與清單不符,拒絕安裝", "E-SIG01"),
            (Modules, "需要較新的程式版本", "E-MOD02"),
            (Modules, "套件格式比這個程式支援的更新", "E-MOD02"),
            (Modules, "清單中沒有可用的 a", "E-MOD09"),
            (Modules, "拒絕降級:a v1.0.0 比已安裝的 v2.0.0 舊", "E-MOD10"),
            (Modules, "a v1.0.0 已經安裝", "E-MOD11"),
            (Modules, "無法寫入模組: x", "E-FILE00"),
            (Modules, "無法清除 a: x", "E-FILE00"),
            (Modules, "上一版也無法通過驗證: 缺少檔案 a", "E-MOD12"),
            (Modules, "a 目前不符合自動更新條件,略過", "E-MOD13"),
            (
                Modules,
                "遠端模組清單中的 a 版本比本機已驗證的更舊,拒絕採用",
                "E-MOD04",
            ),
            (Modules, "下載內容大小異常,拒絕處理", "E-SRV01"),
            (Modules, "模組發布站回應 500", "E-NET02"),
            (Ota, "裝置沒有確認收到資料,疑似藍牙連線 MTU 過小", "E-OTA07"),
            (Ota, "藍牙連線 MTU 過小(裝置要求 128)", "E-OTA01"),
            (Ota, "裝置回報空間不足,無法開始寫入新韌體", "E-OTA02"),
            (Ota, "啟動參數格式錯誤(App 端 bug,不應該發生)", "E-OTA03"),
            (Ota, "尚未送出 OTA:START 就收到 END", "E-OTA03"),
            (Ota, "裝置已有進行中的更新,請先等待或中止", "E-OTA04"),
            (
                Ota,
                "實際收到的位元組數與宣告的大小不符,更新已中止",
                "E-OTA05",
            ),
            (Ota, "寫入 flash 失敗,更新已中止", "E-OTA06"),
            (Ota, "裝置太久沒有收到資料,已中止更新;請重試", "E-OTA07"),
            (Ota, "裝置剛更新完,正在確認新韌體;請等幾秒再試", "E-OTA08"),
            (Ota, "裝置回報錯誤:X", "E-OTA10"),
            (Ota, "裝置未連線", "E-BT09"),
            (Share, "無法建立分享:伺服器回應不完整", "E-NET02"),
            (Share, "分享已結束(500)", "E-SHR05"),
            (Share, "無法加入(500)", "E-SHR00"),
            (Share, "無法加入:伺服器網址必須使用 https", "E-NET03"),
            (Share, "無法加入:無效的伺服器網址:x", "E-NET03"),
            (Share, "無法建立分享:live share: body too large", "E-SHR07"),
            (Storage, "無法讀取 Tauri 版資料庫:x", "E-IMP01"),
            (Storage, "無法升級 Tauri 版資料庫副本:x", "E-IMP02"),
            (Storage, "sessions:匯入筆數不符(2 → 1)", "E-IMP03"),
            (Preferences, "偏好檔超過大小上限", "E-PREF01"),
        ] {
            ends(op, raw, code);
        }
    }

    #[test]
    fn the_first_cause_wins_over_an_hresult_from_the_cleanup() {
        let cleanup = "; disconnect cleanup failed: Error { code: HRESULT(0x80000013) }";
        ends(
            Op::Connect,
            &format!("Connect timed out after 10 s{cleanup}"),
            "E-BT03",
        );
        ends(
            Op::Connect,
            "Device not found within scan window; stop_scan failed: x (0x80004005)",
            "E-BT02",
        );
        let cancelled = irms_core::ble_lifecycle::CANCELLED;
        ends(
            Op::Device,
            &format!("{cancelled}; Write timed out after 5 s{cleanup}"),
            "E-BT03",
        );
        // Nothing known about the first cause: the cleanup's code is better than none.
        ends(Op::Connect, &format!("odd{cleanup}"), "0x80000013");
    }

    #[test]
    fn a_corrupt_database_message_names_the_file() {
        let text = describe(Op::Storage, "x.sqlite: file is not a database");
        let shown = with_file(text.clone(), Some(Path::new(r"D:\data\irms.sqlite")));
        assert_eq!(shown, format!("{text}\n檔案:D:\\data\\irms.sqlite"));
        let other = describe(Op::Storage, "database is locked");
        assert_eq!(with_file(other.clone(), Some(Path::new("a"))), other);
        if let Some(base) = std::env::var_os("LOCALAPPDATA") {
            let path = PathBuf::from(base).join("irms").join("irms.sqlite");
            assert!(shown_path(&path).starts_with(r"%LOCALAPPDATA%\"));
        }
    }

    #[test]
    fn the_log_sits_next_to_the_database_and_keeps_one_rotated_copy() {
        let dir = std::env::temp_dir().join(format!("irms-errlog-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = log_file(&dir.join("irms.sqlite"));
        assert_eq!(file, dir.join("irms-errors.log"));
        for i in 0..40 {
            append(&file, 100, &format!("entry {i:02} {}", "x".repeat(20)));
        }
        let old = dir.join("irms-errors.log.1");
        assert!(std::fs::metadata(&file).unwrap().len() <= 100);
        assert!(std::fs::metadata(&old).unwrap().len() <= 100);
        assert!(std::fs::read_to_string(&file).unwrap().contains("entry 39"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_in_memory_run_has_no_log_file() {
        set_database(":memory:");
        assert_eq!(database(), None);
        assert!(log_note().contains("不寫入"));
    }

    #[test]
    fn every_rule_fits_the_banner() {
        for r in RULES {
            clean(&line(r.cause, r.hint, r.code));
        }
    }

    #[test]
    fn phone_wording_never_mentions_a_computer_or_windows() {
        let ops = [
            Op::Connect,
            Op::Device,
            Op::Sensor,
            Op::FirmwareCheck,
            Op::Ota,
            Op::Update,
            Op::Modules,
            Op::Storage,
            Op::Preferences,
            Op::Export,
            Op::Share,
            Op::Telemetry,
        ];
        let mut texts: Vec<String> = RULES
            .iter()
            .map(|r| line(r.cause, r.hint, r.code))
            .collect();
        for op in ops {
            let (code, cause, hint) = op.fallback();
            texts.push(line(cause, hint, code));
            for value in [0x8007_10DF, 0x8007_0005, 0x8000_4005] {
                let (cause, hint) = hresult_text(op, value);
                texts.push(line(cause, hint, "x"));
            }
        }
        for text in texts {
            let phone = for_phone(text);
            for word in ["電腦", "Windows ", "視窗", "Excel"] {
                // The update rule names the installer platform and cannot occur on the phone.
                assert!(
                    !phone.contains(word) || phone.contains("E-UPD01"),
                    "{word} in {phone}"
                );
            }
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
