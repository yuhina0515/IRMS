// Native prototype with an isolated SQLite database and simulated or BLE input.
use chrono::{DateTime, SecondsFormat, Utc};
use error_text::Op;
use irms_core::angle_math::Vec3;
use irms_core::ble::{self, BleHost, BleState};
use irms_core::calibration::{knee_signed, limb_angles, CalibrationProfile};
use irms_core::judge::{
    compute_guidance, compute_metric_zone, AngleLimits, EngineEvent, EngineInput, EnginePhase,
    Guidance, TriggerConfig, TriggerEngine, TriggerType,
};
use irms_core::protocol::{parse_angle_packet, ParsedPacket, RawAngles};
#[cfg(any(target_os = "android", test))]
use irms_core::session_controller::Command;
use irms_core::session_controller::{Effect, SessionFeedback};
use irms_core::slip_monitor::SlipMonitor;
use irms_core::types::{CustomAction, SensorReading};
use pipeline::{Rig, Script};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::fmt::Write;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use store::Store;
use wearing::{Verdict, WearingCheck};
use wizard::Wizard;

mod action_edit;
mod action_ui;
mod error_text;
mod firmware_ui;
mod instance;
mod leg3d;
mod module_ui;
mod outputs;
mod pipeline;
mod platform;
mod preferences;
mod range_ui;
mod share_ui;
mod store;
mod update_ui;
mod wearing;
mod wizard;

slint::include_modules!();

const HZ: f64 = 50.0;
const SAMPLES: usize = 250; // 5 s window
const RULER_MAX: f64 = 160.0;

/// Judging configuration of a stored prescription plus the user's own measured range.
fn action_config(actions: &[CustomAction], index: usize, limits: AngleLimits) -> TriggerConfig {
    let config = match actions.get(index.min(actions.len().saturating_sub(1))) {
        Some(a) => TriggerConfig {
            target_angle: a.target_angle,
            tolerance: a.tolerance,
            hold_time_ms: a.hold_time_ms as f64,
            trigger_type: TriggerType::parse(&a.trigger_type).unwrap_or(TriggerType::JointAngle),
            limits,
        },
        // An empty prescription list cannot be judged; this target is never reached.
        None => TriggerConfig {
            target_angle: 90.0,
            tolerance: 10.0,
            hold_time_ms: 3000.0,
            trigger_type: TriggerType::JointAngle,
            limits,
        },
    };
    config.normalized()
}

fn kind_label(t: TriggerType) -> &'static str {
    match t {
        TriggerType::JointAngle => "關節角度",
        TriggerType::SegmentElevation => "肢段抬高",
        TriggerType::SegmentExtension => "肢段後伸",
    }
}

fn action_item(a: &CustomAction) -> ActionItem {
    let trigger = TriggerType::parse(&a.trigger_type).unwrap_or(TriggerType::JointAngle);
    ActionItem {
        id: a.id.to_string().into(),
        position: 0,
        name: a.name.clone().into(),
        kind: kind_label(trigger).into(),
        target: if trigger == TriggerType::JointAngle {
            format!("{:.0}° ±{:.0}°", a.target_angle, a.tolerance).into()
        } else {
            format!("≥ {:.0}°", a.target_angle).into()
        },
        hold: format!("{:.1} 秒", a.hold_time_ms as f64 / 1000.0).into(),
        note: a.description.clone().unwrap_or_default().into(),
        shown: true,
    }
}

/// History rows from the database, newest first.
fn session_rows(store: &Store) -> rusqlite::Result<Vec<SessionRow>> {
    Ok(session_rows_from(&store.sessions()?))
}
fn session_rows_from(rows: &[irms_core::types::Session]) -> Vec<SessionRow> {
    rows.iter()
        .filter(|x| x.end_time.is_some())
        .map(|x| SessionRow {
            id: x.id.to_string().into(),
            started: store::local_start(x).into(),
            action: x.action_name.clone().unwrap_or_default().into(),
            reps: x.reps_completed as i32,
            duration: store::duration(x).into(),
            demo: x.source == "demo",
            summary: Default::default(),
        })
        .collect()
}

/// Main-metric name and movement verb, as in the app's zh-Hant strings.
fn metric_words(t: TriggerType) -> (&'static str, &'static str) {
    match t {
        TriggerType::JointAngle => ("膝關節夾角", "彎曲"),
        TriggerType::SegmentElevation => ("大腿仰角", "抬高"),
        TriggerType::SegmentExtension => ("大腿後伸", "後伸"),
    }
}

/// Coaching text for a guidance value, worded like the app's zh-Hant strings.
fn guidance_text(g: &Guidance, verb: &str) -> String {
    match *g {
        Guidance::NoData => "等待感測資料…".into(),
        Guidance::Hyperextension { deg } => format!("膝蓋往後伸多了 {deg:.1}°,稍微彎回來就好"),
        Guidance::OverLimit { excess_deg } => format!("超出極限範圍 {excess_deg:.1}°,請立即回落"),
        Guidance::StraightenKnee { excess_deg } => format!("膝蓋再打直 {excess_deg:.1}°"),
        Guidance::Raise { delta_deg } => format!("再{verb} {delta_deg:.1}°"),
        Guidance::Lower { delta_deg } => format!("回降 {delta_deg:.1}° 進入目標區"),
        Guidance::Hold {
            held_sec,
            total_sec,
        } => format!("保持!{held_sec:.1}s / {total_sec:.1}s"),
        Guidance::ReturnToRest { delta_deg } if delta_deg > 0.0 => {
            format!("完成!回到起始位(再回 {delta_deg:.1}°)")
        }
        Guidance::ReturnToRest { .. } => "完成!已回起始位".into(),
    }
}
static FRAME_COUNT: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy)]
struct Receipt {
    monotonic: Instant,
    utc: DateTime<Utc>,
}

impl Receipt {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            utc: Utc::now(),
        }
    }
}

/// Host for `irms_core::ble` (used with `--real-ble`): events go over a channel that the UI
/// timer drains, background work runs on a small tokio runtime, there is no telemetry.
#[derive(Clone)]
struct NativeHost {
    tx: mpsc::Sender<(Receipt, String, Value)>,
    state: Arc<BleState>,
    rt: tokio::runtime::Handle,
    /// Opt-in telemetry; recording is a no-op while it is off.
    telemetry: Arc<irms_core::telemetry::TelemetryState>,
    /// Bumped by every manual connect/disconnect/cancel and when the window closes: an auto-reconnect loop
    /// that started under an older value stops.
    epoch: Arc<AtomicU64>,
}

impl BleHost for NativeHost {
    fn emit_json(&self, event: &str, payload: Value) {
        let _ = self.tx.send((Receipt::now(), event.to_string(), payload));
    }
    fn record(&self, kind: &str, payload: Value) {
        self.telemetry.record(kind, payload);
    }
    fn ble(&self) -> &BleState {
        &self.state
    }
    fn spawn(&self, task: Pin<Box<dyn Future<Output = ()> + Send>>) {
        self.rt.spawn(task);
    }
}

/// Latest values received from a real device.
#[derive(Default)]
struct RealLink {
    last: Option<Instant>,
    fault: Option<String>,
    connect_error: String,
    /// "連線中斷,自動重新連線中(n/m)" while the auto-reconnect loop runs.
    reconnect_note: String,
}

/// Whether the app is, or was, off the screen (Android only; the desktop never leaves).
#[derive(Default)]
struct Away {
    stopped: bool,
    resumed: Option<Instant>,
}

impl Away {
    #[cfg(any(target_os = "android", test))]
    fn leave(&mut self) {
        self.stopped = true;
    }
    #[cfg(any(target_os = "android", test))]
    fn come_back(&mut self) {
        self.stopped = false;
        self.resumed = Some(Instant::now());
    }
    /// An event raised at `at` belongs to the time away, even if it is only handled afterwards.
    fn covers(&self, at: Instant) -> bool {
        self.stopped || self.resumed.is_some_and(|resumed| at <= resumed)
    }
}

struct Sim {
    away: Away,
    preferences: Option<preferences::PreferenceStore>,
    feedback_clock: Instant,
    feedback: SessionFeedback,
    outputs: Option<outputs::Outputs>,
    connection_generation: Option<u64>,
    voice_enabled: bool,
    closing: bool,
    disconnecting: bool,
    t: f64,
    buf: Vec<f64>,
    running: bool,
    hold: f64,
    reps: u32,
    engine: TriggerEngine,
    alarm: bool,
    last_knee: f64,
    last_thigh: f64,
    /// Out-of-plane tilt of each calibrated segment (thigh: hip abduction/adduction; shin: sideways
    /// lean of the shin). 0 without a calibration.
    last_thigh_roll: f64,
    last_shin_roll: f64,
    // Frozen when the session row is created.
    cfg: Option<TriggerConfig>,
    session_started: Instant,
    /// Simulated sensors and what the simulated wearer is doing.
    rig: Rig,
    script: Script,
    wizard: Wizard,
    /// Pre-session wearing check in progress (real device only).
    wearing: Option<WearingCheck>,
    telemetry: Arc<irms_core::telemetry::TelemetryState>,
    /// Result of the calibration wizard; without it only the device's own Euler angles are shown.
    profile: Option<CalibrationProfile>,
    slip: SlipMonitor,
    /// The slip monitor reported that the shin sensor moved during this session.
    mount_shift: bool,
    /// The shift was corrected automatically (axis drift in degrees, the last correction).
    slip_corrected: Option<f64>,
    slip_injected: bool,
    session_s: f64,
    store: Store,
    actions: Vec<CustomAction>,
}

impl Sim {
    fn new(store: Store, actions: Vec<CustomAction>) -> Self {
        Self {
            preferences: None,
            feedback_clock: Instant::now(),
            feedback: SessionFeedback::default(),
            outputs: None,
            connection_generation: None,
            voice_enabled: true,
            away: Away::default(),
            closing: false,
            disconnecting: false,
            t: 0.0,
            buf: vec![0.0; SAMPLES],
            running: false,
            hold: 0.0,
            reps: 0,
            engine: TriggerEngine::new(),
            alarm: false,
            last_knee: 0.0,
            last_thigh: 0.0,
            last_thigh_roll: 0.0,
            last_shin_roll: 0.0,
            session_started: Instant::now(),
            cfg: None,
            rig: Rig::new(),
            script: Script::Exercise,
            wizard: Wizard::new(None),
            wearing: None,
            telemetry: Arc::new(irms_core::telemetry::TelemetryState::default()),
            profile: None,
            slip: SlipMonitor::new(None),
            mount_shift: false,
            slip_corrected: None,
            slip_injected: false,
            session_s: 0.0,
            store,
            actions,
        }
    }

    /// Effects 在同一條宿主路徑送出，測試可直接檢查核心 effects 而不啟動硬體。
    fn emit(&mut self, effects: Vec<Effect>) {
        self.alarm = self.feedback.alarm_active;
        if let Some(outputs) = &self.outputs {
            outputs.dispatch(effects, self.connection_generation, self.voice_enabled);
        }
    }
}

fn chart_path(buf: &[f64], w: f64, h: f64) -> String {
    let mut s = String::with_capacity(buf.len() * 12);
    for (i, a) in buf.iter().enumerate() {
        let x = i as f64 / (SAMPLES - 1) as f64 * w;
        let y = h - (a.clamp(0.0, 160.0) / 160.0) * h;
        let _ = write!(s, "{}{x:.1} {y:.1} ", if i == 0 { "M " } else { "L " });
    }
    s
}

/// Side view facing right, in the 300 x 300 stage: the thigh swings from the hip by the thigh
/// pitch (positive = forward), the shin folds back from it by the knee flexion, plus a short foot.
/// The figure is shifted, never reshaped, to stay on the stage at any angle (a unit lying on a desk
/// reads far outside the walking range). Returns the path, hip and knee (for the markers and label).
fn limb_path(knee_deg: f64, thigh_deg: f64) -> (String, (f64, f64), (f64, f64)) {
    let (hx, hy, l) = (110.0, 40.0, 95.0);
    let t = thigh_deg.to_radians();
    let (kx, ky) = (hx + l * t.sin(), hy + l * t.cos());
    let f = (thigh_deg - knee_deg).to_radians();
    let (ax, ay) = (kx + l * f.sin(), ky + l * f.cos());
    let (fx, fy) = (ax + 30.0 * f.cos(), ay - 30.0 * f.sin());
    // The whole leg is at most 220 long, so a shift is always enough inside 20..=280.
    let shift = |v: [f64; 4]| {
        let lo = v.into_iter().fold(f64::INFINITY, f64::min);
        let hi = v.into_iter().fold(f64::NEG_INFINITY, f64::max);
        (20.0 - lo).max(0.0) + (280.0 - hi).min(0.0)
    };
    let (dx, dy) = (shift([hx, kx, ax, fx]), shift([hy, ky, ay, fy]));
    let (hx, kx, ax, fx) = (hx + dx, kx + dx, ax + dx, fx + dx);
    let (hy, ky, ay, fy) = (hy + dy, ky + dy, ay + dy, fy + dy);
    (
        format!("M {hx:.1} {hy:.1} L {kx:.1} {ky:.1} L {ax:.1} {ay:.1} L {fx:.1} {fy:.1}"),
        (hx, hy),
        (kx, ky),
    )
}

/// Out-of-plane tilt of each calibrated segment, signed so that outward (away from the body) is
/// positive on either leg: the raw roll reads positive outward on the left leg and negative on the
/// right (`profile.roll_sign`, from `solve_profile`). 0 for a missing thigh frame.
fn outward_rolls(p: &irms_core::calibration::CalibrationProfile, tv: Vec3, sv: Vec3) -> (f64, f64) {
    let sign = |s: Option<i8>| f64::from(s.unwrap_or(1));
    (
        p.limbs
            .thigh
            .as_ref()
            .map_or(0.0, |f| limb_angles(f, tv).roll * sign(p.roll_sign.thigh)),
        limb_angles(&p.limbs.shin, sv).roll * sign(p.roll_sign.shin),
    )
}

