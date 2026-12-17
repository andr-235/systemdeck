use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};

use crate::ipc::request::parse_request;
use crate::ipc::result::{IpcResult, codes};
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler_async};
use crate::storage::manager::{ScanEventSink, ScanManager, ScanOutcome, ScanProgressEvent};
use crate::storage::scan::{
    ScanError, ScanResult, SystemScanClock, SystemScanFs, is_fixed_volume_id,
};
use crate::util::logger::Logger;

pub const STORAGE_SCAN_PROGRESS_CHANNEL: &str = "systemdeck:push:storage:scan:progress";
const MAIN_WINDOW_LABEL: &str = "main";
pub const INVALID_VOLUME_MESSAGE: &str = "Некорректный идентификатор тома";
pub const SCAN_ALREADY_ACTIVE_MESSAGE: &str = "Сканирование другого тома уже выполняется";
pub const SCAN_NOT_ACTIVE_MESSAGE: &str = "Нет активного сканирования";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VolumeRequest {
    volume_id: String,
}

struct TauriScanEventSink {
    app: AppHandle,
}

impl ScanEventSink for TauriScanEventSink {
    fn send(&self, event: &ScanProgressEvent) -> Result<(), String> {
        self.app
            .emit_to(MAIN_WINDOW_LABEL, STORAGE_SCAN_PROGRESS_CHANNEL, event)
            .map_err(|error| error.to_string())
    }
}

pub struct StorageRuntime {
    manager: Arc<tokio::sync::Mutex<ScanManager>>,
}

impl StorageRuntime {
    pub fn new(app: AppHandle, logger: Arc<Logger>) -> Self {
        let sink = Arc::new(TauriScanEventSink { app });
        let manager = ScanManager::new(
            Arc::new(SystemScanFs),
            sink,
            Arc::new(SystemScanClock),
            logger,
        );
        Self {
            manager: Arc::new(tokio::sync::Mutex::new(manager)),
        }
    }

    fn manager(&self) -> Arc<tokio::sync::Mutex<ScanManager>> {
        Arc::clone(&self.manager)
    }
}

fn invalid_volume_error(state: &AppState, volume_id: Value) -> HandlerError {
    state.logger().warn(
        "storage",
        "storage scan aborted: invalid volume id",
        Some(&json!({ "volumeId": volume_id })),
    );
    HandlerError::validation(INVALID_VOLUME_MESSAGE)
}

fn parse_volume_request(request: Option<Value>, state: &AppState) -> Result<String, HandlerError> {
    let Some(value) = request else {
        return Err(invalid_volume_error(state, Value::Null));
    };
    let raw_volume_id = value.get("volumeId").cloned().unwrap_or(Value::Null);
    let parsed: VolumeRequest = match parse_request(value, INVALID_VOLUME_MESSAGE) {
        Ok(parsed) => parsed,
        Err(_) => return Err(invalid_volume_error(state, raw_volume_id)),
    };
    if !is_fixed_volume_id(&parsed.volume_id) {
        return Err(invalid_volume_error(state, Value::String(parsed.volume_id)));
    }
    Ok(parsed.volume_id)
}

fn map_scan_error(error: ScanError) -> HandlerError {
    match error {
        ScanError::AlreadyActive => {
            HandlerError::ipc(codes::SCAN_ALREADY_ACTIVE, SCAN_ALREADY_ACTIVE_MESSAGE)
        }
        ScanError::NotActive => HandlerError::ipc(codes::SCAN_NOT_ACTIVE, SCAN_NOT_ACTIVE_MESSAGE),
        ScanError::InvalidVolume => HandlerError::validation(INVALID_VOLUME_MESSAGE),
        ScanError::Cancelled => HandlerError::ipc(codes::INTERNAL, "Scan cancelled"),
        ScanError::Failed(detail) => HandlerError::internal(detail),
    }
}

#[tauri::command]
pub async fn storage_scan_start(
    state: State<'_, AppState>,
    runtime: State<'_, StorageRuntime>,
    request: Option<Value>,
) -> Result<IpcResult<()>, String> {
    let state = state.inner();
    let manager = runtime.manager();
    Ok(
        with_safe_handler_async("storage_scan_start", state, move || async move {
            let volume_id = parse_volume_request(request, state)?;
            let job = {
                let mut guard = manager.lock().await;
                guard.start_scan(&volume_id).map_err(map_scan_error)?
            };
            let outcome = match tauri::async_runtime::spawn_blocking(move || job.run()).await {
                Ok(outcome) => outcome,
                Err(error) => ScanOutcome::Failed(format!("storage scan task failed: {error}")),
            };
            let mut guard = manager.lock().await;
            guard
                .finish_scan(&volume_id, outcome)
                .map_err(map_scan_error)?;
            Ok(())
        })
        .await,
    )
}

