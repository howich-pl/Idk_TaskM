#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod model; mod native; mod pdh; mod sensors; mod fps; mod sampler; mod app; mod perf; mod overlay;

use windows::core::w;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE};

pub const TITLE: &str = "Rust Task Manager";

fn main() -> eframe::Result<()> {
    std::panic::set_hook(Box::new(|info| model::log_line(&format!("panic: {}", info))));
    model::log_line("Запуск Rust Task Manager");
    let elevated_restart = std::env::args().any(|a| a == "--elevated-restart");
    unsafe {
        // При UAC-перезапуске старый экземпляр ещё держит mutex.
        // Новый экземпляр обязан продолжить запуск, иначе старый закроется,
        // а повышенный процесс сразу завершится.
        let _m = CreateMutexW(None, false, w!("RTM_SingleInstance_v1"));
        if GetLastError() == ERROR_ALREADY_EXISTS && !elevated_restart {
            if let Ok(h) = native::find_window(TITLE) {
                if h != HWND(std::ptr::null_mut()) { let _ = ShowWindow(h, SW_RESTORE); let _ = SetForegroundWindow(h); }
            }
            return Ok(());
        }
    }
    let settings = model::Settings::load();
    let visible = !settings.start_hidden;
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([720.0, 460.0])
            .with_resizable(true)
            .with_visible(visible),
        ..Default::default()
    };
    eframe::run_native(TITLE, opts, Box::new(|cc| Ok(Box::new(app::TaskApp::new(cc)))))
}