/// Pose view colors from the active theme. In the target zone the whole leg turns "good".
fn pose_palette(ui: &MainWindow, in_zone: bool, fault: bool) -> leg3d::Palette {
    let theme = ui.global::<Theme>();
    let rgb = |c: slint::Color| (c.red(), c.green(), c.blue());
    let mix = |a: leg3d::Rgb, b: leg3d::Rgb, t: f64| {
        let m = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * t).round() as u8;
        (m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
    };
    let (dim, surface) = (rgb(theme.get_dim()), rgb(theme.get_surface()));
    let (accent, good) = (rgb(theme.get_accent()), rgb(theme.get_good()));
    // Neutral limbs outside the zone, so turning "good" is unmistakable in every theme.
    let limb = if in_zone {
        good
    } else {
        mix(dim, surface, 0.2)
    };
    leg3d::Palette {
        grid: rgb(theme.get_border()),
        thigh: limb,
        shin: mix(limb, surface, 0.22),
        joint: mix(dim, surface, 0.15),
        knee: if fault {
            rgb(theme.get_danger())
        } else if in_zone {
            good
        } else {
            accent
        },
    }
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

/// The whole program; `main.rs` (desktop) and `platform::android_main` call it.
pub fn run() -> Result<(), slint::PlatformError> {
    // 預設資料庫只允許一個執行個體；第二次啟動會把已開啟的視窗帶到前景。指定 --db 的是獨立資料庫。
    let _single = if platform::args().iter().any(|a| a == "--db") {
        None
    } else {
        match instance::acquire(&format!(
            "IRMS v{} · Native Beta",
            env!("CARGO_PKG_VERSION")
        )) {
            instance::Outcome::Second => return Ok(()),
            instance::Outcome::First(guard) => guard,
        }
    };
    // 安裝後預設採用已驗證的軟體渲染；保留環境變數供開發者切換後端。
    // Android has a single backend, set up before this function runs (platform.rs).
    #[cfg(not(target_os = "android"))]
    if std::env::var_os("SLINT_BACKEND").is_none() {
        slint::BackendSelector::new()
            .backend_name("winit".into())
            .renderer_name("software".into())
            .select()?;
    }
    let ui = MainWindow::new()?;
    ui.set_release_version(env!("CARGO_PKG_VERSION").into());
    let app = ui.global::<App>();
    app.set_release_version(env!("CARGO_PKG_VERSION").into());
    let live = ui.global::<Live>();
    let theme = ui.global::<Theme>();

    // Prototype switches, mainly for snapshots: --night, --view N, --settings-tab N,
    // --simulate (simulator instead of the real device), --connected, --calibrated, --mobility-demo, --wizard, --wizard-preset N, --run, --pose N, --search <text>, --db <path>, --action N, --inject-fault, --inject-slip S, --log, --snapshot-after S,
    // --snapshot <png>.
    let args = platform::args();
    let has = |n: &str| args.iter().any(|a| a == n);
    let int = |n: &str| arg_value(&args, n).and_then(|v| v.parse::<i32>().ok());
    let log = has("--log");
    if let Some(size) = arg_value(&args, "--window-size") {
        if let Some((width, height)) = size
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        {
            ui.window().set_size(slint::PhysicalSize::new(
                width.clamp(1024, 3840),
                height.clamp(680, 2160),
            ));
        }
    }
    app.set_view(int("--view").unwrap_or(0).clamp(0, 4));
    app.set_settings_tab(int("--settings-tab").unwrap_or(0).clamp(0, 5));
    let autorun = has("--run");
    let inject_fault = has("--inject-fault"); // 2 s of ERR:1 every 12 s
                                              // Real device BLE is the default. The simulator runs only when asked for: --simulate or any
                                              // simulator startup option. --real-ble stays as an explicit alias for the default.
    let simulator_flags = [
        "--simulate",
        "--connected",
        "--calibrated",
        "--run",
        "--inject-fault",
        "--inject-slip",
        "--mobility-demo",
    ];
    let wants_simulator = simulator_flags.iter().any(|flag| has(flag));
    if has("--real-ble") && wants_simulator {
        return Err(slint::PlatformError::Other(
            "Real BLE cannot use simulator startup options".into(),
        ));
    }
    let real_mode_flag = !wants_simulator;
    app.set_device_mode(real_mode_flag);
    // --real-ble: the connect button scans for a real IRMS device through irms_core::ble
    // instead of starting the simulator.
    let runtime = platform::runtime_builder()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");
    let (ble_tx, ble_rx) = mpsc::channel();
    // Telemetry is opt-in and off at every launch; the uploader idles until it is turned on.
    let telemetry = Arc::new(irms_core::telemetry::TelemetryState::default());
    irms_core::telemetry::spawn_uploader(
        telemetry.clone(),
        runtime.handle(),
        env!("CARGO_PKG_VERSION").into(),
    );
    let sharing = Rc::new(RefCell::new(share_ui::Sharing::new(
        telemetry.clone(),
        runtime.handle(),
        arg_value(&args, "--telemetry-endpoint")
            .unwrap_or_else(|| share_ui::DEFAULT_ENDPOINT.into()),
    )));
    let host = real_mode_flag.then(|| NativeHost {
        tx: ble_tx.clone(),
        state: Arc::new(BleState::default()),
        rt: runtime.handle().clone(),
        telemetry: telemetry.clone(),
        epoch: Arc::new(AtomicU64::new(0)),
    });
    let real = Rc::new(RefCell::new(RealLink::default()));
    if has("--connected") || autorun {
        app.set_conn(2);
    }
    let precalibrate = has("--calibrated") || autorun;
    // Seconds into a session after which the simulated shin sensor turns on the leg.
    let inject_slip = int("--inject-slip").map(f64::from);
    app.set_wizard_open(has("--wizard"));
    // Prescriptions, sessions and the personal range live in the prototype's own database (--db <path>,
    // or :memory: to keep nothing). It is never the Tauri app's database.
    let db_error = |e: rusqlite::Error| slint::PlatformError::Other(e.to_string());
    let mut store = match Store::open(arg_value(&args, "--db")) {
        Ok(store) => store,
        Err(error) => {
            // The log goes next to the database, except next to the Tauri app's, which stays untouched.
            if !error.contains("requires a separate database") {
                let path = arg_value(&args, "--db")
                    .or_else(|| store::default_path().map(|p| p.display().to_string()));
                if let Some(path) = path {
                    error_text::set_database(&path);
                }
            }
            storage_error(&ui, error);
            return ui.run();
        }
    };
    error_text::set_database(&store.location);
    app.set_error_log_note(error_text::log_note().into());
    // First launch after the update from the Tauri app: bring its records over (default store only).
    let mut import_notice = String::new();
    if arg_value(&args, "--db").is_none() {
        if let Some(source) = store::tauri_db_path() {
            match store.import_tauri(&source) {
                Ok(Some(r)) => {
                    import_notice = format!(
                        "已從 Tauri 版匯入:{} 場療程、{} 筆讀數、{} 個動作處方、{} 筆活動度。Tauri 版的資料沒有被更動。",
                        r.sessions, r.readings, r.actions, r.mobility
                    );
                }
                Ok(None) => {}
                Err(e) => app.set_storage_error(
                    format!(
                        "匯入 Tauri 版資料失敗(原生資料庫未被更動):{}",
                        error_text::report(Op::Storage, &e)
                    )
                    .into(),
                ),
            }
        }
    }
    app.set_import_notice(import_notice.into());
    if log {
        println!("database: {}", store.location);
    }
    let db_location = store.location.clone();
    let stored_actions = store.actions().map_err(db_error)?;
    let mut preferences = preferences::PreferenceStore::open(&store.location);
    let saved = preferences.loaded.clone();
    // --day / --night override the saved choice (including following Windows) for this run only.
    theme.set_follow_system(!has("--day") && !has("--night") && saved.follow_system);
    theme.set_manual_night(!has("--day") && (has("--night") || saved.night));
    app.set_pose_view(int("--pose").unwrap_or(saved.pose).clamp(0, 2));
    app.set_voice_enabled(if has("--no-voice") {
        false
    } else {
        has("--voice") || saved.voice_enabled
    });
    app.set_preferences_status(preferences.status.clone().into());
    let restored = action_edit::selected_index(&stored_actions, saved.action_id.as_deref())
        .map_or(-1, |i| i as i32);
    let picked = int("--action")
        .map(|i| i.clamp(0, (stored_actions.len() as i32 - 1).max(0)))
        .unwrap_or(restored);
    app.set_action_index(if stored_actions.is_empty() {
        -1
    } else {
        picked
    });
    if let Some(action) = stored_actions.get(picked.max(0) as usize) {
        app.set_active_action_id(action.id.to_string().into());
    }
    preferences.start_run(preference_snapshot(&ui), int("--action").is_none());
    range_ui::refresh(&app, &store).map_err(slint::PlatformError::Other)?;

    // `shown` follows the search box.
    let actions = Rc::new(VecModel::from(
        stored_actions.iter().map(action_item).collect::<Vec<_>>(),
    ));
    app.set_actions(ModelRc::from(actions.clone()));
    let sessions = Rc::new(VecModel::from(session_rows(&store).map_err(db_error)?));
    app.set_sessions(ModelRc::from(sessions.clone()));

    let sim = Rc::new(RefCell::new(Sim::new(store, stored_actions)));
    sim.borrow_mut().telemetry = telemetry.clone();
    {
        // The calibration in force survives a restart; it is replaced only by applying a new one.
        let mut s = sim.borrow_mut();
        if let Some(profile) = s.store.active_profile() {
            s.slip = SlipMonitor::new(Some(profile.limbs.shin.hinge));
            s.profile = Some(profile);
            s.wizard = Wizard::new(s.profile.clone());
            app.set_calibrated(true);
        }
    }
    if has("--mobility-demo") {
        // Same wizard logic as the window on scripted movements, applied through the real store.
        let mut s = sim.borrow_mut();
        let cfg = action_config(&s.actions, 0, AngleLimits::default());
        match pipeline::run_preset(&s.rig, &cfg, irms_core::calibration_flow::Preset::Mobility) {
            Ok(w) => {
                let at = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
                if let Some(a) = w.apply(&at) {
                    match s.store.apply_calibration(&a.profile, a.mobility.as_ref()) {
                        Ok(_) => {
                            s.slip = SlipMonitor::new(Some(a.profile.limbs.shin.hinge));
                            s.profile = Some(a.profile);
                            app.set_calibrated(true);
                        }
                        Err(e) => println!("mobility demo could not store: {e}"),
                    }
                }
            }
            Err(e) => println!("mobility demo failed: {e}"),
        }
    }
    if let Some(i) = int("--wizard-preset") {
        sim.borrow_mut().wizard.set_preset(i);
    }
    refresh_mobility(&ui, &sim.borrow().store);
    action_ui::wire(&ui, sim.clone(), actions.clone(), sessions.clone());
    if let Some(q) = arg_value(&args, "--search") {
        app.set_search(q.clone().into());
        app.invoke_search_edited(q.into());
    }
    sim.borrow_mut().preferences = Some(preferences);
    wire_preferences(&ui, sim.clone());
    if has("--new-action") {
        app.invoke_new_action();
    }
    if let Some(id) = arg_value(&args, "--edit-action") {
        app.invoke_edit_action(id.into());
    }
    {
        let mut s = sim.borrow_mut();
        s.voice_enabled = app.get_voice_enabled();
        s.outputs = Some(outputs::Outputs::new(
            host.clone(),
            runtime.handle(),
            ble_tx.clone(),
        ));
    }
    {
        let sim = sim.clone();
        live.on_silence_alarm(move || {
            let mut s = sim.borrow_mut();
            let now = s.feedback_clock.elapsed().as_secs_f64() * 1000.0;
            let effects = s.feedback.silence(now);
            s.emit(effects);
        });
    }

    {
        let sim = sim.clone();
        let sessions = sessions.clone();
        let ui_w = ui.as_weak();
        app.on_request_review(move |row| {
            let (Some(ui), Some(target)) = (ui_w.upgrade(), sessions.row_data(row as usize)) else {
                return;
            };
            let s = sim.borrow();
            let text = match s.store.sessions() {
                Ok(rows) => rows
                    .iter()
                    .find(|x| Some(x.id) == target.id.parse().ok())
                    .map_or_else(|| "找不到這場療程".into(), |x| s.store.review(x)),
                Err(e) => format!(
                    "讀取失敗：{}",
                    error_text::report(Op::Storage, &e.to_string())
                ),
            };
            ui.global::<App>().set_review_summary(text.into());
            ui.global::<App>().set_export_notice("".into());
        });
    }
    {
        // 匯出完整讀數為 CSV：檔案位置由使用者在系統對話框選擇，取消不寫任何東西。
        let sim = sim.clone();
        let sessions = sessions.clone();
        let ui_w = ui.as_weak();
        app.on_export_session(move |row| {
            let (Some(ui), Some(target)) = (ui_w.upgrade(), sessions.row_data(row.max(0) as usize))
            else {
                return;
            };
            let s = sim.borrow();
            // The Android picker takes the app off the screen, which ends a session and releases
            // the device: refuse while anything would be cut off.
            if cfg!(target_os = "android") && export_would_interrupt(&ui, &s) {
                ui.global::<App>()
                    .set_export_notice(EXPORT_BUSY_NOTICE.into());
                return;
            }
            let notice = match s.store.sessions() {
                Ok(rows) => match rows.iter().find(|x| Some(x.id) == target.id.parse().ok()) {
                    None => "找不到這場療程".to_string(),
                    Some(session) => match s.store.export_csv(session) {
                        Err(e) => format!("匯出失敗:{}", error_text::report(Op::Export, &e)),
                        Ok((name, text)) => save_export(&name, text),
                    },
                },
                Err(e) => format!(
                    "讀取失敗:{}",
                    error_text::report(Op::Storage, &e.to_string())
                ),
            };
            ui.global::<App>().set_export_notice(notice.into());
        });
    }
    range_ui::wire(&ui, sim.clone());
    if precalibrate {
        // Same wizard logic as the window, on scripted movements: no faked profile.
        let mut s = sim.borrow_mut();
        let cfg = action_config(
            &s.actions,
            app.get_action_index().max(0) as usize,
            AngleLimits::default(),
        );
        match pipeline::auto_calibrate(&s.rig, &cfg) {
            Ok(profile) => {
                s.slip = SlipMonitor::new(Some(profile.limbs.shin.hinge));
                s.profile = Some(profile);
                app.set_calibrated(true);
            }
            Err(e) => println!("calibration on the simulated rig failed: {e}"),
        }
        if autorun {
            start_session(&ui, &mut s, true);
        }
    }
    let started = Instant::now();
    wire_wizard(&ui, sim.clone(), started);
    share_ui::wire(&ui, sharing.clone());
    let firmware = firmware_ui::FirmwareCheck::default();
    firmware_ui::wire(
        &ui,
        firmware.clone(),
        runtime.handle().clone(),
        host.as_ref().map(|h| h.state.clone()),
    );
    // Program updates: only for a normal run (default database, real device mode). A developer run
    // (custom database, simulator, snapshots) must never replace the installed app.
    let content_updates_allowed = real_mode_flag
        && arg_value(&args, "--db").is_none()
        && !has("--snapshot")
        && !has("--no-update")
        && std::env::var_os("IRMS_NO_AUTOUPDATE").is_none();
    // The self-updater installs a Windows installer; Android builds are replaced by hand.
    let updates_allowed = content_updates_allowed && cfg!(not(target_os = "android"));
    // Content packs (session tips): installed ones live next to the database, so a custom --db keeps
    // its own set. An in-memory run keeps nothing and always shows the built-in content.
    let modules = {
        let root = module_ui::modules_root(&db_location);
        let builtin_tips: Vec<String> = app.get_tips().iter().map(|t| t.to_string()).collect();
        module_ui::Modules::new(
            irms_core::modules::Registry::new(root, env!("CARGO_PKG_VERSION")),
            builtin_tips,
            content_updates_allowed,
        )
    };
    module_ui::wire(&ui, modules.clone(), runtime.handle().clone());
    modules.sync(&app);
    let updater = update_ui::Updater::new(updates_allowed);
    update_ui::wire(&ui, updater.clone(), runtime.handle().clone());
    {
        let updater = updater.clone();
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        let firmware = firmware.clone();
        app.on_update_install(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            // The installer ends the app by force, which would cut a firmware transfer.
            if update_idle(&ui, &sim.borrow()) && !firmware.active() {
                updater.install();
            } else {
                ui.global::<App>()
                    .set_update_status("請先結束進行中的療程或對話框,再安裝".into());
            }
        });
    }
    app.set_auto_update(saved.auto_update);
    app.set_auto_modules(saved.auto_modules);
    {
        let firmware = firmware.clone();
        let sim = sim.clone();
        let host = host.clone();
        let rt = runtime.handle().clone();
        let ui_w = ui.as_weak();
        app.on_firmware_install(move || {
            let (Some(ui), Some(host)) = (ui_w.upgrade(), host.clone()) else {
                return;
            };
            if ui.global::<App>().get_conn() == 2 && update_idle(&ui, &sim.borrow()) {
                firmware.start_install(host, &rt);
            }
        });
    }
    let update_rt = runtime.handle().clone();
    {
        // Test switches for the share path without clicking: --telemetry-on, --share-host, --share-join CODE, --firmware-check.
        let s = sharing.borrow();
        if has("--telemetry-on") || saved.telemetry_on {
            if let Err(e) = s
                .telemetry
                .configure(true, &s.endpoint, env!("CARGO_PKG_VERSION"))
            {
                println!("telemetry refused: {e}");
            }
        }
        if let Some(code) = arg_value(&args, "--share-join") {
            s.viewer
                .join(s.endpoint.clone(), &code, "IRMS 原生版".into());
        }
    }
    if has("--firmware-check") {
        app.invoke_firmware_check();
    }
    if let Some(i) = int("--tools-tab") {
        app.set_tools_tab(i);
    }
    wire_wearing(&ui, sim.clone(), started);

    // Frame counter (GL renderers only), shown in the dock and in --log output.
    let notifier = ui.window().set_rendering_notifier(move |state, _| {
        if matches!(state, slint::RenderingState::AfterRendering) {
            FRAME_COUNT.fetch_add(1, Ordering::Relaxed);
        }
    });
    if log {
        println!("rendering notifier: {notifier:?}");
    }

    // Simulated connection: disconnected -> connecting (1.2 s) -> connected; click again to disconnect.
    let connect_timer = Rc::new(Timer::default());
    {
        let ui_w = ui.as_weak();
        let sim = sim.clone();
        let sessions = sessions.clone();
        let connect_timer = connect_timer.clone();
        let host = host.clone();
        let real = real.clone();
        let firmware = firmware.clone();
        app.on_request_connect(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let app = ui.global::<App>();
            if sim.borrow().closing || sim.borrow().disconnecting {
                return;
            }
            // Dropping the link would cut the transfer; the firmware page offers a real abort.
            // Only while linked: after a failed restart the owner must still be able to connect.
            if firmware.active() && app.get_conn() == 2 {
                app.set_feedback_error(OTA_BUSY_NOTICE.into());
                return;
            }
            if let Some(host) = &host {
                // Any manual action ends an auto-reconnect that is still running.
                host.epoch.fetch_add(1, Ordering::SeqCst);
                // Real device: the result and every later state change arrive as events.
                let h = host.clone();
                if app.get_conn() == 2 {
                    let mut s = sim.borrow_mut();
                    finish_session_with_notice(&ui, &mut s, &sessions, false);
                    let effects = s.feedback.stop();
                    s.emit(effects);
                    s.disconnecting = true;
                    app.set_session_locked(true);
                    app.set_disconnecting(true);
                    if let Some(outputs) = &s.outputs {
                        outputs.disconnect(s.connection_generation, false);
                    }
                } else if app.get_conn() == 0 {
                    app.set_conn(1);
                    real.borrow_mut().connect_error.clear();
                    spawn_connect(&h);
                } else if app.get_conn() == 1 {
                    // Cancel an attempt that is still waiting: a Windows BLE step can hang for good, and
                    // without this the window stays on "連線中" with a dead button.
                    app.set_conn(0);
                    real.borrow_mut().connect_error.clear();
                    host.rt.spawn(async move {
                        let _ = ble::ble_disconnect(&h, &h.state).await;
                    });
                }
                return;
            }
            if app.get_conn() == 2 {
                finish_session(&ui, &mut sim.borrow_mut(), &sessions);
                app.set_conn(0);
            } else if app.get_conn() == 0 {
                app.set_conn(1);
                let ui_w = ui.as_weak();
                connect_timer.start(
                    TimerMode::SingleShot,
                    Duration::from_millis(1200),
                    move || {
                        if let Some(ui) = ui_w.upgrade() {
                            ui.global::<App>().set_conn(2);
                        }
                    },
                );
            }
        });
    }
    {
        let ui_w = ui.as_weak();
        let sim = sim.clone();
        let sessions = sessions.clone();
        live.on_toggle_run(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut s = sim.borrow_mut();
            if s.store.active() {
                finish_session(&ui, &mut s, &sessions);
            } else if real_mode_flag && s.wearing.is_none() && session_can_start(&ui, &s, false) {
                // A real device is checked against the stored reference first; the simulator is not.
                if let Some(profile) = s.profile.clone() {
                    s.wearing = Some(WearingCheck::new(profile));
                    ui.global::<App>().set_wearing_open(true);
                }
            } else if s.wearing.is_none() {
                start_session(&ui, &mut s, !real_mode_flag);
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let sim = sim.clone();
        let sessions = sessions.clone();
        let close_epoch = host.as_ref().map(|h| h.epoch.clone());
        let firmware = firmware.clone();
        ui.window().on_close_requested(move || {
            if firmware.active() {
                if let Some(ui) = ui_w.upgrade() {
                    ui.global::<App>()
                        .set_feedback_error(OTA_BUSY_NOTICE.into());
                }
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            if let Some(epoch) = &close_epoch {
                epoch.fetch_add(1, Ordering::SeqCst);
            }
            if let Some(ui) = ui_w.upgrade() {
                let mut s = sim.borrow_mut();
                if s.closing {
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
                persist_preferences(&ui, &mut s, true);
                ui.global::<App>().set_editor_open(false);
                ui.global::<App>().set_confirmation_open(false);
                if s.store.active() && !finish_session(&ui, &mut s, &sessions) {
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
                if real_mode_flag {
                    s.closing = true;
                    let effects = s.feedback.stop();
                    s.emit(effects);
                    ui.global::<App>().set_closing(true);
                    ui.global::<App>().set_session_locked(true);
                    if let Some(outputs) = &s.outputs {
                        outputs.disconnect(s.connection_generation, true);
                    }
                    return slint::CloseRequestResponse::KeepWindowShown;
                }
            }
            slint::CloseRequestResponse::HideWindow
        });
    }

    // --snapshot <png>: save the renderer's own frame after 3 s (separates "not drawn" from "not shown").
    let snap_timer = Timer::default();
    if let Some(path) = arg_value(&args, "--snapshot") {
        let ui_w = ui.as_weak();
        let after = int("--snapshot-after").unwrap_or(3).max(1) as u64;
        snap_timer.start(
            TimerMode::SingleShot,
            Duration::from_secs(after),
            move || {
                let Some(ui) = ui_w.upgrade() else { return };
                match ui.window().take_snapshot() {
                    Ok(buf) => {
                        let r = image::save_buffer(
                            &path,
                            buf.as_bytes(),
                            buf.width(),
                            buf.height(),
                            image::ColorType::Rgba8,
                        );
                        println!("snapshot {}x{}: {r:?}", buf.width(), buf.height());
                    }
                    Err(e) => println!("snapshot failed: {e}"),
                }
            },
        );
    }

    let mut last_frames = 0u32;
    let mut last_report = Instant::now();
    // --share-host waits until telemetry has delivered something: the collector only shares a run that is ingesting.
    let mut share_host_pending = has("--share-host");
    let mut last_tick = Instant::now();
    let mut ticks = 0u32;

    let real_mode = host.is_some();
    let reconnect_host = host.clone();
    let ui_w = ui.as_weak();
    // The software renderer only presents changed regions, so pixels the window surface lost stay
    // blank: black after restore from minimized, white where the window was off screen. Repaint it
    // whole after either; see `repaint-nudge` in app.slint.
    let mut was_minimized = false;
    let mut last_position = ui.window().position();
    let mut repaint_nudges = 0u8;
    // 3D pose: the shown angles ease toward the latest ones; redrawn only when the picture changes.
    let mut eased = [0.0_f64; 4];
    let mut drawn: Option<(leg3d::Scene, u32)> = None;

    #[cfg(target_os = "android")]
    let (last_sim, last_sessions, last_host) = (sim.clone(), sessions.clone(), host.clone());
    // Set when stop already waited for the device, so that exit does not wait a second time.
    #[cfg(target_os = "android")]
    let released_by_stop = Rc::new(std::cell::Cell::new(false));
    // Stop and exit handling (Android never sends close-requested).
    #[cfg(target_os = "android")]
    {
        // Left by a stop after which the process did not survive.
        if let Some(text) = platform::take_stop_notice() {
            ui.set_stop_notice(text.into());
        }
        let (ui_w, sim, sessions, host) =
            (ui.as_weak(), sim.clone(), sessions.clone(), host.clone());
        let (connect_timer, released_by_stop) = (connect_timer.clone(), released_by_stop.clone());
        platform::on_lifecycle(move |event| match event {
            platform::Lifecycle::Stopped => {
                let Some(ui) = ui_w.upgrade() else { return };
                let app = ui.global::<App>();
                let mut s = sim.borrow_mut();
                persist_preferences(&ui, &mut s, true);
                s.away.leave();
                let stopped = interrupt_for_stop(&ui, &mut s, &sessions);
                if stopped == Interrupted::default() {
                    return;
                }
                // Written first: the process can end while the device is still answering.
                let unconfirmed = s.connection_generation.map(|_| false);
                platform::keep_stop_notice(&stop_notice(&stopped, unconfirmed));
                let released = release_device(host.as_ref(), &s);
                released_by_stop.set(host.is_some());
                // Show the link as gone now; the device's own events follow.
                connect_timer.stop();
                app.set_conn(0);
                let text = stop_notice(&stopped, released);
                platform::keep_stop_notice(&text);
                ui.set_stop_notice(text.into());
            }
            // The process survived, so the notice is already on screen.
            platform::Lifecycle::Resumed => {
                sim.borrow_mut().away.come_back();
                released_by_stop.set(false);
                platform::take_stop_notice();
            }
        });
    }
    let timer = Timer::default();
    timer.start(
        TimerMode::Repeated,
        Duration::from_millis((1000.0 / HZ) as u64),
        move || {
            let Some(ui) = ui_w.upgrade() else { return };
            #[cfg(target_os = "android")]
            if let Some(result) = platform::take_export_result() {
                let text = export_result_text(&result);
                let app = ui.global::<App>();
                // Without an open record (the app was restarted behind the picker) the top banner
                // is the only place that shows it. A stop warning already there stays.
                if app.get_view() != 2 || app.get_review() < 0 {
                    let warning = ui.get_stop_notice();
                    let banner = if warning.is_empty() {
                        text.clone()
                    } else {
                        format!("{warning}
{text}")
                    };
                    ui.set_stop_notice(banner.into());
                }
                app.set_export_notice(text.into());
            }
            let minimized = ui.window().is_minimized();
            let position = ui.window().position();
            if !minimized && (was_minimized || position != last_position) {
                repaint_nudges = 6;
            }
            was_minimized = minimized;
            last_position = position;
            if repaint_nudges > 0 && !minimized {
                repaint_nudges -= 1;
                ui.set_repaint_nudge(!ui.get_repaint_nudge());
            }
            let app = ui.global::<App>();
            let live = ui.global::<Live>();
            let mut s = sim.borrow_mut();
            // Real elapsed time, not a nominal 1/HZ: the UI timer does not fire at exactly 50 Hz.
            let dt = last_tick.elapsed().as_secs_f64().min(0.25);
            last_tick = Instant::now();
            s.t += dt;
            persist_preferences(&ui, &mut s, false);
            if s.voice_enabled != app.get_voice_enabled() {
                s.voice_enabled = app.get_voice_enabled();
                if !s.voice_enabled {
                    s.emit(vec![Effect::StopSpeech]);
                }
            }
            ticks += 1;
            let lim = |v: i32| (v >= 0).then_some(f64::from(v));
            let limits = AngleLimits {
                comfort: lim(app.get_comfort()),
                limit: lim(app.get_limit()),
            };
            let cfg = s.cfg.unwrap_or_else(|| {
                action_config(&s.actions, app.get_action_index().max(0) as usize, limits)
            });
            let limits = cfg.limits;
            updater.tick(
                &update_rt,
                app.get_auto_update(),
                update_idle(&ui, &s) && !firmware.active() && !share_hosting(&sharing),
            );
            modules.tick(
                &update_rt,
                app.get_auto_modules(),
                update_idle(&ui, &s) && !firmware.active() && !share_hosting(&sharing),
            );
            app.set_firmware_can_install(
                firmware.offer_available() && app.get_conn() == 2 && update_idle(&ui, &s),
            );
            let wizard_open = app.get_wizard_open();
            let mut link = real.borrow_mut();
            while let Ok((receipt, event, payload)) = ble_rx.try_recv() {
                match event.as_str() {
                    "ble:connection" => {
                        let up = payload["connected"].as_bool().unwrap_or(false);
                        let was_running = s.running;
                        if !up {
                            if s.running {
                                finish_session_with_notice(&ui, &mut s, &sessions, false);
                            }
                            s.wizard = Wizard::new(s.profile.clone());
                            s.wearing = None;
                            app.set_wearing_open(false);
                            app.set_wizard_open(false);
                        }
                        if up {
                            s.connection_generation = payload["generation"].as_u64();
                            app.set_device_name(
                                payload["deviceName"].as_str().unwrap_or("IRMS 裝置").into(),
                            );
                            app.set_feedback_error("".into());
                            let effects = s.feedback.connected();
                            s.emit(effects);
                        } else {
                            s.connection_generation = None;
                            let mut effects = s.feedback.disconnected();
                            if !was_running {
                                effects.retain(|e| !matches!(e, Effect::Speak(_)));
                            }
                            s.emit(effects);
                        }
                        *link = RealLink::default();
                        app.set_conn(if up { 2 } else { 0 });
                        if !up
                            && should_auto_reconnect(
                                payload["reason"].as_str(),
                                s.disconnecting,
                                s.closing,
                                s.away.covers(receipt.monotonic),
                            )
                        {
                            if let Some(h) = &reconnect_host {
                                start_auto_reconnect(h);
                                app.set_conn(1);
                            }
                        }
                    }
                    "native:reconnecting" => {
                        link.reconnect_note = format!(
                            "連線中斷,自動重新連線中({}/{})",
                            payload["attempt"].as_u64().unwrap_or(0),
                            payload["max"].as_u64().unwrap_or(0)
                        );
                    }
                    "native:connect-failed" => {
                        link.connect_error =
                            connect_failure_text(payload.as_str().unwrap_or_default());
                        link.reconnect_note.clear();
                        app.set_conn(0);
                    }
                    "native:voice-status" => {
                        app.set_voice_status(payload.as_str().unwrap_or("").into())
                    }
                    "native:feedback-wait" => {
                        app.set_feedback_error(payload.as_str().unwrap_or("等待裝置回應").into())
                    }
                    "native:disconnected" => {
                        s.disconnecting = false;
                        app.set_disconnecting(false);
                        app.set_session_locked(s.store.active());
                        if let Some(error) = payload["error"].as_str() {
                            app.set_feedback_error(
                                format!("裝置收尾失敗：{}", error_text::report(Op::Device, error))
                                    .into(),
                            );
                        }
                    }
                    "native:feedback-error"
                        if payload["generation"].as_u64() == s.connection_generation =>
                    {
                        app.set_feedback_error(
                            format!(
                                "裝置回饋失敗：{}",
                                error_text::report(
                                    Op::Device,
                                    payload["message"].as_str().unwrap_or_default()
                                )
                            )
                            .into(),
                        );
                        if s.store.active() {
                            finish_session(&ui, &mut s, &sessions);
                        }
                    }
                    "native:shutdown" => {
                        if let Some(error) = payload["error"].as_str() {
                            app.set_feedback_error(
                                format!(
                                    "裝置收尾失敗：{}。可再次關閉重試",
                                    error_text::report(Op::Device, error)
                                )
                                .into(),
                            );
                            s.closing = false;
                            app.set_closing(false);
                            app.set_session_locked(s.store.active());
                        } else {
                            persist_preferences(&ui, &mut s, true);
                            let _ = ui.hide();
                            let _ = slint::quit_event_loop();
                            return;
                        }
                    }
                    "ble:ota-progress" => firmware.on_progress(&payload),
                    "ble:error" => {
                        sample_fault(&mut s, &mut link, payload.as_str().unwrap_or("BLE error"))
                    }
                    "ble:packet" if app.get_conn() == 2 => match payload["kind"].as_str() {
                        Some("angles") => {
                            match serde_json::from_value::<RawAngles>(payload["raw"].clone()) {
                                Ok(raw) => accept_sample(
                                    &ui, &mut s, &mut link, &cfg, raw, receipt, started,
                                ),
                                Err(_) => sample_fault(&mut s, &mut link, "無效的角度封包"),
                            }
                        }
                        Some("error") => sample_fault(
                            &mut s,
                            &mut link,
                            payload["code"].as_str().unwrap_or("BLE error"),
                        ),
                        Some("malformed") => sample_fault(&mut s, &mut link, "無效的角度封包"),
                        _ => {}
                    },
                    _ => {}
                }
            }
            let connected = app.get_conn() == 2;
            let (metric_label, verb) = metric_words(cfg.trigger_type);

            // With the wizard open and nothing being captured, the simulated wearer stands still.
            if wizard_open && !s.wizard.capturing() && s.script == Script::Exercise {
                s.script = Script::Still;
            }
            if let (Some(after), false) = (inject_slip, s.slip_injected) {
                if s.running && s.session_s > after {
                    s.rig.slip_shin(25.0);
                    s.slip_injected = true;
                }
            }

            if !real_mode && connected {
                let (hip, knee) = pipeline::pose(s.script, s.t, &cfg);
                let text = if inject_fault && (s.t % 12.0) > 10.0 {
                    "ERR:1".into()
                } else {
                    pipeline::packet_abd(&s.rig, hip, knee, pipeline::abduction(s.script, s.t))
                };
                match parse_angle_packet(&text) {
                    ParsedPacket::Angles { raw, .. } => {
                        accept_sample(&ui, &mut s, &mut link, &cfg, raw, Receipt::now(), started)
                    }
                    ParsedPacket::Error { code } => sample_fault(&mut s, &mut link, &code),
                    ParsedPacket::Malformed { .. } => {
                        sample_fault(&mut s, &mut link, "無效的角度封包")
                    }
                }
            }
            let stale = real_mode
                && link.last.is_none_or(|t| {
                    t.elapsed().as_secs_f64() * 1000.0 > irms_core::judge::ENGINE_MAX_SAMPLE_GAP_MS
                });
            if connected && stale && link.fault.is_none() {
                sample_fault(&mut s, &mut link, "等待新的量測");
            }
            let hw_error = link.fault.as_deref().or(stale.then_some("等待新的量測"));
            app.set_valid_angle(connected && hw_error.is_none());
            sync_wizard(&app, &s.wizard, started.elapsed().as_secs_f64() * 1000.0);
            sync_wearing(
                &app,
                s.wearing.as_ref(),
                started.elapsed().as_secs_f64() * 1000.0,
            );

            let angle = s.last_knee;
            let thigh = s.last_thigh;
            let input = EngineInput::from_angles(angle, thigh, &cfg);
            let zone = compute_metric_zone(&cfg);
            let value = input.sample.value;
            if s.running {
                s.session_s += dt;
            }
            let phase = s.engine.phase();
            let guidance = compute_guidance(
                connected.then_some(&input.sample),
                &zone,
                phase,
                s.hold * 100.0,
                cfg.hold_time_ms,
                &limits,
            );
            let hold_s = cfg.hold_time_ms / 1000.0;
            {
                let sharing = sharing.borrow();
                if sharing.host.state().status == irms_core::share_session::HostStatus::Sharing {
                    let now = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
                    let trigger = match cfg.trigger_type {
                        TriggerType::JointAngle => "joint_angle",
                        TriggerType::SegmentElevation => "segment_elevation",
                        TriggerType::SegmentExtension => "segment_extension",
                    };
                    sharing.host.set_snapshot(share_ui::snapshot(
                        &share_ui::SnapshotInput {
                            connected,
                            demo: !real_mode,
                            hardware_error: hw_error,
                            trigger_type: trigger,
                            metric_label,
                            metric_unit: "°",
                            value: connected.then_some(value),
                            knee: angle,
                            thigh,
                            target_angle: cfg.target_angle,
                            tolerance: cfg.tolerance,
                            hold_time_ms: cfg.hold_time_ms,
                            zone_min: zone.min,
                            zone_max: zone.max,
                            zone_rest: zone.rest,
                            comfort: limits.comfort,
                            limit: limits.limit,
                            running: s.running,
                            reps: s.reps,
                            hold_progress: s.hold * 100.0,
                            in_zone: s.running && phase == EnginePhase::Holding,
                            alarm_active: s.alarm,
                            over_comfort: connected && limits.comfort.is_some_and(|c| angle > c),
                            elapsed_s: s.session_s,
                            phase: match phase {
                                EnginePhase::Idle => "idle",
                                EnginePhase::Holding => "holding",
                                EnginePhase::RestPending => "restPending",
                            },
                        },
                        &now,
                    ));
                }
                if share_host_pending && sharing.telemetry.status().sent > 0 {
                    share_host_pending = false;
                    sharing.host.start(
                        sharing.endpoint.clone(),
                        sharing.telemetry.run_id().to_string(),
                        true,
                    );
                }
                share_ui::sync(&app, &sharing);
                firmware_ui::sync(&app, &firmware);
                update_ui::sync(&app, &updater);
                modules.sync(&app);
            }

            // State contract kept from v3: fault and personal limit first, blocking conditions, then coaching.
            let (title, sub, tone): (String, String, i32) = if !connected {
                if app.get_conn() == 1 && !link.reconnect_note.is_empty() {
                    ("連線中斷".into(), link.reconnect_note.clone(), 0)
                } else if app.get_conn() == 1 {
                    ("連線中…".into(), "正在尋找裝置(最長 15 秒)".into(), 0)
                } else if !link.connect_error.is_empty() {
                    ("連線失敗".into(), link.connect_error.clone(), 2)
                } else {
                    ("裝置未連線".into(), "請從右上角連線裝置".into(), 0)
                }
            } else if let Some(code) = &hw_error {
                ("感測器異常".into(), error_text::sensor_fault(code), 2)
            } else if matches!(
                guidance,
                Guidance::Hyperextension { .. } | Guidance::OverLimit { .. }
            ) {
                (
                    guidance_text(&guidance, verb),
                    "安全優先,先回到舒適範圍".into(),
                    2,
                )
            } else if !app.get_calibrated() {
                (
                    "尚未校準".into(),
                    "未校準時無法開始療程,請先完成校準精靈".into(),
                    3,
                )
            } else if !s.running {
                (
                    "準備開始".into(),
                    "確認動作與參數後按「開始療程」".into(),
                    0,
                )
            } else {
                match phase {
                    EnginePhase::Holding => (
                        "很好,保持這個位置".into(),
                        format!("已進入目標區間,保持滿 {hold_s:.1} 秒"),
                        1,
                    ),
                    EnginePhase::RestPending => (
                        "已完成,請回到起始位".into(),
                        guidance_text(&guidance, verb),
                        1,
                    ),
                    EnginePhase::Idle if !s.mount_shift && s.slip_corrected.is_some() => (
                        guidance_text(&guidance, verb),
                        format!(
                            "小腿感測器移位約 {:.0}°,已自動修正轉軸;起點若不準,結束後請快速重設零位",
                            s.slip_corrected.unwrap_or(0.0)
                        ),
                        3,
                    ),
                    EnginePhase::Idle if s.mount_shift => (
                        guidance_text(&guidance, verb),
                        "感測器可能移位,這場結束後請重新校準".into(),
                        3,
                    ),
                    EnginePhase::Idle => (guidance_text(&guidance, verb), String::new(), 0),
                }
            };
            let right = if s.running && phase == EnginePhase::Holding {
                format!(
                    "再保持 {:.1} 秒 · 第 {} 次",
                    hold_s * (1.0 - s.hold),
                    s.reps + 1
                )
            } else {
                String::new()
            };

            let zone_text = if zone.max.is_finite() {
                format!("{:.0}–{:.0}°", zone.min, zone.max)
            } else {
                format!("≥ {:.0}°", zone.min)
            };
            let frac = |v: f64| (v.clamp(0.0, RULER_MAX) / RULER_MAX) as f32;
            app.set_angle(angle as f32);
            range_ui::observe(&app);
            app.set_angle_text(format!("{angle:.0}°").into());
            live.set_metric_label(metric_label.into());
            // Rounding first and adding 0.0 turns a negative zero into zero, so a resting leg never reads "-0".
            live.set_metric_text(if hw_error.is_some() {
                "—".into()
            } else {
                format!("{:.0}°", value.round() + 0.0).into()
            });
            live.set_zone_text(zone_text.clone().into());
            live.set_zone_lo(frac(zone.min));
            live.set_zone_hi(frac(if zone.max.is_finite() {
                zone.max
            } else {
                RULER_MAX
            }));
            live.set_ruler_is_knee(cfg.trigger_type == TriggerType::JointAngle);
            live.set_subtitle(
                format!("{metric_label} · 目標 {zone_text} · 保持 {hold_s:.1} 秒").into(),
            );
            live.set_coach_title(title.into());
            live.set_coach_sub(sub.into());
            live.set_coach_tone(tone);
            live.set_coach_right(right.into());
            live.set_ruler_pos(frac(value));
            live.set_knee_label(format!("{:.0}°", 180.0 - angle).into());
            live.set_hold(s.hold as f32);
            live.set_alarm_active(s.feedback.alarm_active);
            live.set_alarm_silenced(
                s.feedback
                    .silenced(s.feedback_clock.elapsed().as_secs_f64() * 1000.0),
            );
            live.set_reps_text(format!("{} 次", s.reps).into());
            live.set_hold_text(format!("{:.1} / {hold_s:.1} 秒", s.hold * hold_s).into());
            let t = s.session_s as u64;
            live.set_time_text(format!("{:02}:{:02}", t / 60, t % 60).into());
            // Only the live screen draws the pose and the trend; skip the path strings elsewhere.
            if connected && app.get_view() == 0 {
                let (path, (hx, hy), (kx, ky)) = limb_path(angle, thigh);
                live.set_hip_x(hx as f32);
                live.set_hip_y(hy as f32);
                live.set_limb_path(path.into());
                live.set_knee_x(kx as f32);
                live.set_knee_y(ky as f32);
                if app.get_pose_view() == 1 {
                    let show_roll = live.get_show_roll();
                    let calibrated = s.profile.is_some();
                    // A sensor fault freezes the pose instead of following bad samples.
                    if hw_error.is_none() {
                        let roll = |v: f64| if show_roll { v } else { 0.0 };
                        let target =
                            [angle, thigh, roll(s.last_thigh_roll), roll(s.last_shin_roll)];
                        let k = 1.0 - 0.7_f64.powf(dt * 60.0);
                        for (now, to) in eased.iter_mut().zip(target) {
                            *now += (to - *now) * k;
                            if (to - *now).abs() < 0.1 {
                                *now = to;
                            }
                        }
                    }
                    let in_zone = s.running && phase == EnginePhase::Holding;
                    let scene = leg3d::Scene {
                        points: leg3d::leg3d_points(eased[0], eased[1], eased[2], eased[3]),
                        camera: leg3d::Camera {
                            yaw_deg: f64::from(live.get_cam_yaw()),
                            pitch_deg: f64::from(live.get_cam_pitch()),
                            zoom: f64::from(live.get_cam_zoom()),
                        },
                        palette: pose_palette(&ui, in_zone, hw_error.is_some()),
                    };
                    let side = (leg3d::STAGE as f32 * ui.window().scale_factor()).round() as u32;
                    if drawn != Some((scene, side)) {
                        live.set_leg3d_image(leg3d::render(&scene, side));
                        drawn = Some((scene, side));
                    }
                    let deg = |v: f64| format!("{}°", v.round() + 0.0);
                    live.set_limb3d_note(
                        if !calibrated {
                            "3D 姿態需要先完成校準(目前只有前後角度)".into()
                        } else if !show_roll {
                            format!("膝 {angle:.0}° · 只顯示前後彎曲")
                        } else {
                            let thigh_text = match &s.profile {
                                Some(p) if p.limbs.thigh.is_some() => deg(s.last_thigh_roll),
                                _ => "—".into(),
                            };
                            format!(
                                "佩戴診斷 · 大腿側向 {thigh_text} · 小腿側向 {}(非解剖角度)",
                                deg(s.last_shin_roll)
                            )
                        }
                        .into(),
                    );
                }
                live.set_chart_path(
                    chart_path(&s.buf, live.get_chart_w() as f64, live.get_chart_h() as f64).into(),
                );
            }

            if last_report.elapsed() >= Duration::from_secs(1) {
                let f = FRAME_COUNT.load(Ordering::Relaxed);
                let dt = last_report.elapsed().as_secs_f64();
                let fps = (f - last_frames) as f64 / dt;
                let tick_rate = ticks as f64 / dt;
                ticks = 0;
                last_frames = f;
                last_report = Instant::now();
                if log {
                    println!("tick {tick_rate:.1} Hz, frames {fps:.1} fps, angle {angle:.1}");
                    let sh = sharing.borrow();
                    let (h, v) = (sh.host.state(), sh.viewer.state());
                    if h.code.is_some() || h.error.is_some() || v.live.is_some() || v.error.is_some() {
                        println!(
                            "share host {:?} code {:?} viewers {} | viewer {:?} metric {:?} err {:?} | telemetry {:?}",
                            h.status,
                            h.code,
                            h.viewers.len(),
                            v.status,
                            v.live.as_ref().map(|l| l["metric"]["value"].clone()),
                            v.error,
                            sh.telemetry.status().sent
                        );
                    }
                }
                live.set_stats(
                    format!(
                        "介面更新 {tick_rate:.0} Hz · 畫面 {fps:.0} fps · 已執行 {:.0} 秒",
                        started.elapsed().as_secs_f64()
                    )
                    .into(),
                );
            }
        },
    );

    let result = ui.run();
    // The loop ends when the activity is destroyed; the process ends right after.
    #[cfg(target_os = "android")]
    {
        let mut s = last_sim.borrow_mut();
        persist_preferences(&ui, &mut s, true);
        if s.store.active() {
            finish_session(&ui, &mut s, &last_sessions);
        }
        if !released_by_stop.get() {
            release_device(last_host.as_ref(), &s);
        }
    }
    result
}

fn refresh_mobility(ui: &MainWindow, store: &Store) {
    use irms_core::calibration_flow::{
        movement_from_name, record_from_row, trend_with_breaks, TrendEntry,
    };
    let app = ui.global::<App>();
    let rows = match store.mobility_rows() {
        Ok(rows) => rows,
        Err(e) => {
            let text = error_text::report(Op::Storage, &e.to_string());
            app.set_mobility_latest(format!("讀取活動度紀錄失敗:{text}").into());
            app.set_mobility_history(ModelRc::default());
            return;
        }
    };
    let records: Vec<_> = rows.iter().map(record_from_row).collect();
    let Some(latest) = records.first() else {
        app.set_mobility_latest("尚無活動度紀錄".into());
        app.set_mobility_history(ModelRc::default());
        return;
    };
    let names = latest
        .movement_set
        .iter()
        .filter_map(|n| movement_from_name(n))
        .map(wizard::movement_label)
        .collect::<Vec<_>>()
        .join("、");
    let entries = trend_with_breaks(&records, latest);
    let best = entries
        .iter()
        .filter_map(|e| {
            if let TrendEntry::Record(i) = e {
                Some(records[*i].total_deg)
            } else {
                None
            }
        })
        .fold(f64::MIN, f64::max);
    let side = match latest.identity.side.as_deref() {
        Some("left") => " · 左腿",
        Some("right") => " · 右腿",
        _ => "",
    };
    app.set_mobility_latest(
        format!(
            "最新合計 {:.0}° · 最佳 {:.0}° · {}{side}
動作:{names}",
            latest.total_deg,
            best.max(latest.total_deg),
            local_minute(&latest.measured_at)
        )
        .into(),
    );
    let lines: Vec<slint::SharedString> = entries
        .iter()
        .rev()
        .take(10)
        .map(|e| match e {
            TrendEntry::MethodBreak => "—— 量測方式不同,以上不可直接比較 ——".into(),
            TrendEntry::Record(i) => format!(
                "{} · {:.0}°",
                local_minute(&records[*i].measured_at),
                records[*i].total_deg
            )
            .into(),
        })
        .collect();
    app.set_mobility_history(ModelRc::from(Rc::new(VecModel::from(lines))));
}

fn local_minute(iso: &str) -> String {
    DateTime::parse_from_rfc3339(iso)
        .or_else(|_| DateTime::parse_from_rfc3339(&format!("{}Z", iso.trim_end_matches('Z'))))
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| iso.to_string())
}

fn sync_wizard(app: &App, w: &Wizard, now_ms: f64) {
    app.set_wizard_page(w.page());
    app.set_wizard_title(w.title().into());
    app.set_wizard_body(w.body().into());
    app.set_wizard_label(w.step_label().into());
    app.set_wizard_progress(w.progress(now_ms) as f32);
    app.set_wizard_busy(w.capturing());
    app.set_wizard_step_done(w.step_done);
    app.set_wizard_status(w.status.clone().into());
    app.set_wizard_tone(w.tone);
    app.set_wizard_result(w.result.clone().into());
    app.set_wizard_seconds(w.capture_seconds() as f32);
    app.set_wizard_side(w.side_index());
    app.set_wizard_preset(w.preset_index());
    app.set_wizard_neutral(w.flow.neutral);
    app.set_wizard_posture(w.posture_index());
    app.set_wizard_posture_name(wizard::posture_label(w.posture).into());
    app.set_wizard_has_stored(w.has_stored());
    app.set_wizard_can_begin(w.can_begin());
    app.set_wizard_can_skip(w.can_skip());
    app.set_wizard_can_apply(w.can_apply());
    app.set_wizard_can_redo(w.can_redo());
    app.set_wizard_can_save_mobility(w.can_save_mobility());
    app.set_wizard_save_mobility(w.save_mobility);
}

fn wire_wizard(ui: &MainWindow, sim: Rc<RefCell<Sim>>, started: Instant) {
    let app = ui.global::<App>();
    let now_ms = move || started.elapsed().as_secs_f64() * 1000.0;
    {
        let sim = sim.clone();
        app.on_wizard_set_side(move |i| sim.borrow_mut().wizard.set_side(i));
    }
    {
        let sim = sim.clone();
        app.on_wizard_set_preset(move |i| sim.borrow_mut().wizard.set_preset(i));
    }
    {
        let sim = sim.clone();
        app.on_wizard_set_neutral(move |n| sim.borrow_mut().wizard.set_neutral(n));
    }
    {
        let sim = sim.clone();
        app.on_wizard_set_posture(move |i| sim.borrow_mut().wizard.set_posture(i));
    }
    {
        let sim = sim.clone();
        app.on_wizard_begin(move || sim.borrow_mut().wizard.begin());
    }
    {
        let sim = sim.clone();
        app.on_wizard_start(move || {
            let mut s = sim.borrow_mut();
            // The simulated wearer performs the movement this step asks for.
            s.script = pipeline::script_for(&s.wizard, s.t);
            s.wizard.start(now_ms());
        });
    }
    {
        let sim = sim.clone();
        app.on_wizard_next(move || sim.borrow_mut().wizard.next());
    }
    {
        let sim = sim.clone();
        app.on_wizard_skip(move || sim.borrow_mut().wizard.skip());
    }
    {
        let sim = sim.clone();
        app.on_wizard_recapture(move || sim.borrow_mut().wizard.recapture());
    }
    {
        let sim = sim.clone();
        app.on_wizard_redo(move || sim.borrow_mut().wizard.redo());
    }
    {
        let sim = sim.clone();
        app.on_wizard_toggle_save(move || sim.borrow_mut().wizard.toggle_save_mobility());
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wizard_apply(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut s = sim.borrow_mut();
            let measured_at = chrono::Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
            let Some(applied) = s.wizard.apply(&measured_at) else {
                return;
            };
            // The stored row comes first: a calibration that could not be recorded is not applied.
            let mobility_saved = match s
                .store
                .apply_calibration(&applied.profile, applied.mobility.as_ref())
            {
                Ok(saved) => saved,
                Err(e) => {
                    s.wizard.status =
                        format!("校準未能儲存:{}", error_text::report(Op::Storage, &e));
                    s.wizard.tone = 2;
                    return;
                }
            };
            s.slip = SlipMonitor::new(Some(applied.profile.limbs.shin.hinge));
            s.profile = Some(applied.profile);
            s.wizard = Wizard::new(s.profile.clone());
            s.script = Script::Exercise;
            let app = ui.global::<App>();
            app.set_calibrated(true);
            app.set_wizard_open(false);
            refresh_mobility(&ui, &s.store);
            if !mobility_saved {
                ui.global::<App>().set_storage_error(
                    "校準已套用,但活動度紀錄未能儲存。請重新量測一次(錯誤代碼 E-DB04)".into(),
                );
            }
        });
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wizard_cancel(move || {
            let mut s = sim.borrow_mut();
            s.wizard = Wizard::new(s.profile.clone());
            s.script = Script::Exercise;
            if let Some(ui) = ui_w.upgrade() {
                ui.global::<App>().set_wizard_open(false);
            }
        });
    }
}

fn sync_wearing(app: &App, check: Option<&WearingCheck>, now_ms: f64) {
    let Some(c) = check else { return };
    app.set_wearing_page(c.page());
    app.set_wearing_body(c.body().into());
    app.set_wearing_progress(c.progress(now_ms) as f32);
    app.set_wearing_verdict(match c.verdict() {
        None => 0,
        Some(Verdict::Ok) => 1,
        Some(Verdict::Inconclusive) => 2,
        Some(Verdict::Rezero) => 3,
        Some(Verdict::Recalibrate) => 4,
        Some(Verdict::TooFar) => 5,
    });
}

fn wire_wearing(ui: &MainWindow, sim: Rc<RefCell<Sim>>, started: Instant) {
    let app = ui.global::<App>();
    let now_ms = move || started.elapsed().as_secs_f64() * 1000.0;
    let close = |ui: &MainWindow, s: &mut Sim| {
        s.wearing = None;
        ui.global::<App>().set_wearing_open(false);
        ui.global::<App>().set_wearing_note("".into());
    };
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wearing_begin(move || {
            if let Some(ui) = ui_w.upgrade() {
                ui.global::<App>().set_wearing_note("".into());
            }
            if let Some(c) = sim.borrow_mut().wearing.as_mut() {
                c.begin(now_ms());
            }
        });
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wearing_retry(move || {
            if let Some(ui) = ui_w.upgrade() {
                ui.global::<App>().set_wearing_note("".into());
            }
            if let Some(c) = sim.borrow_mut().wearing.as_mut() {
                c.retry();
            }
        });
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wearing_cancel(move || {
            if let Some(ui) = ui_w.upgrade() {
                close(&ui, &mut sim.borrow_mut());
            }
        });
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wearing_start_anyway(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut s = sim.borrow_mut();
            close(&ui, &mut s);
            start_session(&ui, &mut s, false);
        });
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wearing_recalibrate(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut s = sim.borrow_mut();
            close(&ui, &mut s);
            ui.global::<App>().set_wizard_open(true);
        });
    }
    {
        let sim = sim.clone();
        let ui_w = ui.as_weak();
        app.on_wearing_rezero(move || {
            let Some(ui) = ui_w.upgrade() else { return };
            let mut s = sim.borrow_mut();
            let now = chrono::Utc::now();
            let id = wizard::new_calibration_id();
            let at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
            let Some(check) = s.wearing.as_ref() else {
                return;
            };
            // A failed re-zero keeps the dialog open with the reason, so the wearer can check again or
            // start without re-zeroing (closing it silently looked like "cannot start").
            let fixed = match check.rezeroed(&id, &at) {
                Ok(p) => p,
                Err(why) => {
                    ui.global::<App>().set_wearing_note(
                        format!("無法歸零:{why}。可以再檢查一次,或不歸零直接開始。").into(),
                    );
                    return;
                }
            };
            // Stored first, like the wizard: a calibration that could not be recorded is not applied.
            if let Err(e) = s.store.apply_calibration(&fixed, None) {
                ui.global::<App>().set_wearing_note(
                    format!(
                        "無法儲存歸零結果:{}。可以不歸零直接開始。",
                        error_text::report(Op::Storage, &e)
                    )
                    .into(),
                );
                return;
            }
            s.slip = SlipMonitor::new(Some(fixed.limbs.shin.hinge));
            s.profile = Some(fixed);
            s.wizard = Wizard::new(s.profile.clone());
            close(&ui, &mut s);
            start_session(&ui, &mut s, false);
        });
    }
}

