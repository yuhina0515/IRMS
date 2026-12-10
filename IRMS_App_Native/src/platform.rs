//! Differences between the Windows desktop program and the Android app. The rest of the crate stays
//! platform free; Android-only startup (data directory, JNI setup for Bluetooth) lives here.

#[cfg(not(target_os = "android"))]
use std::path::PathBuf;

/// Command-line switches. Android has no command line: a debuggable build can pass them through the
/// `IRMS_ARGS` environment variable, which MainActivity sets from a launch extra.
pub fn args() -> Vec<String> {
    #[cfg(not(target_os = "android"))]
    {
        std::env::args().collect()
    }
    #[cfg(target_os = "android")]
    {
        let extra = std::env::var("IRMS_ARGS").unwrap_or_default();
        std::iter::once("irms".to_string())
            .chain(extra.split_whitespace().map(String::from))
            .collect()
    }
}

/// The tokio runtime the program runs on. On Android, btleplug calls into Java from whatever thread
/// polls its futures, so every runtime thread has to attach itself to the JVM.
pub fn runtime_builder() -> tokio::runtime::Builder {
    #[allow(unused_mut)]
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    #[cfg(target_os = "android")]
    builder.on_thread_start(android::attach_current_thread);
    builder
}

/// Notices for a Bluetooth state the wearer has to fix; shown as they are (error_text::APP_NOTICES).
pub const BLUETOOTH_PERMISSION_NOTICE: &str =
    "尚未允許「附近的裝置」權限。請允許後再按一次「連線裝置」;若沒有跳出詢問,請到系統設定的應用程式權限開啟";
pub const BLUETOOTH_OFF_NOTICE: &str = "手機藍牙沒有開啟。請開啟藍牙後再按「連線裝置」";
/// Android 11 and older scan only with the location permission and location services on.
pub const LOCATION_PERMISSION_NOTICE: &str =
    "尚未允許「位置」權限(這個 Android 版本掃描藍牙需要它)。請允許後再按「連線裝置」;若沒有跳出詢問,請到系統設定的應用程式權限開啟";
pub const LOCATION_OFF_NOTICE: &str =
    "手機的定位服務沒有開啟(這個 Android 版本掃描藍牙需要它)。請開啟定位後再按「連線裝置」";

/// Checked before every scan or connect. On Android a scan without the permission throws inside
/// btleplug and aborts the process, so it must not start.
pub fn bluetooth_ready() -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        android::bluetooth_ready()
    }
    #[cfg(not(target_os = "android"))]
    {
        Ok(())
    }
}

/// Where the user wants an exported CSV; `None` cancels.
#[cfg(windows)]
pub fn save_csv_path(name: &str) -> Option<PathBuf> {
    rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter("CSV", &["csv"])
        .save_file()
}

/// No file dialog outside Windows; Android exports through `start_export` instead.
#[cfg(not(any(windows, target_os = "android")))]
pub fn save_csv_path(_name: &str) -> Option<PathBuf> {
    None
}

#[cfg(target_os = "android")]
pub use android::{
    data_dir, keep_stop_notice, on_lifecycle, start_export, take_export_result, take_stop_notice,
};

/// How an export through the Android document picker ended.
#[cfg(any(target_os = "android", test))]
#[derive(Debug, PartialEq)]
pub enum ExportResult {
    /// The name of the written document.
    Saved(String),
    Cancelled,
    /// The raw error.
    Failed(String),
}

/// One export at a time: the pending file is shared, so it is claimed from before it is written
/// until the result has been taken.
#[cfg(any(target_os = "android", test))]
#[derive(Default)]
pub struct ExportSlot {
    busy: bool,
    result: Option<ExportResult>,
}

#[cfg(any(target_os = "android", test))]
impl ExportSlot {
    pub const fn new() -> Self {
        Self {
            busy: false,
            result: None,
        }
    }
    /// False while an earlier export is open, copying or not yet shown.
    pub fn begin(&mut self) -> bool {
        !std::mem::replace(&mut self.busy, true)
    }
    /// The export could not be started.
    pub fn abort(&mut self) {
        self.busy = false;
    }
    /// Also claims the slot: after a process restart there was no `begin`.
    pub fn finish(&mut self, result: ExportResult) {
        self.busy = true;
        self.result = Some(result);
    }
    pub fn take(&mut self) -> Option<ExportResult> {
        let result = self.result.take();
        if result.is_some() {
            self.busy = false;
        }
        result
    }
}

#[cfg(any(target_os = "android", test))]
impl ExportResult {
    /// `status` as MainActivity reports it: 0 saved, 1 cancelled, anything else failed.
    pub fn from_status(status: i32, detail: String) -> Self {
        match status {
            0 => Self::Saved(detail),
            1 => Self::Cancelled,
            _ => Self::Failed(detail),
        }
    }
}

/// The activity left the screen (`Stopped`; not a mere pause) or came back.
#[cfg(target_os = "android")]
#[derive(Clone, Copy)]
pub enum Lifecycle {
    Stopped,
    Resumed,
}

