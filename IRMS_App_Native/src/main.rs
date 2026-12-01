#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
// Desktop entry point. The program lives in lib.rs, which the Android build links as a library.

fn main() -> Result<(), slint::PlatformError> {
    irms_app_native::run()
}