/// Slip correction (owner's list item 5): the slip monitor saw the knee hinge move in the shin sensor
/// frame, so the calibrated shin definition is carried over to where the hinge now is
/// (`calibration::realign_limb`). In memory for this run only; a quick re-zero afterwards stores it
/// (it keeps the current hinge) and removes the offset no sweep can show. `false` = could not correct
/// (no profile, no observed axis, or a change too large to trust): the caller falls back to the
/// recalibrate warning.
fn correct_slip(s: &mut Sim, reading: &irms_core::slip_monitor::SlipReading) -> bool {
    // A narrow sweep fits its axis poorly: warn instead of silently "correcting" to a wrong axis.
    if reading.span_deg < irms_core::calibration::REALIGN_MIN_SPAN_DEG {
        return false;
    }
    let Some(axis) = s.slip.observed_axis() else {
        return false;
    };
    let Some(profile) = s.profile.as_mut() else {
        return false;
    };
    let Some(fixed) = irms_core::calibration::realign_limb(&profile.limbs.shin, axis) else {
        return false;
    };
    profile.limbs.shin = fixed;
    let hinge = profile.limbs.shin.hinge;
    s.slip = SlipMonitor::new(Some(hinge));
    s.wizard = Wizard::new(s.profile.clone());
    s.slip_corrected = Some(reading.axis_drift_deg);
    true
}