#[cfg(target_os = "android")]
mod android {
    use slint::android::android_activity::{MainEvent, PollEvent};
    use std::cell::RefCell;
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::path::PathBuf;
    use std::sync::{Mutex, OnceLock};

    static JVM: OnceLock<jni::JavaVM> = OnceLock::new();
    static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
    // Looked up in JNI_OnLoad: native threads cannot find the app's classes by name.
    static ACTIVITY_CLASS: OnceLock<jni::objects::GlobalRef> = OnceLock::new();
    const ACTIVITY: &str = "com/irms/app/nativeapp/MainActivity";

    pub fn bluetooth_ready() -> Result<(), String> {
        // MainActivity.bluetoothState: 0 ready, 1 nearby-devices permission missing (asks again),
        // 2 Bluetooth off, 3 location permission missing (asks again), 4 location services off.
        let state = || -> Option<i32> {
            let env = JVM.get()?.attach_current_thread_permanently().ok()?;
            let class = jni::objects::JClass::from(ACTIVITY_CLASS.get()?.as_obj().into_inner());
            let state = env.call_static_method(class, "bluetoothState", "()I", &[]);
            if env.exception_check().unwrap_or(true) {
                let _ = env.exception_clear();
                return None;
            }
            state.ok()?.i().ok()
        };
        match state() {
            Some(0) => Ok(()),
            Some(2) => Err(super::BLUETOOTH_OFF_NOTICE.into()),
            Some(3) => Err(super::LOCATION_PERMISSION_NOTICE.into()),
            Some(4) => Err(super::LOCATION_OFF_NOTICE.into()),
            Some(_) => Err(super::BLUETOOTH_PERMISSION_NOTICE.into()),
            None => {
                log(ERROR, "Bluetooth state check failed");
                Err("Bluetooth state check failed".into())
            }
        }
    }

    type LifecycleHandler = Box<dyn Fn(super::Lifecycle)>;
    thread_local! {
        // Set and called on the thread that runs the event loop.
        static LIFECYCLE: RefCell<Option<LifecycleHandler>> = const { RefCell::new(None) };
    }

    pub fn on_lifecycle(handler: impl Fn(super::Lifecycle) + 'static) {
        LIFECYCLE.set(Some(Box::new(handler)));
    }

    fn lifecycle(event: &PollEvent<'_>) {
        let event = match event {
            PollEvent::Main(MainEvent::Stop) => super::Lifecycle::Stopped,
            PollEvent::Main(MainEvent::Resume { .. }) => super::Lifecycle::Resumed,
            _ => return,
        };
        LIFECYCLE.with_borrow(|handler| {
            if let Some(handler) = handler {
                handler(event);
            }
        });
    }

    /// The app-private files directory (database, preferences, error log, content packs).
    pub fn data_dir() -> Option<PathBuf> {
        DATA_DIR.get().cloned()
    }

    fn stop_notice_file() -> Option<PathBuf> {
        data_dir().map(|dir| dir.join("stop-notice.txt"))
    }

    /// Keeps the "why the session ended" text for a launch after the process was ended.
    pub fn keep_stop_notice(text: &str) {
        if let Some(Err(e)) = stop_notice_file().map(|file| std::fs::write(file, text)) {
            log(ERROR, &format!("stop notice not kept: {e}"));
        }
    }

    pub fn take_stop_notice() -> Option<String> {
        let file = stop_notice_file()?;
        let text = std::fs::read_to_string(&file).ok()?;
        let _ = std::fs::remove_file(&file);
        Some(text)
    }

    /// Filled by MainActivity on its own thread, read by the UI timer. Process wide, so a result that
    /// reaches a restarted process before its window exists is kept too.
    static EXPORT: Mutex<super::ExportSlot> = Mutex::new(super::ExportSlot::new());
    /// MainActivity copies this file into the document the user picks.
    const EXPORT_FILE: &str = "export-pending.csv";

    fn export_slot() -> std::sync::MutexGuard<'static, super::ExportSlot> {
        EXPORT.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Calls a static MainActivity method that returns a boolean, or nothing (`()V` gives true).
    fn call_activity(method: &str, name: Option<&str>) -> Result<bool, String> {
        let env = JVM
            .get()
            .ok_or("no Java VM")?
            .attach_current_thread_permanently()
            .map_err(|e| e.to_string())?;
        let class = jni::objects::JClass::from(
            ACTIVITY_CLASS
                .get()
                .ok_or("no activity class")?
                .as_obj()
                .into_inner(),
        );
        let value = match name {
            Some(name) => {
                let name = env.new_string(name).map_err(|e| e.to_string())?;
                let name = env.auto_local(name);
                env.call_static_method(
                    class,
                    method,
                    "(Ljava/lang/String;)Z",
                    &[name.as_obj().into()],
                )
            }
            None => env.call_static_method(class, method, "()Z", &[]),
        };
        if env.exception_check().unwrap_or(true) {
            let _ = env.exception_clear();
            return Err(format!("{method} threw"));
        }
        value.and_then(|value| value.z()).map_err(|e| e.to_string())
    }