#[tauri::command]
pub async fn storage_scan_get(
    state: State<'_, AppState>,
    runtime: State<'_, StorageRuntime>,
    request: Option<Value>,
) -> Result<IpcResult<Option<ScanResult>>, String> {
    let state = state.inner();
    let manager = runtime.manager();
    Ok(
        with_safe_handler_async("storage_scan_get", state, move || async move {
            let volume_id = parse_volume_request(request, state)?;
            let guard = manager.lock().await;
            Ok(guard.get_scan_result(&volume_id))
        })
        .await,
    )
}

#[tauri::command]
pub async fn storage_scan_cancel(
    state: State<'_, AppState>,
    runtime: State<'_, StorageRuntime>,
) -> Result<IpcResult<()>, String> {
    let state = state.inner();
    let manager = runtime.manager();
    Ok(
        with_safe_handler_async("storage_scan_cancel", state, move || async move {
            let mut guard = manager.lock().await;
            guard.cancel_scan().map_err(map_scan_error)
        })
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::file_types::FileTypeCategory;
    use crate::storage::scan::{DirectoryNode, FileTypeTotal, LargestFileEntry};
    use crate::util::test_support;
    use std::fs;
    use std::path::Path;

    fn cleanup(path: &Path) {
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn parses_volume_request_and_rejects_invalid_ids_with_validation_error() {
        let (logger, path) = test_support::temp_logger("storage-scan-ipc-test");
        let state = AppState::new(logger);

        let volume_id = parse_volume_request(Some(json!({ "volumeId": "C:" })), &state).unwrap();
        assert_eq!(volume_id, "C:");

        for payload in [
            None,
            Some(json!(null)),
            Some(json!({})),
            Some(json!({ "volumeId": "C" })),
            Some(json!({ "volumeId": "C:\\" })),
            Some(json!({ "volumeId": 42 })),
        ] {
            let error = parse_volume_request(payload, &state).unwrap_err();
            match error {
                HandlerError::Ipc(ipc_error) => {
                    assert_eq!(ipc_error.code, codes::VALIDATION_FAILED);
                    assert_eq!(ipc_error.message, INVALID_VOLUME_MESSAGE);
                }
                other => panic!("unexpected error: {other:?}"),
            }
        }

        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("storage scan aborted: invalid volume id"));
        cleanup(&path);
    }

    #[test]
    fn maps_scan_errors_to_contract_codes_and_safe_internal_error() {
        let active = map_scan_error(ScanError::AlreadyActive);
        match active {
            HandlerError::Ipc(ipc_error) => {
                assert_eq!(ipc_error.code, codes::SCAN_ALREADY_ACTIVE);
                assert_eq!(ipc_error.message, SCAN_ALREADY_ACTIVE_MESSAGE);
            }
            other => panic!("unexpected error: {other:?}"),
        }

        let not_active = map_scan_error(ScanError::NotActive);
        match not_active {
            HandlerError::Ipc(ipc_error) => {
                assert_eq!(ipc_error.code, codes::SCAN_NOT_ACTIVE);
                assert_eq!(ipc_error.message, SCAN_NOT_ACTIVE_MESSAGE);
            }
            other => panic!("unexpected error: {other:?}"),
        }

        let failed = map_scan_error(ScanError::Failed("secret detail".to_owned()));
        assert!(matches!(
            failed,
            HandlerError::Internal { ref detail, .. } if detail == "secret detail"
        ));
    }

    #[test]
    fn scan_error_codes_serialize_as_safe_ipc_results() {
        let not_active: IpcResult<()> =
            crate::ipc::result::err(codes::SCAN_NOT_ACTIVE, SCAN_NOT_ACTIVE_MESSAGE);
        assert_eq!(
            serde_json::to_string(&not_active).unwrap(),
            r#"{"ok":false,"error":{"code":"SCAN_NOT_ACTIVE","message":"Нет активного сканирования"}}"#
        );
        let active: IpcResult<()> =
            crate::ipc::result::err(codes::SCAN_ALREADY_ACTIVE, SCAN_ALREADY_ACTIVE_MESSAGE);
        assert_eq!(
            serde_json::to_string(&active).unwrap(),
            r#"{"ok":false,"error":{"code":"SCAN_ALREADY_ACTIVE","message":"Сканирование другого тома уже выполняется"}}"#
        );
        assert_eq!(
            STORAGE_SCAN_PROGRESS_CHANNEL,
            "systemdeck:push:storage:scan:progress"
        );
    }

    #[test]
    fn scan_types_mirror_shared_contract_json() {
        let entry = LargestFileEntry {
            path: "C:\\Games\\quake.exe".to_owned(),
            name: "quake.exe".to_owned(),
            size_bytes: 500,
            category: FileTypeCategory::Installers,
        };
        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            json!({
                "path": "C:\\Games\\quake.exe",
                "name": "quake.exe",
                "sizeBytes": 500,
                "category": "Installers"
            })
        );

        let total = FileTypeTotal {
            category: FileTypeCategory::Documents,
            size_bytes: 50,
            file_count: 1,
        };
        assert_eq!(
            serde_json::to_value(&total).unwrap(),
            json!({
                "category": "Documents",
                "sizeBytes": 50,
                "fileCount": 1
            })
        );

        let node = DirectoryNode {
            name: "C:".to_owned(),
            path: "C:\\".to_owned(),
            size_bytes: 50,
            files_bytes: 50,
            file_count: 1,
            inaccessible: false,
            children: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&node).unwrap(),
            json!({
                "name": "C:",
                "path": "C:\\",
                "sizeBytes": 50,
                "filesBytes": 50,
                "fileCount": 1,
                "inaccessible": false,
                "children": []
            })
        );

        let result = ScanResult {
            volume_id: "C:".to_owned(),
            timestamp: 1_700_000_000_000,
            duration_ms: 5,
            total_bytes: 50,
            file_count: 1,
            inaccessible_directories: 2,
            tree: node,
            largest_files: vec![entry],
            type_totals: vec![total],
        };
        assert_eq!(
            serde_json::to_value(&result).unwrap(),
            json!({
                "volumeId": "C:",
                "timestamp": 1_700_000_000_000u64,
                "durationMs": 5,
                "totalBytes": 50,
                "fileCount": 1,
                "inaccessibleDirectories": 2,
                "tree": {
                    "name": "C:",
                    "path": "C:\\",
                    "sizeBytes": 50,
                    "filesBytes": 50,
                    "fileCount": 1,
                    "inaccessible": false,
                    "children": []
                },
                "largestFiles": [{
                    "path": "C:\\Games\\quake.exe",
                    "name": "quake.exe",
                    "sizeBytes": 500,
                    "category": "Installers"
                }],
                "typeTotals": [{
                    "category": "Documents",
                    "sizeBytes": 50,
                    "fileCount": 1
                }]
            })
        );
    }

    #[test]
    fn scan_progress_event_mirrors_shared_union_with_light_complete() {
        let scanning = ScanProgressEvent::Scanning {
            volume_id: "C:".to_owned(),
            scanned_entries: 3,
            scanned_bytes: 42,
            inaccessible_directories: 1,
            current_path: "C:\\a".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&scanning).unwrap(),
            json!({
                "status": "scanning",
                "volumeId": "C:",
                "scannedEntries": 3,
                "scannedBytes": 42,
                "inaccessibleDirectories": 1,
                "currentPath": "C:\\a"
            })
        );

        let complete = ScanProgressEvent::Complete {
            volume_id: "C:".to_owned(),
        };
        let complete_json = serde_json::to_value(&complete).unwrap();
        assert_eq!(
            complete_json,
            json!({
                "status": "complete",
                "volumeId": "C:"
            })
        );
        assert!(complete_json.get("result").is_none());
        let decoded: ScanProgressEvent = serde_json::from_value(complete_json).unwrap();
        assert_eq!(decoded, complete);

        let cancelled = ScanProgressEvent::Cancelled {
            volume_id: "C:".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&cancelled).unwrap(),
            json!({
                "status": "cancelled",
                "volumeId": "C:"
            })
        );

        let failed = ScanProgressEvent::Failed {
            volume_id: "C:".to_owned(),
            message: "Не удалось выполнить сканирование".to_owned(),
        };
        assert_eq!(
            serde_json::to_value(&failed).unwrap(),
            json!({
                "status": "failed",
                "volumeId": "C:",
                "message": "Не удалось выполнить сканирование"
            })
        );
    }
}