/// After a session in which the shin was realigned, the corrected profile becomes a stored calibration
/// with its own id (like a quick re-zero), so later session rows never carry a changed profile under
/// the old calibration id and the correction survives a restart. On failure the correction stays in
/// memory and the error is shown.
fn store_slip_correction(s: &mut Sim) -> Result<(), String> {
    if s.slip_corrected.is_none() {
        return Ok(());
    }
    let Some(profile) = s.profile.as_mut() else {
        return Ok(());
    };
    let now = chrono::Utc::now();
    profile.id = wizard::new_calibration_id();
    profile.created_at = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let profile = profile.clone();
    s.store.apply_calibration(&profile, None)?;
    s.wizard = Wizard::new(Some(profile));
    Ok(())
}

fn storage_error(ui: &MainWindow, error: impl std::fmt::Display) {
    let text = error_text::report(Op::Storage, &error.to_string());
    ui.global::<App>()
        .set_storage_error(format!("儲存或讀取失敗：{text}").into());
}

/// UI 快照僅包含使用者偏好，不儲存連線、校準或療程暫態。
fn preference_snapshot(ui: &MainWindow) -> preferences::Preferences {
    let app = ui.global::<App>();
    let theme = ui.global::<Theme>();
    let id = app.get_active_action_id();
    preferences::Preferences {
        night: theme.get_manual_night(),
        follow_system: theme.get_follow_system(),
        pose: app.get_pose_view(),
        voice_enabled: app.get_voice_enabled(),
        action_id: (!id.is_empty()).then(|| id.to_string()),
        telemetry_on: app.get_telemetry_on(),
        auto_update: app.get_auto_update(),
        auto_modules: app.get_auto_modules(),
        ..preferences::Preferences::default()
    }
}
fn persist_preferences(ui: &MainWindow, s: &mut Sim, force: bool) {
    let current = preference_snapshot(ui);
    if let Some(preferences) = s.preferences.as_mut() {
        preferences.observe(current);
        if let Err(error) = preferences.flush(force) {
            if force {
                eprintln!("{error}");
            }
        }
        ui.global::<App>()
            .set_preferences_status(preferences.status.clone().into());
        ui.global::<App>()
            .set_preferences_can_retry(preferences.can_retry());
    }
}
fn wire_preferences(ui: &MainWindow, sim: Rc<RefCell<Sim>>) {
    let app = ui.global::<App>();
    {
        let sim = sim.clone();
        let weak = ui.as_weak();
        app.on_retry_preferences(move || {
            if let Some(ui) = weak.upgrade() {
                persist_preferences(&ui, &mut sim.borrow_mut(), true);
            }
        });
    }
}
/// 由 ID 綁定的確認流程呼叫，成功寫檔後才變更畫面。
fn reset_preferences(ui: &MainWindow, s: &mut Sim) -> Result<(), String> {
    let app = ui.global::<App>();
    if s.store.active() || s.closing || s.disconnecting || app.get_wizard_open() {
        return Err("請先完成療程與收尾".into());
    }
    let selected = action_edit::selected_index(&s.actions, None);
    let value = preferences::Preferences {
        action_id: selected.map(|i| s.actions[i].id.to_string()),
        // Resetting display preferences must not silently change the data-sharing choice.
        telemetry_on: app.get_telemetry_on(),
        auto_update: app.get_auto_update(),
        auto_modules: app.get_auto_modules(),
        ..preferences::Preferences::default()
    };
    if let Some(preferences) = s.preferences.as_mut() {
        preferences.reset(value.clone())?;
    }
    let theme = ui.global::<Theme>();
    theme.set_manual_night(value.night);
    theme.set_follow_system(value.follow_system);
    app.set_pose_view(value.pose);
    app.set_voice_enabled(value.voice_enabled);
    app.set_action_index(selected.map_or(-1, |i| i as i32));
    app.set_active_action_id(value.action_id.unwrap_or_default().into());
    app.set_preferences_status("".into());
    app.set_preferences_can_retry(false);
    Ok(())
}