    /// Writes the text to app-private storage and opens the system "create document" picker; the
    /// outcome arrives through `take_export_result`. No storage permission is involved.
    /// `Ok(false)`: an earlier export is still under way and nothing was touched.
    pub fn start_export(name: &str, text: &str) -> Result<bool, String> {
        if !export_slot().begin() {
            return Ok(false);
        }
        let started = open_picker(name, text);
        if !matches!(started, Ok(true)) {
            export_slot().abort();
        }
        started
    }

    fn open_picker(name: &str, text: &str) -> Result<bool, String> {
        let dir = data_dir().ok_or("no app data directory")?;
        // Java also knows about a copy started before this process had any state.
        if !call_activity("reserveExport", None)? {
            return Ok(false);
        }
        let opened = std::fs::write(dir.join(EXPORT_FILE), text)
            .map_err(|e| e.to_string())
            .and_then(|()| match call_activity("exportCsv", Some(name))? {
                true => Ok(true),
                false => Err("the file picker could not be opened".into()),
            });
        if opened.is_err() {
            let _ = call_activity("releaseExport", None);
        }
        opened
    }

    pub fn take_export_result() -> Option<super::ExportResult> {
        export_slot().take()
    }

    /// `MainActivity.nativeExportDone`.
    #[no_mangle]
    pub extern "system" fn Java_com_irms_app_nativeapp_MainActivity_nativeExportDone(
        env: jni::JNIEnv,
        _class: jni::objects::JClass,
        status: jni::sys::jint,
        detail: jni::objects::JString,
    ) {
        let detail = env.get_string(detail).map(String::from).unwrap_or_default();
        export_slot().finish(super::ExportResult::from_status(status, detail));
    }

    pub fn attach_current_thread() {
        if let Some(vm) = JVM.get() {
            let _ = vm.attach_current_thread_permanently();
        }
    }

    extern "C" {
        fn _exit(status: c_int) -> !;
    }

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(priority: c_int, tag: *const c_char, text: *const c_char) -> c_int;
    }

    const INFO: c_int = 4;
    const ERROR: c_int = 6;

    fn log(priority: c_int, message: &str) {
        let text = CString::new(message.replace('\0', " ")).unwrap_or_default();
        // SAFETY: both pointers are NUL-terminated strings that outlive the call.
        unsafe { __android_log_write(priority, c"IRMS".as_ptr(), text.as_ptr()) };
    }

    /// Runs when MainActivity calls `System.loadLibrary`: btleplug (droidplug) resolves its Java
    /// classes here, while the app's class loader is current.
    #[no_mangle]
    pub extern "system" fn JNI_OnLoad(vm: jni::JavaVM, _reserved: *const c_void) -> jni::sys::jint {
        std::panic::set_hook(Box::new(|info| log(ERROR, &format!("panic: {info}"))));
        match vm.get_env() {
            Ok(env) => {
                match env
                    .find_class(ACTIVITY)
                    .and_then(|class| env.new_global_ref(class))
                {
                    Ok(class) => {
                        let _ = ACTIVITY_CLASS.set(class);
                    }
                    Err(e) => log(ERROR, &format!("JNI_OnLoad: no activity class: {e}")),
                }
                match jni_utils::init(&env)
                    .map_err(|e| e.to_string())
                    .and_then(|()| btleplug::platform::init(&env).map_err(|e| e.to_string()))
                {
                    Ok(()) => log(INFO, "Bluetooth bridge initialised"),
                    Err(e) => log(
                        ERROR,
                        &format!("Bluetooth bridge failed to initialise: {e}"),
                    ),
                }
            }
            Err(e) => log(ERROR, &format!("JNI_OnLoad: no JNIEnv: {e}")),
        }
        // SAFETY: the pointer comes from the live JavaVM handed to us; a JavaVM is process wide.
        if let Ok(vm) = unsafe { jni::JavaVM::from_raw(vm.get_java_vm_pointer()) } {
            let _ = JVM.set(vm);
        }
        jni::sys::JNI_VERSION_1_6
    }

    #[no_mangle]
    fn android_main(app: slint::android::AndroidApp) {
        if let Some(dir) = app.internal_data_path() {
            let _ = DATA_DIR.set(dir);
        }
        if let Err(e) = slint::android::init_with_event_listener(app, lifecycle) {
            log(ERROR, &format!("Slint backend failed to start: {e}"));
        } else {
            log(INFO, "starting");
            match crate::run() {
                Ok(()) => log(INFO, "event loop ended"),
                Err(e) => log(ERROR, &format!("stopped with an error: {e}")),
            }
        }
        // The Slint platform can be set up once per process; the next launch needs a new one.
        // `_exit` skips the C++ static destructors: with render threads still alive they crash
        // (seen in the emulator's EGL library). The database is already closed here.
        // SAFETY: ends the process without returning; nothing is left to flush.
        unsafe { _exit(0) };
    }
}
