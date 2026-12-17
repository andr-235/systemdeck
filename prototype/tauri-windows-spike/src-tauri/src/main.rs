// PROTOTYPE for issue #85. Throwaway code: answers six questions, not production.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod probes;

use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::ipc::Channel;
use tauri::{Emitter, State, WebviewWindow, WindowEvent};

struct ProbeState {
    window_events: Arc<Mutex<Vec<Value>>>,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[tauri::command]
fn probe_args(count: u32) -> u32 {
    count
}

#[tauri::command]
fn probe_err() -> Result<(), String> {
    Err("boom".into())
}

#[tauri::command]
fn probe_webview(window: WebviewWindow) -> Value {
    json!({
        "url": window.url().map(|u| u.to_string()).ok(),
        "label": window.label(),
    })
}

fn snapshot_payload(seq: u32, pad_len: usize) -> Value {
    json!({
        "seq": seq,
        "timestamp": now_ms(),
        "cpu": { "overall": 12.5, "perCore": [1.0, 2.0, 3.0, 4.0], "user": 8.1, "sys": 4.4 },
        "memory": { "totalBytes": 16_000_000_000u64, "usedBytes": 8_000_000_000u64, "usedPercent": 50.0 },
        "pad": "x".repeat(pad_len),
    })
}

#[tauri::command]
fn probe_perf_events(app: tauri::AppHandle, count: u32, size: u32) -> Result<u64, String> {
    let start = now_ms();
    for seq in 0..count {
        let payload = snapshot_payload(seq, size as usize);
        app.emit_to("main", "probe:event", payload)
            .map_err(|e| e.to_string())?;
    }
    Ok(now_ms().saturating_sub(start) as u64)
}

#[tauri::command]
fn probe_perf_channel(channel: Channel<Value>, count: u32, size: u32) -> Result<u64, String> {
    let start = now_ms();
    for seq in 0..count {
        let payload = snapshot_payload(seq, size as usize);
        channel.send(payload).map_err(|e| e.to_string())?;
    }
    Ok(now_ms().saturating_sub(start) as u64)
}

#[tauri::command]
async fn probe_window_sequence(
    window: WebviewWindow,
    state: State<'_, ProbeState>,
) -> Result<Value, String> {
    let events = state.window_events.clone();
    let w = window.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mark = |kind: &str| {
            events.lock().unwrap().push(json!({ "t": now_ms(), "kind": kind }));
        };
        mark("rust_start");
        std::thread::sleep(std::time::Duration::from_millis(200));
        let _ = w.minimize();
        mark("called_minimize");
        std::thread::sleep(std::time::Duration::from_millis(700));
        let _ = w.unminimize();
        mark("called_unminimize");
        std::thread::sleep(std::time::Duration::from_millis(700));
        let _ = w.hide();
        mark("called_hide");
        std::thread::sleep(std::time::Duration::from_millis(700));
        let _ = w.show();
        mark("called_show");
        std::thread::sleep(std::time::Duration::from_millis(700));
        let _ = w.set_focus();
        mark("called_focus");
        std::thread::sleep(std::time::Duration::from_millis(300));
        Ok(json!(events.lock().unwrap().clone()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn run_system_probes() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        json!({
            "reparse": probes::probe_reparse(),
            "windows": probes::probe_windows(),
            "recycle": probes::probe_recycle(),
        })
    })
    .await
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn probe_write_report(app: tauri::AppHandle, result: Value) -> Result<String, String> {
    let path = std::env::var("SD_PROTO_RESULT")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("sd-proto-report.json"));
    let text = serde_json::to_string_pretty(&result).map_err(|e| e.to_string())?;
    std::fs::write(&path, text).map_err(|e| e.to_string())?;
    if std::env::var("SD_PROTO_EXIT").is_ok() {
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            app.exit(0);
        });
    }
    Ok(path.display().to_string())
}

fn main() {
    let window_events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let we = window_events.clone();
    tauri::Builder::default()
        .manage(ProbeState { window_events })
        .on_window_event(move |window, event| {
            let label = window.label().to_string();
            let desc = match event {
                WindowEvent::Resized(_) => "Resized".to_string(),
                WindowEvent::Moved(_) => "Moved".to_string(),
                WindowEvent::CloseRequested { .. } => "CloseRequested".to_string(),
                WindowEvent::Destroyed => "Destroyed".to_string(),
                WindowEvent::Focused(f) => format!("Focused({f})"),
                other => format!("{other:?}"),
            };
            we.lock().unwrap().push(json!({
                "t": now_ms(),
                "kind": "window_event",
                "label": label,
                "event": desc,
            }));
        })
        .invoke_handler(tauri::generate_handler![
            probe_args,
            probe_err,
            probe_webview,
            probe_perf_events,
            probe_perf_channel,
            probe_window_sequence,
            run_system_probes,
            probe_write_report
        ])
        .run(tauri::generate_context!())
        .expect("error while running prototype");
}