fn refresh_history(
    ui: &MainWindow,
    store: &Store,
    sessions: &VecModel<SessionRow>,
) -> rusqlite::Result<()> {
    set_history_rows(ui, sessions, session_rows(store)?);
    Ok(())
}
fn set_history_rows(ui: &MainWindow, sessions: &VecModel<SessionRow>, rows: Vec<SessionRow>) {
    let app = ui.global::<App>();
    app.set_review(-1);
    app.set_history_page(
        app.get_history_page().min(
            (rows.len().saturating_sub(1) / app.get_history_page_size().max(1) as usize) as i32,
        ),
    );
    sessions.set_vec(rows);
}

/// Whether a session may start right now (nothing else owns the device, a calibration is in force).
const OTA_BUSY_NOTICE: &str = "韌體更新進行中:要停止請到「設定 → 軟體與韌體」按中止";

/// One manual connection attempt. It is reserved here, on the caller's thread, so that a cancel or an
/// Android stop that comes before the task has started still cancels it.
fn spawn_connect(host: &NativeHost) -> tokio::task::JoinHandle<()> {
    let h = host.clone();
    let reserved = ble::ble_reserve_connect(&h.state);
    host.rt.spawn(async move {
        if let Err(message) = platform::bluetooth_ready() {
            h.emit_json("native:connect-failed", json!(message));
            return;
        }
        if let Err(message) = ble::ble_connect_reserved(&h, &h.state, reserved).await {
            // A cancelled attempt (the wearer pressed "取消連線") is not an error.
            if !message.contains(irms_core::ble_lifecycle::CANCELLED) {
                h.emit_json("native:connect-failed", json!(message));
            }
        }
    })
}

