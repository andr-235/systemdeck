pub mod cleaner;
pub mod ipc;
pub mod monitoring;
pub mod security;
pub mod storage;
pub mod system;
pub mod util;

use std::sync::Arc;

use tauri::Manager;
use tauri::WebviewWindowBuilder;
use tauri::webview::{NewWindowResponse, PermissionResponse};

use crate::ipc::state::AppState;
use crate::security::navigation::is_allowed_url;
use crate::util::logger;

macro_rules! register_handlers {
    ($builder:expr $(, $extra:path)* $(,)?) => {
        $builder.invoke_handler(tauri::generate_handler![
            ipc::ping::ping,
            ipc::cpu_info::cpu_info,
            ipc::system_info::system_info,
            ipc::gpu_info::gpu_info,
            ipc::report::report_renderer_error,
            ipc::live::live_subscribe,
            ipc::live::live_unsubscribe,
            ipc::process_terminate::process_terminate,
            ipc::storage_scan::storage_scan_start,
            ipc::storage_scan::storage_scan_get,
            ipc::storage_scan::storage_scan_cancel,
            ipc::cleaner::cleaner_preview,
            ipc::cleaner::cleaner_delete,
            ipc::cleaner::cleaner_cancel
            $(, $extra)*
        ])
    };
}

pub fn run() {
    let logger = logger::global_logger();
    let state = AppState::new(Arc::clone(&logger));
    let live_runtime = ipc::live::LiveRuntime::new(state.live_collector());
    let process_runtime = ipc::process_snapshot::ProcessRuntime::new(
        state.process_monitor_arc(),
        Arc::clone(&logger),
    );
    #[cfg(debug_assertions)]
    let smoke = ipc::smoke::smoke_enabled();
    #[cfg(not(debug_assertions))]
    let smoke = false;

    let builder = tauri::Builder::default()
        .manage(state)
        .manage(live_runtime)
        .manage(process_runtime);
    #[cfg(debug_assertions)]
    let builder = register_handlers!(builder, ipc::smoke::smoke_report);
    #[cfg(not(debug_assertions))]
    let builder = register_handlers!(builder);

    builder
        .setup(move |app| {
            let state = app.state::<AppState>();
            app.manage(ipc::storage_scan::StorageRuntime::new(
                app.handle().clone(),
                state.logger_arc(),
            ));
            app.manage(ipc::cleaner::cleaner_runtime(
                app.handle().clone(),
                state.logger_arc(),
            ));
            let temperature_monitor = state.temperature_monitor_arc();
            if let Err(error) = std::thread::Builder::new()
                .name("temperature-probe".to_owned())
                .spawn(move || {
                    let _ = temperature_monitor.probe();
                })
            {
                state.logger().error(
                    "monitoring",
                    "temperature probe thread failed to start",
                    Some(&serde_json::json!({ "error": error.to_string() })),
                );
            }
            let config = app
                .config()
                .app
                .windows
                .iter()
                .find(|window| window.label == "main")
                .cloned()
                .ok_or_else(|| std::io::Error::other("main window config is missing"))?;
            let allow_dev = cfg!(debug_assertions);
            #[allow(unused_mut)]
            let mut window_builder = WebviewWindowBuilder::from_config(app.handle(), &config)?
                .on_navigation(move |url| is_allowed_url(url, allow_dev))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .on_download(|_, _| false)
                .on_permission_request(|_, _| PermissionResponse::Deny);
            #[cfg(debug_assertions)]
            if smoke {
                window_builder =
                    window_builder.initialization_script(ipc::smoke::smoke_probe_script());
            }
            window_builder.build()?;
            logger.info(
                "main",
                "window ready",
                Some(&serde_json::json!({ "label": config.label, "smoke": smoke })),
            );
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running SystemDeck");
}