/// Writes an export where the user chooses and returns what to show; empty when cancelled.
#[cfg(not(target_os = "android"))]
fn save_export(name: &str, text: String) -> String {
    match platform::save_csv_path(name) {
        None => String::new(),
        Some(path) => match std::fs::write(&path, text) {
            Ok(()) => format!("已匯出:{}", path.display()),
            Err(e) => format!(
                "匯出失敗:{}",
                error_text::report(Op::Export, &e.to_string())
            ),
        },
    }
}

/// Opens the document picker; the outcome is shown when `take_export_result` delivers it.
#[cfg(target_os = "android")]
fn save_export(name: &str, text: String) -> String {
    match platform::start_export(name, &text) {
        Ok(true) => String::new(),
        Ok(false) => "上一次匯出還沒完成,請先在檔案畫面儲存或取消。".into(),
        Err(e) => format!("匯出失敗:{}", error_text::report(Op::Export, &e)),
    }
}

const EXPORT_BUSY_NOTICE: &str =
    "現在不能匯出:療程、連線、量測或收尾還在進行。請結束後再按「匯出 CSV」。";

/// Whether leaving the screen now would cut something off (see `interrupt_for_stop`). An idle link is
/// not counted: it is released as on any other stop, and the stop notice says so.
fn export_would_interrupt(ui: &MainWindow, s: &Sim) -> bool {
    let app = ui.global::<App>();
    s.store.active()
        || s.closing
        || s.disconnecting
        || s.wearing.is_some()
        || app.get_conn() == 1
        || app.get_wizard_open()
        || app.get_range_step() == range_ui::STEP_LIMIT
}

#[cfg(any(target_os = "android", test))]
fn export_result_text(result: &platform::ExportResult) -> String {
    match result {
        platform::ExportResult::Saved(name) => format!("已匯出:{name}"),
        platform::ExportResult::Cancelled => "已取消匯出,沒有寫入檔案。".into(),
        platform::ExportResult::Failed(raw) => format!(
            "匯出失敗:{}。目標檔案可能不完整,請刪除後重新匯出。",
            error_text::report(Op::Export, raw)
        ),
    }
}

/// Link-loss recovery, like the Tauri app's attemptReconnect: after an unexpected disconnect the app tries
/// again by itself. Each attempt is a full connect (scan, connect, subscribe) that already retries inside.
const RECONNECT_ATTEMPTS: u32 = 3;
const RECONNECT_GAP: Duration = Duration::from_secs(3);

/// Marks the failure payload of the auto-reconnect loop; the rest of it is the last attempt's raw error.
const RECONNECT_FAILED: &str = "自動重新連線失敗:";

/// What the banner shows for a `native:connect-failed` payload.
fn connect_failure_text(payload: &str) -> String {
    match payload.strip_prefix(RECONNECT_FAILED) {
        Some(raw) => format!("{RECONNECT_FAILED}{}", error_text::report(Op::Connect, raw)),
        None => error_text::report(Op::Connect, payload),
    }
}

/// An unexpected link loss (not the wearer's disconnect, not the window closing) starts an
/// auto-reconnect, unless it happened while the app was off the screen.
fn should_auto_reconnect(
    reason: Option<&str>,
    disconnecting: bool,
    closing: bool,
    away: bool,
) -> bool {
    reason == Some("notification_stream_ended") && !disconnecting && !closing && !away
}

fn start_auto_reconnect(host: &NativeHost) {
    start_auto_reconnect_with(host, RECONNECT_ATTEMPTS, RECONNECT_GAP);
}

fn start_auto_reconnect_with(host: &NativeHost, attempts: u32, gap: Duration) {
    let h = host.clone();
    // This loop owns the epoch until a manual action bumps it.
    let epoch = h.epoch.fetch_add(1, Ordering::SeqCst) + 1;
    // Reserved before the task starts, like a manual attempt.
    let mut reserved = ble::ble_reserve_connect(&h.state);
    host.rt.spawn(async move {
        let current = || h.epoch.load(Ordering::SeqCst) == epoch;
        let mut last_error = String::new();
        for attempt in 1..=attempts {
            if !current() {
                return;
            }
            if attempt > 1 {
                // Fails when a disconnect or a newer connect came in during the gap.
                match ble::ble_reserve_connect_after(&h.state, reserved) {
                    Some(next) => reserved = next,
                    None => return,
                }
            }
            h.emit_json(
                "native:reconnecting",
                json!({ "attempt": attempt, "max": attempts }),
            );
            if let Err(message) = platform::bluetooth_ready() {
                h.emit_json("native:connect-failed", json!(message));
                return;
            }
            match ble::ble_connect_reserved(&h, &h.state, reserved).await {
                // The connection event updates the window.
                Ok(_) => return,
                Err(message) => {
                    if message.contains(irms_core::ble_lifecycle::CANCELLED) || !current() {
                        return;
                    }
                    error_text::log(Op::Connect, &message);
                    last_error = message;
                    if attempt < attempts {
                        tokio::time::sleep(gap).await;
                    }
                }
            }
        }
        if current() {
            h.emit_json(
                "native:connect-failed",
                json!(format!("{RECONNECT_FAILED}{last_error}")),
            );
        }
    });
}

/// A live share the wearer is hosting would be cut off by a restart for an update.
fn share_hosting(sharing: &Rc<RefCell<share_ui::Sharing>>) -> bool {
    use irms_core::share_session::HostStatus;
    matches!(
        sharing.borrow().host.state().status,
        HostStatus::Starting | HostStatus::Sharing
    )
}

/// Nothing the wearer is doing would be cut off by an automatic update.
fn update_idle(ui: &MainWindow, s: &Sim) -> bool {
    let app = ui.global::<App>();
    !(s.store.active()
        || s.closing
        || s.disconnecting
        || app.get_wizard_open()
        || app.get_wearing_open()
        || app.get_editor_open()
        || app.get_confirmation_open()
        || app.get_conn() == 1)
}

fn session_can_start(ui: &MainWindow, s: &Sim, simulated: bool) -> bool {
    let app = ui.global::<App>();
    !(s.closing
        || app.get_editor_open()
        || app.get_confirmation_open()
        || s.disconnecting
        || (!simulated && !app.get_valid_angle())
        || (1..=4).contains(&app.get_ota_phase())
        || app.get_conn() != 2
        || app.get_wizard_open()
        || s.profile.is_none()
        || s.store.active())
}

fn start_session(ui: &MainWindow, s: &mut Sim, simulated: bool) {
    let app = ui.global::<App>();
    if !session_can_start(ui, s, simulated) {
        return;
    }
    let index = app.get_action_index() as usize;
    let Some(mut action) = s.actions.get(index).cloned() else {
        app.set_storage_error("請先選擇動作".into());
        return;
    };
    let limits = match s.store.latest_range() {
        Ok(limits) => limits,
        Err(e) => {
            storage_error(ui, e);
            return;
        }
    };
    let effective = action_config(&s.actions, index, limits);
    action.target_angle = effective.target_angle;
    action.tolerance = effective.tolerance;
    action.hold_time_ms = effective.hold_time_ms as i64;
    let calibration = serde_json::to_value(&s.profile).expect("serializable calibration");
    if let Err(e) = s
        .store
        .start_session(&action, &limits, calibration, simulated)
    {
        storage_error(ui, e);
        return;
    }
    s.cfg = Some(action_config(&s.actions, index, limits));
    s.session_started = Instant::now();
    s.running = true;
    s.hold = 0.0;
    s.reps = 0;
    s.session_s = 0.0;
    s.engine.reset();
    let effects = s.feedback.start();
    s.emit(effects);
    s.alarm = false;
    s.mount_shift = false;
    s.slip_corrected = None;
    s.slip_injected = false;
    s.slip = SlipMonitor::new(s.profile.as_ref().map(|p| p.limbs.shin.hinge));
    app.set_storage_error("".into());
    app.set_session_locked(true);
    ui.global::<Live>().set_running(true);
    s.telemetry.log(
        "session_start",
        serde_json::json!({ "simulated": simulated, "triggerType": s.cfg.map(|c| c.trigger_type as u8) }),
    );
}

fn stop_collection(ui: &MainWindow, s: &mut Sim) {
    s.store.stop_recording();
    s.telemetry.log(
        "session_end",
        serde_json::json!({ "reps": s.reps, "seconds": s.session_s.round() }),
    );
    s.running = false;
    s.hold = 0.0;
    s.engine.reset();
    let effects = s.feedback.stop();
    s.emit(effects);
    ui.global::<Live>().set_running(false);
    ui.global::<App>().set_save_pending(true);
}

fn finish_session(ui: &MainWindow, s: &mut Sim, sessions: &VecModel<SessionRow>) -> bool {
    finish_session_with_notice(ui, s, sessions, true)
}

fn finish_session_with_notice(
    ui: &MainWindow,
    s: &mut Sim,
    sessions: &VecModel<SessionRow>,
    announce: bool,
) -> bool {
    if !s.store.active() {
        return true;
    }
    stop_collection(ui, s);
    if let Err(e) = s.store.end_session(s.reps) {
        storage_error(ui, e);
        return false;
    }
    s.cfg = None;
    if announce {
        if let Some(outputs) = &s.outputs {
            outputs.saved(s.reps, s.voice_enabled);
        }
    }
    let app = ui.global::<App>();
    app.set_save_pending(false);
    app.set_session_locked(false);
    // Clear the earlier message before the steps below, which may each set their own.
    app.set_storage_error("".into());
    if let Err(e) = store_slip_correction(s) {
        let text = error_text::report(Op::Storage, &e);
        app.set_storage_error(format!("無法儲存自動修正後的校準:{text}").into());
    }
    if let Err(e) = refresh_history(ui, &s.store, sessions) {
        storage_error(ui, e);
    }
    true
}

/// How long Android stop and exit wait for the device to confirm LED/alarm off and the disconnect.
/// Below Android's 5 s unresponsive-app limit, since the event loop waits.
#[cfg(target_os = "android")]
const RELEASE_TIMEOUT: Duration = Duration::from_secs(3);

/// Blocks until the real device is switched off and disconnected, or the timeout passes; also cancels
/// a connection attempt. `Some(false)` when there was a link and that could not be confirmed, `None`
/// when there was no link.
#[cfg(target_os = "android")]
fn release_device(host: Option<&NativeHost>, s: &Sim) -> Option<bool> {
    let host = host?;
    // Stops an auto-reconnect that is still running.
    host.epoch.fetch_add(1, Ordering::SeqCst);
    let released = s
        .outputs
        .as_ref()?
        .release(s.connection_generation, RELEASE_TIMEOUT);
    if let Err(e) = &released {
        error_text::log(Op::Device, e);
    }
    s.connection_generation.map(|_| released.is_ok())
}

/// What the app leaving the screen interrupted.
#[cfg(any(target_os = "android", test))]
#[derive(Debug, Default, PartialEq)]
struct Interrupted {
    /// Set when a session was running: whether it was saved.
    session: Option<bool>,
    /// A connection attempt, calibration, wearing check or range measurement was under way.
    work: bool,
    /// The device was connected.
    linked: bool,
}

/// The app left the screen. Android may freeze or end the process from here on, so a running session
/// ends and is saved as it stands, and unfinished work that needs the device is cancelled: nothing
/// may go on, or start a session, while the wearer is away. The caller releases any link, idle ones
/// too: the LED follows the target zone and would stay as it was while the process is frozen.
#[cfg(any(target_os = "android", test))]
fn interrupt_for_stop(
    ui: &MainWindow,
    s: &mut Sim,
    sessions: &VecModel<SessionRow>,
) -> Interrupted {
    let app = ui.global::<App>();
    let linked = app.get_conn() == 2 || s.connection_generation.is_some();
    let measuring = app.get_range_step() == range_ui::STEP_LIMIT;
    let work = app.get_conn() == 1 || app.get_wizard_open() || s.wearing.is_some() || measuring;
    if app.get_wizard_open() {
        s.wizard = Wizard::new(s.profile.clone());
        s.script = Script::Exercise;
        app.set_wizard_open(false);
    }
    // A passing wearing check would start a session in the background.
    s.wearing = None;
    app.set_wearing_open(false);
    if measuring {
        app.invoke_range_restart();
    }
    if s.running {
        // Silence first; ending the session queues the LED before the alarm.
        s.emit(vec![Effect::Command(Command::Alarm(false))]);
    }
    let was_running = s.running;
    // Also retries a save that failed earlier.
    let saved = finish_session_with_notice(ui, s, sessions, false);
    Interrupted {
        session: was_running.then_some(saved),
        work,
        linked,
    }
}

/// What the wearer reads on coming back; `released` as returned by `release_device`.
#[cfg(any(target_os = "android", test))]
fn stop_notice(stopped: &Interrupted, released: Option<bool>) -> String {
    let ended = match stopped.session {
        Some(true) => "App 離開畫面,療程已在當下結束並儲存(背景不會繼續記錄)。",
        Some(false) => "App 離開畫面,療程已停止,但儲存失敗,請按「重試儲存」。",
        None if stopped.work => "App 離開畫面,進行中的連線、校準或量測已取消。",
        None => "App 離開畫面。",
    };
    let device = match released {
        Some(true) => "裝置燈號與警報已關閉,並已中斷連線。",
        Some(false) => "無法確認裝置燈號與警報已關閉,請查看裝置。",
        // No device to confirm anything (simulator): still say that an idle link is gone.
        None if stopped.session.is_none() && !stopped.work => "已中斷連線。",
        None => "",
    };
    format!("{ended}{device}")
}

fn sample_fault(s: &mut Sim, link: &mut RealLink, message: &str) {
    if link.fault.as_deref() != Some(message) {
        let effects = s.feedback.fault();
        s.emit(effects);
    }
    link.fault = Some(message.into());
    s.engine.reset();
    s.hold = 0.0;
}

fn accept_sample(
    ui: &MainWindow,
    s: &mut Sim,
    link: &mut RealLink,
    cfg: &TriggerConfig,
    raw: RawAngles,
    receipt: Receipt,
    started: Instant,
) {
    let vector = |v: irms_core::protocol::AccelVector| Vec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    };
    let vectors = raw.thigh_accel.map(vector).zip(raw.shin_accel.map(vector));
    let received = receipt.monotonic;
    let now_ms = received.saturating_duration_since(started).as_secs_f64() * 1000.0;
    link.last = Some(received);
    link.fault = None;
    let app = ui.global::<App>();
    if s.wearing.as_ref().is_some_and(WearingCheck::sampling) {
        let done = s
            .wearing
            .as_mut()
            .is_some_and(|c| c.push(now_ms, vectors.map(|v| v.0), vectors.map(|v| v.1)));
        if done && s.wearing.as_ref().and_then(|c| c.verdict()) == Some(&Verdict::Ok) {
            // Worn as calibrated: nothing to ask, the session starts.
            s.wearing = None;
            app.set_wearing_open(false);
            start_session(ui, s, false);
        }
    }
    if app.get_wizard_open()
        && s.wizard
            .push(now_ms, vectors.map(|v| v.0), vectors.map(|v| v.1))
    {
        s.script = Script::Still;
    }
    let (angle, thigh) = match (&s.profile, vectors) {
        (Some(p), Some((tv, sv))) => (
            knee_signed(p.limbs.thigh.as_ref(), &p.limbs.shin, tv, sv),
            p.limbs
                .thigh
                .as_ref()
                .map_or(0.0, |f| limb_angles(f, tv).pitch),
        ),
        _ => (raw.thigh - raw.shin, raw.thigh),
    };
    s.last_knee = angle;
    s.last_thigh = thigh;
    (s.last_thigh_roll, s.last_shin_roll) = match (&s.profile, vectors) {
        (Some(p), Some((tv, sv))) => outward_rolls(p, tv, sv),
        _ => (0.0, 0.0),
    };
    let roll = raw.shin_roll - raw.thigh_roll;
    app.set_thigh_text(format!("{thigh:.0}°").into());
    app.set_shin_text(format!("{:.0}°", thigh - angle).into());
    app.set_roll_text(format!("{roll:.0}°").into());
    if s.profile.is_some() && vectors.is_none() {
        sample_fault(s, link, "缺少校準所需的重力向量");
        return;
    }
    let input = EngineInput::from_angles(angle, thigh, cfg);
    if s.buf.len() >= SAMPLES {
        s.buf.remove(0);
    }
    s.buf.push(input.sample.value);
    if s.closing
        || s.disconnecting
        || (s.store.active() && !s.running)
        || (s.running && received < s.session_started)
    {
        return;
    }
    if let (true, Some((tv, sv))) = (s.running, vectors) {
        if let Some(reading) = s.slip.push(now_ms, Some(tv), Some(sv)) {
            let feedback_ms = received
                .saturating_duration_since(s.feedback_clock)
                .as_secs_f64()
                * 1000.0;
            if correct_slip(s, &reading) {
                let effects = s.feedback.mount_shift_corrected(feedback_ms);
                s.emit(effects);
            } else {
                if !s.mount_shift {
                    let effects = s.feedback.mount_shift(feedback_ms);
                    s.emit(effects);
                }
                s.mount_shift = true;
            }
        }
    }
    let previous_reps = s.reps;
    let events = s.engine.handle(&input, now_ms);
    for event in &events {
        match event {
            EngineEvent::HoldProgress(p) => s.hold = *p / 100.0,
            EngineEvent::RestCompleted => s.hold = 0.0,
            _ => {}
        }
    }
    let feedback_ms = received
        .saturating_duration_since(s.feedback_clock)
        .as_secs_f64()
        * 1000.0;
    let effects = s.feedback.handle(&events, feedback_ms);
    s.emit(effects);
    s.reps = s.feedback.reps();
    if !s.running {
        s.hold = 0.0;
        return;
    }
    let result = s.store.push_reading(SensorReading {
        knee_angle: angle,
        thigh_angle: thigh,
        shin_angle: thigh - angle,
        knee_roll: roll,
        thigh_roll: raw.thigh_roll,
        shin_roll: raw.shin_roll,
        timestamp: receipt.utc.to_rfc3339_opts(SecondsFormat::Millis, true),
    });
    let result = result.and_then(|_| {
        if previous_reps != s.reps {
            s.store.set_reps(s.reps)
        } else {
            Ok(())
        }
    });
    if let Err(e) = result {
        stop_collection(ui, s);
        storage_error(ui, e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leg3d::{leg3d_points, segment_dir};
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter};

    struct TestPlatform;
    impl Platform for TestPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
        }
    }

    #[test]
    fn the_side_view_stays_on_its_stage_at_any_angle() {
        for knee in (-180..=360).step_by(15) {
            for thigh in (-180..=180).step_by(15) {
                let (path, _, _) = limb_path(f64::from(knee), f64::from(thigh));
                let numbers: Vec<f64> = path
                    .split_whitespace()
                    .filter_map(|t| t.parse().ok())
                    .collect();
                assert_eq!(numbers.len(), 8);
                assert!(
                    numbers.iter().all(|v| (19.9..=280.1).contains(v)),
                    "knee {knee} thigh {thigh}: {path}"
                );
            }
        }
        // An ordinary standing pose is not moved.
        assert_eq!(limb_path(0.0, 0.0).1, (110.0, 40.0));
    }

    /// The pose stage's mouse handling, with events dispatched to Slint directly (default 1280 x 800).
    #[test]
    fn the_pose_stage_zooms_orbits_and_resets() {
        use slint::platform::{PointerEventButton, WindowEvent};
        use slint::{LogicalPosition, PhysicalSize};
        slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
        let ui = MainWindow::new().unwrap();
        ui.window().set_size(PhysicalSize::new(1280, 800));
        ui.show().unwrap();
        let app = ui.global::<App>();
        app.set_conn(2);
        app.set_view(0);
        app.set_pose_view(1);
        let live = ui.global::<Live>();
        let camera = || {
            (
                live.get_cam_yaw(),
                live.get_cam_pitch(),
                live.get_cam_zoom(),
            )
        };
        assert_eq!(camera(), (35.0, 18.0, 1.0));

        let at = |x: f32, y: f32| LogicalPosition::new(x, y);
        let send = |event| ui.window().dispatch_event(event);
        let (x, y) = (1078.0, 450.0);
        let button = PointerEventButton::Left;
        let press = |p| {
            send(WindowEvent::PointerPressed {
                position: p,
                button,
            })
        };
        let release = |p| {
            send(WindowEvent::PointerReleased {
                position: p,
                button,
            })
        };
        let moved = |p| send(WindowEvent::PointerMoved { position: p });

        moved(at(x, y));
        for _ in 0..8 {
            send(WindowEvent::PointerScrolled {
                position: at(x, y),
                delta_x: 0.0,
                delta_y: 120.0,
            });
        }
        assert_eq!(camera().2, 1.2, "wheel zoom stops at the limit");

        press(at(x, y));
        moved(at(x + 50.0, y + 20.0));
        release(at(x + 50.0, y + 20.0));
        let (yaw, pitch, _) = camera();
        assert!(
            (yaw - 65.0).abs() < 0.5 && (pitch - 26.0).abs() < 0.5,
            "{yaw} {pitch}"
        );

        moved(at(x, y));
        for _ in 0..2 {
            press(at(x, y));
            release(at(x, y));
        }
        assert_eq!(camera(), (35.0, 18.0, 1.0), "double click resets");
    }

    /// Owner's list item 5 on the simulated rig: the strap turns 25 deg mid-session, the slip monitor
    /// sees it from the knee repetitions, and the shin definition is carried over so the knee reads
    /// right again (and the roll that the turn produced disappears).
    #[test]
    fn a_slipped_shin_strap_is_detected_and_corrected_during_repetitions() {
        use irms_core::calibration::{knee_signed, limb_angles};
        let store = Store::open(Some(":memory:".into())).unwrap();
        let actions = store.actions().unwrap();
        let index = actions
            .iter()
            .position(|a| a.trigger_type == "joint_angle")
            .unwrap();
        let mut s = Sim::new(store, actions);
        let cfg = action_config(&s.actions, index, AngleLimits::default());
        let calibrated = pipeline::auto_calibrate(&s.rig, &cfg).unwrap();
        s.slip = SlipMonitor::new(Some(calibrated.limbs.shin.hinge));
        s.profile = Some(calibrated.clone());
        s.rig.slip_shin(25.0);

        // Worst knee and shin-roll error over a sweep of poses, for a given profile.
        let error = |p: &irms_core::calibration::CalibrationProfile, rig: &Rig| {
            let (mut knee_err, mut roll): (f64, f64) = (0.0, 0.0);
            for knee in [0.0, 30.0, 60.0, 90.0, 110.0] {
                let (tv, sv) = rig.gravity_abd(0.0, knee, 0.0);
                let got = knee_signed(p.limbs.thigh.as_ref(), &p.limbs.shin, tv, sv);
                knee_err = knee_err.max((got - knee).abs());
                roll = roll.max(limb_angles(&p.limbs.shin, sv).roll.abs());
            }
            (knee_err, roll)
        };
        let (stale_knee, stale_roll) = error(&calibrated, &s.rig);
        assert!(stale_roll > 10.0, "the slip shows as roll: {stale_roll}");

        let mut corrected_at = None;
        for i in 0..(90 * 25) {
            let t = f64::from(i) / 25.0;
            let (hip, knee) = pipeline::pose(Script::Exercise, t, &cfg);
            let (tv, sv) = s.rig.gravity_abd(hip, knee, 0.0);
            if let Some(reading) = s.slip.push(t * 1000.0, Some(tv), Some(sv)) {
                assert!(correct_slip(&mut s, &reading));
                corrected_at = Some(t);
                break;
            }
        }
        let at = corrected_at.expect("the slip monitor reports the turned strap");
        let drift = s.slip_corrected.unwrap();
        assert!((drift - 25.0).abs() < 3.0, "drift {drift}");
        let fixed = s.profile.clone().unwrap();
        let (knee_err, roll) = error(&fixed, &s.rig);
        println!(
            "slip found after {at:.1} s, drift {drift:.1} deg; knee error {stale_knee:.2} -> {knee_err:.2}, \
             roll {stale_roll:.1} -> {roll:.1}"
        );
        assert!(
            knee_err < 1.0 && knee_err <= stale_knee,
            "{knee_err} vs {stale_knee}"
        );
        assert!(roll < 2.0, "roll after correction {roll}");
        // The monitor restarts on the corrected hinge and the quick re-zero wizard uses it too.
        assert_eq!(s.slip.observed_axis(), None);
        assert!(!s.mount_shift);
        // At session end the correction becomes a stored calibration with its own id.
        let old_id = calibrated.id.clone();
        store_slip_correction(&mut s).unwrap();
        let stored = s.store.active_profile().unwrap();
        assert_ne!(stored.id, old_id);
        assert_eq!(stored.limbs.shin.hinge, fixed.limbs.shin.hinge);

        // A narrow sweep (limited range of motion) is never auto-corrected: warn instead.
        let narrow = irms_core::slip_monitor::SlipReading {
            axis_drift_deg: 25.0,
            span_deg: 40.0,
            planarity_deg: 1.0,
        };
        let before = s.profile.clone();
        assert!(!correct_slip(&mut s, &narrow));
        assert_eq!(s.profile, before);
    }

    /// Owner's list item 4: wearing position is not restricted because the calibration defines each
    /// sensor by vectors (hinge axis + reference gravity in that sensor's own frame). Sensors strapped on
    /// at very different angles, including upside down and sideways, all calibrate through the real
    /// wizard logic and then read the knee correctly.
    #[test]
    fn calibration_works_for_any_sensor_orientation() {
        use irms_core::calibration::knee_signed;
        let store = Store::open(Some(":memory:".into())).unwrap();
        let actions = store.actions().unwrap();
        let index = actions
            .iter()
            .position(|a| a.trigger_type == "joint_angle")
            .unwrap();
        let cfg = action_config(&actions, index, AngleLimits::default());
        let mounts = [
            ((0.0, 0.0, 0.0), (0.0, 0.0, 0.0)),
            ((20.0, 35.0, 0.0), (65.0, 0.0, -40.0)),
            ((180.0, 0.0, 0.0), (0.0, 180.0, 0.0)),
            ((90.0, 0.0, 90.0), (-90.0, 30.0, 150.0)),
            ((-120.0, 60.0, 45.0), (135.0, -70.0, -100.0)),
            ((10.0, -80.0, 170.0), (-30.0, 85.0, 20.0)),
        ];
        for (thigh, shin) in mounts {
            let rig = Rig::mounted(thigh, shin);
            let p = pipeline::auto_calibrate(&rig, &cfg)
                .unwrap_or_else(|e| panic!("{thigh:?}/{shin:?}: {e}"));
            for knee in [0.0, 20.0, 45.0, 90.0, 120.0] {
                for hip in [0.0, 30.0] {
                    let (tv, sv) = rig.gravity_abd(hip, knee, 0.0);
                    let got = knee_signed(p.limbs.thigh.as_ref(), &p.limbs.shin, tv, sv);
                    assert!(
                        (got - knee).abs() < 1.0,
                        "{thigh:?}/{shin:?} hip {hip} knee {knee}: read {got:.2}"
                    );
                }
            }
        }
    }

    /// Owner's list item 3: the pose view is 3D, not the sagittal drawing only. Hip abduction shows as
    /// thigh roll and moves the knee sideways; a plain knee bend stays in the sagittal plane.
    #[test]
    fn the_3d_pose_shows_sideways_movement_from_the_calibrated_vectors() {
        use irms_core::calibration::{knee_signed, limb_angles};
        assert_eq!(segment_dir(0.0, 0.0), (0.0, -1.0, 0.0));
        let store = Store::open(Some(":memory:".into())).unwrap();
        let actions = store.actions().unwrap();
        let index = actions
            .iter()
            .position(|a| a.trigger_type == "joint_angle")
            .unwrap();
        let cfg = action_config(&actions, index, AngleLimits::default());
        let rig = Rig::new();
        let p = pipeline::auto_calibrate(&rig, &cfg).unwrap();
        let thigh_frame = p.limbs.thigh.as_ref().unwrap();
        let pose = |hip: f64, knee: f64, abd: f64| {
            let (tv, sv) = rig.gravity_abd(hip, knee, abd);
            let k = knee_signed(Some(thigh_frame), &p.limbs.shin, tv, sv);
            let t = limb_angles(thigh_frame, tv);
            let sr = limb_angles(&p.limbs.shin, sv).roll;
            (k, t.pitch, t.roll, sr)
        };
        // Knee bend only: no sideways component anywhere.
        let (k, tp, tr, sr) = pose(0.0, 60.0, 0.0);
        assert!((k - 60.0).abs() < 1.0 && tr.abs() < 1.0 && sr.abs() < 1.0);
        let flat = leg3d_points(k, tp, tr, sr);
        assert!(flat.iter().all(|pt| (pt.2 - 0.25).abs() < 0.02), "{flat:?}");
        // 20 deg hip abduction: the thigh reads about 20 deg of roll and the knee leaves the plane.
        let (k, tp, tr, sr) = pose(0.0, 30.0, 20.0);
        assert!((tr.abs() - 20.0).abs() < 2.0, "thigh roll {tr}");
        let _ = sr;
        // Signed outward for the worn side, so abduction moves the knee away from the pelvis (+z),
        // and the same raw tilt on a right-leg profile flips to keep that meaning.
        let (tv, sv) = rig.gravity_abd(0.0, 30.0, 20.0);
        let (out_thigh, out_shin) = outward_rolls(&p, tv, sv);
        assert!(out_thigh > 18.0, "abduction reads outward: {out_thigh}");
        let open = leg3d_points(k, tp, out_thigh, out_shin);
        assert!(open[1].2 - 0.25 > 0.3, "knee moves outward: {open:?}");
        let mut right = p.clone();
        right.roll_sign.thigh = right.roll_sign.thigh.map(|s| -s);
        right.roll_sign.shin = right.roll_sign.shin.map(|s| -s);
        assert!((outward_rolls(&right, tv, sv).0 + out_thigh).abs() < 1e-9);
    }

    #[test]
    fn calibrated_packets_preserve_order_and_interrupt_holds() {
        slint::platform::set_platform(Box::new(TestPlatform)).unwrap();
        let ui = MainWindow::new().unwrap();
        let store = Store::open(Some(":memory:".into())).unwrap();
        let actions = store.actions().unwrap();
        let index = actions
            .iter()
            .position(|a| a.trigger_type == "joint_angle")
            .unwrap();
        let mut s = Sim::new(store, actions);
        let cfg = action_config(&s.actions, index, AngleLimits::default());
        s.profile = Some(pipeline::auto_calibrate(&s.rig, &cfg).unwrap());
        let app = ui.global::<App>();
        app.set_conn(2);
        app.set_valid_angle(true);
        app.set_action_index(index as i32);
        start_session(&ui, &mut s, false);
        let start = s.session_started;
        let mut link = RealLink::default();
        let wall = Utc::now();
        let ParsedPacket::Angles { raw, .. } =
            parse_angle_packet(&pipeline::packet(&s.rig, 0.0, cfg.target_angle))
        else {
            panic!()
        };
        let deliver = |s: &mut Sim, link: &mut RealLink, ms: u64, packet: RawAngles| {
            accept_sample(
                &ui,
                s,
                link,
                &cfg,
                packet,
                Receipt {
                    monotonic: start + Duration::from_millis(ms),
                    utc: wall + chrono::Duration::milliseconds(ms as i64),
                },
                start,
            );
        };
        deliver(&mut s, &mut link, 0, raw);
        deliver(&mut s, &mut link, 4000, raw);
        assert_eq!(s.reps, 0);
        deliver(&mut s, &mut link, 4020, raw);
        sample_fault(&mut s, &mut link, "ERR:1");
        assert_eq!(s.engine.phase(), EnginePhase::Idle);
        deliver(&mut s, &mut link, 4040, raw);
        let mut missing = raw;
        missing.shin_accel = None;
        deliver(&mut s, &mut link, 4060, missing);
        assert_eq!(s.engine.phase(), EnginePhase::Idle);
        let sessions = VecModel::default();
        assert!(finish_session(&ui, &mut s, &sessions));
        let session = s.store.sessions().unwrap().remove(0);
        assert_eq!(session.source, "device");
        assert_eq!(session.reps_completed, 0);
        assert!(s.store.review(&session).contains("4 筆讀數"));
        // 完整一回合後回位必須清掉進度；停止也不能留下 RestPending。
        start_session(&ui, &mut s, false);
        for i in 0..101 {
            deliver(&mut s, &mut link, 8000 + i * 40, raw);
        }
        assert_eq!(s.reps, 1);
        assert_eq!(s.engine.phase(), EnginePhase::RestPending);
        let ParsedPacket::Angles { raw: resting, .. } =
            parse_angle_packet(&pipeline::packet(&s.rig, 0.0, 0.0))
        else {
            panic!()
        };
        for i in 0..25 {
            deliver(&mut s, &mut link, 12040 + i * 40, resting);
        }
        assert_eq!(s.engine.phase(), EnginePhase::Idle);
        assert_eq!(s.hold, 0.0);
        assert!(finish_session(&ui, &mut s, &sessions));
        assert_eq!(s.engine.phase(), EnginePhase::Idle);
        assert!(!s.alarm);
        // 儲存與判定必須使用相同的鉗制值，而非留下不可能重現的處方快照。
        s.actions[index].target_angle = f64::NAN;
        s.actions[index].tolerance = -1.0;
        s.actions[index].hold_time_ms = 0;
        start_session(&ui, &mut s, false);
        let effective = s.cfg.unwrap();
        assert_eq!(
            (
                effective.target_angle,
                effective.tolerance,
                effective.hold_time_ms
            ),
            (45.0, 1.0, 500.0)
        );
        assert!(finish_session(&ui, &mut s, &sessions));
        let saved = s
            .store
            .sessions()
            .unwrap()
            .into_iter()
            .max_by_key(|row| row.id)
            .unwrap();
        assert_eq!(
            (saved.target_angle, saved.tolerance, saved.hold_time_ms),
            (Some(45.0), Some(1.0), Some(500))
        );
        // Android stop: the running session ends and is saved.
        let before = s.store.sessions().unwrap().len();
        start_session(&ui, &mut s, false);
        let stopped = interrupt_for_stop(&ui, &mut s, &sessions);
        assert_eq!(stopped.session, Some(true));
        assert!(!s.running && !s.store.active());
        let rows = s.store.sessions().unwrap();
        assert_eq!(rows.len(), before + 1);
        assert!(rows.iter().all(|row| row.end_time.is_some()));
        // An idle connection is reported so that it gets released; without a link nothing is.
        let idle = interrupt_for_stop(&ui, &mut s, &sessions);
        assert_eq!(
            idle,
            Interrupted {
                linked: true,
                ..Interrupted::default()
            }
        );
        assert!(stop_notice(&idle, Some(true)).contains("中斷連線"));
        assert!(stop_notice(&idle, None).contains("中斷連線"));
        app.set_conn(0);
        assert_eq!(
            interrupt_for_stop(&ui, &mut s, &sessions),
            Interrupted::default()
        );
        s.connection_generation = Some(1);
        assert!(interrupt_for_stop(&ui, &mut s, &sessions).linked);
        s.connection_generation = None;
        app.set_conn(2);
        // A wearing check, a wizard and a connection attempt are cancelled.
        let cancelled = Interrupted {
            session: None,
            work: true,
            linked: true,
        };
        s.wearing = Some(WearingCheck::new(s.profile.clone().unwrap()));
        app.set_wearing_open(true);
        assert_eq!(interrupt_for_stop(&ui, &mut s, &sessions), cancelled);
        assert!(s.wearing.is_none() && !app.get_wearing_open());
        app.set_wizard_open(true);
        assert_eq!(interrupt_for_stop(&ui, &mut s, &sessions), cancelled);
        assert!(!app.get_wizard_open());
        app.set_conn(1);
        assert_eq!(
            interrupt_for_stop(&ui, &mut s, &sessions),
            Interrupted {
                session: None,
                work: true,
                linked: false,
            }
        );
        app.set_conn(2);
        assert!(stop_notice(&stopped, Some(false)).contains("無法確認"));
        // Export opens another screen on Android: allowed with an idle link, refused while busy.
        assert!(!export_would_interrupt(&ui, &s));
        app.set_conn(1);
        assert!(export_would_interrupt(&ui, &s));
        app.set_conn(2);
        start_session(&ui, &mut s, false);
        assert!(s.store.active() && export_would_interrupt(&ui, &s));
        assert!(finish_session(&ui, &mut s, &sessions));
        action_ui::exercise_crud_and_confirmation_flow(&ui);
        range_ui::exercise_flow(&ui);
        share_ui::exercise_viewer_refresh(&ui);
        a_failed_slip_correction_save_stays_on_screen(&ui);

        // 穿戴檢查：與校準一致時直接開始療程；位置不同時留在檢查畫面，由使用者決定。
        let profile = s.profile.clone().unwrap();
        let hold_pose = |s: &mut Sim, link: &mut RealLink, shin: Vec3| {
            let mut ms = 20_000u64;
            while s.wearing.as_ref().is_some_and(WearingCheck::sampling) {
                ms += 40;
                let vec = |v: Vec3| irms_core::protocol::AccelVector {
                    x: v.x,
                    y: v.y,
                    z: v.z,
                };
                let mut r = raw;
                r.thigh_accel = Some(vec(profile.reference.thigh));
                r.shin_accel = Some(vec(shin));
                accept_sample(
                    &ui,
                    s,
                    link,
                    &cfg,
                    r,
                    Receipt {
                        monotonic: start + Duration::from_millis(ms),
                        utc: wall + chrono::Duration::milliseconds(ms as i64),
                    },
                    start,
                );
                // The wizard clock in `accept_sample` is the receipt time since `start`; the check began
                // at the same clock, so it finishes after SAMPLE_MS of receipts.
                let _ = ms;
            }
        };
        s.wearing = Some(WearingCheck::new(profile.clone()));
        s.wearing.as_mut().unwrap().begin(20_000.0);
        app.set_wearing_open(true);
        hold_pose(&mut s, &mut link, profile.reference.shin);
        assert!(s.wearing.is_none(), "matching pose closes the check");
        assert!(!app.get_wearing_open());
        assert!(s.store.active(), "and starts the session");
        assert!(finish_session(&ui, &mut s, &sessions));
        // A pose 40 degrees off the reference does not start anything.
        let shifted = {
            let a = profile.limbs.shin.hinge;
            let v = profile.reference.shin;
            let (sn, c) = 40f64.to_radians().sin_cos();
            let k = Vec3 {
                x: a.y * v.z - a.z * v.y,
                y: a.z * v.x - a.x * v.z,
                z: a.x * v.y - a.y * v.x,
            };
            let d = (a.x * v.x + a.y * v.y + a.z * v.z) * (1.0 - c);
            Vec3 {
                x: v.x * c + k.x * sn + a.x * d,
                y: v.y * c + k.y * sn + a.y * d,
                z: v.z * c + k.z * sn + a.z * d,
            }
        };
        s.wearing = Some(WearingCheck::new(profile.clone()));
        s.wearing.as_mut().unwrap().begin(20_000.0);
        hold_pose(&mut s, &mut link, shifted);
        assert!(s.wearing.is_some(), "a shifted sensor waits for the wearer");
        assert_eq!(
            s.wearing.as_ref().unwrap().verdict(),
            Some(&Verdict::TooFar)
        );
        assert!(!s.store.active());
    }

    /// Part of the window test above (one window per test process).
    fn a_failed_slip_correction_save_stays_on_screen(ui: &MainWindow) {
        let store = Store::open(Some(":memory:".into())).unwrap();
        let actions = store.actions().unwrap();
        let mut s = Sim::new(store, actions);
        let cfg = action_config(&s.actions, 0, AngleLimits::default());
        s.profile = Some(pipeline::auto_calibrate(&s.rig, &cfg).unwrap());
        let calibration = serde_json::to_value(&s.profile).unwrap();
        let action = s.actions[0].clone();
        s.store
            .start_session(&action, &AngleLimits::default(), calibration, true)
            .unwrap();
        s.slip_corrected = Some(20.0);
        s.store.fail_next_mutation_snapshot();
        assert!(finish_session(ui, &mut s, &VecModel::default()));
        let shown = ui.global::<App>().get_storage_error();
        assert!(shown.starts_with("無法儲存自動修正後的校準:"), "{shown}");
    }

    #[test]
    fn only_an_unexpected_link_loss_starts_an_auto_reconnect() {
        assert!(should_auto_reconnect(
            Some("notification_stream_ended"),
            false,
            false,
            false
        ));
        assert!(
            !should_auto_reconnect(Some("manual"), false, false, false),
            "the wearer disconnected"
        );
        assert!(
            !should_auto_reconnect(Some("notification_stream_ended"), true, false, false),
            "disconnect in progress"
        );
        assert!(
            !should_auto_reconnect(Some("notification_stream_ended"), false, true, false),
            "window closing"
        );
        assert!(!should_auto_reconnect(None, false, false, false));
        // Between stop and resume a lost link stays lost, also when the event is handled later.
        let mut away = Away::default();
        let before = Instant::now();
        assert!(!away.covers(before));
        away.leave();
        assert!(away.covers(Instant::now()));
        let during = Instant::now();
        away.come_back();
        assert!(away.covers(during));
        std::thread::sleep(Duration::from_millis(2));
        assert!(!away.covers(Instant::now()));
        assert!(!should_auto_reconnect(
            Some("notification_stream_ended"),
            false,
            false,
            away.covers(during)
        ));
    }

    #[test]
    fn every_export_outcome_has_a_visible_message() {
        use platform::ExportResult;
        let saved = ExportResult::from_status(0, "irms.csv".into());
        assert_eq!(export_result_text(&saved), "已匯出:irms.csv");
        let cancelled = ExportResult::from_status(1, String::new());
        assert!(export_result_text(&cancelled).contains("已取消"));
        let failed = ExportResult::from_status(2, "java.io.IOException: boom".into());
        let text = export_result_text(&failed);
        assert!(text.starts_with("匯出失敗:") && text.contains("E-CSV00"));
        assert!(!text.contains("java"));
    }

    #[test]
    fn a_second_export_is_refused_until_the_first_result_is_taken() {
        use platform::{ExportResult, ExportSlot};
        let mut slot = ExportSlot::new();
        assert!(slot.begin());
        assert!(!slot.begin(), "picker open");
        assert_eq!(slot.take(), None);
        assert!(!slot.begin(), "still copying");
        slot.finish(ExportResult::Cancelled);
        assert!(!slot.begin(), "result not shown yet");
        assert_eq!(slot.take(), Some(ExportResult::Cancelled));
        assert!(slot.begin());
        slot.abort();
        assert!(slot.begin(), "a failed start frees it");
        // A result delivered to a restarted process, which never called begin.
        let mut restarted = ExportSlot::new();
        restarted.finish(ExportResult::Cancelled);
        assert!(!restarted.begin());
    }

    /// Android stop (or "取消連線") right after the connect request, before its task has run. The
    /// current-thread runtime starts the task only after the disconnect has retired it, so no
    /// Bluetooth work happens.
    #[test]
    fn a_stop_before_the_connect_task_starts_cancels_the_attempt() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let host = NativeHost {
            tx,
            state: Arc::new(BleState::default()),
            rt: rt.handle().clone(),
            telemetry: Arc::new(irms_core::telemetry::TelemetryState::default()),
            epoch: Arc::new(AtomicU64::new(0)),
        };
        let attempt = spawn_connect(&host);
        rt.block_on(async {
            // What `release_device` runs when there is no link yet.
            ble::ble_disconnect(&host, &host.state).await.unwrap();
            tokio::time::timeout(Duration::from_secs(5), attempt)
                .await
                .expect("the cancelled attempt went on to use Bluetooth")
                .unwrap();
        });
        let events: Vec<String> = rx.try_iter().map(|(_, event, _)| event).collect();
        // Only the disconnect's own state reset: no connection and no failure.
        assert_eq!(events, vec!["ble:connection"]);
    }

    /// Needs a machine where Bluetooth cannot connect (radio off, no adapter, or no IRMS device nearby): every
    /// attempt then fails, so the loop must report each attempt and then give up. Run by hand:
    /// `cargo test auto_reconnect -- --ignored`. A manual action must stop a running loop.
    #[test]
    #[ignore]
    fn auto_reconnect_reports_each_attempt_then_gives_up_and_a_manual_action_stops_it() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (tx, rx) = mpsc::channel();
        let host = NativeHost {
            tx,
            state: Arc::new(BleState::default()),
            rt: rt.handle().clone(),
            telemetry: Arc::new(irms_core::telemetry::TelemetryState::default()),
            epoch: Arc::new(AtomicU64::new(0)),
        };
        start_auto_reconnect_with(&host, 3, Duration::from_millis(20));
        let mut seen = Vec::new();
        while let Ok((_, event, payload)) = rx.recv_timeout(Duration::from_secs(90)) {
            seen.push((event.clone(), payload.clone()));
            if event == "native:connect-failed" {
                break;
            }
        }
        let attempts: Vec<u64> = seen
            .iter()
            .filter(|(e, _)| e == "native:reconnecting")
            .map(|(_, p)| p["attempt"].as_u64().unwrap())
            .collect();
        assert_eq!(attempts, vec![1, 2, 3], "{seen:?}");
        let last = seen.last().unwrap();
        assert_eq!(last.0, "native:connect-failed");
        assert!(last.1.as_str().unwrap().contains("自動重新連線失敗"));
        // A manual action bumps the epoch: a loop started before it must not report another attempt.
        start_auto_reconnect_with(&host, 3, Duration::from_millis(300));
        let first = rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(first.2["attempt"].as_u64(), Some(1));
        host.epoch.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(Duration::from_secs(5));
        let later: Vec<String> = rx.try_iter().map(|(_, e, _)| e).collect();
        assert!(
            !later
                .iter()
                .any(|e| e == "native:reconnecting" || e == "native:connect-failed"),
            "a stopped loop stays quiet: {later:?}"
        );
    }
}
