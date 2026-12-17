use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;
use tauri::{AppHandle, Emitter, State};

use crate::cleaner::clock::{SystemCleanerClock, UuidGenerator};
use crate::cleaner::contracts::{
    CleanerDeleteResponse, CleanerPreviewResponse, CleanupCategory, CleanupProgressEvent,
};
use crate::cleaner::deleter::SystemCleanerDeleteFs;
use crate::cleaner::errors::CleanerError;
use crate::cleaner::manager::{CleanerManager, CleanerManagerConfig, CleanerManagerDeps};
use crate::cleaner::recycle_shell::WindowsRecycleShell;
use crate::cleaner::walker::SystemCleanerFs;
use crate::ipc::result::{IpcResult, codes};
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler_async};
use crate::util::logger::Logger;

pub const CLEANER_PROGRESS_CHANNEL: &str = "systemdeck:push:cleaner:progress";
const MAIN_WINDOW_LABEL: &str = "main";
pub const INVALID_CATEGORIES_MESSAGE: &str = "Ожидается непустой список идентификаторов категорий";
pub const INVALID_SESSION_MESSAGE: &str = "Ожидается идентификатор сессии предпросмотра";
pub const INVALID_CANDIDATE_IDS_MESSAGE: &str = "Ожидается массив идентификаторов кандидатов";
pub const INVALID_OPERATION_ID_MESSAGE: &str = "Ожидается идентификатор операции";

impl crate::cleaner::progress::CleanupEventSink for AppHandle {
    fn send(&self, event: &CleanupProgressEvent) -> Result<(), String> {
        self.emit_to(MAIN_WINDOW_LABEL, CLEANER_PROGRESS_CHANNEL, event)
            .map_err(|error| error.to_string())
    }
}

pub fn cleaner_runtime(
    app: AppHandle,
    logger: Arc<Logger>,
) -> Arc<tokio::sync::Mutex<CleanerManager>> {
    let manager = CleanerManager::new(CleanerManagerDeps {
        preview_fs: Arc::new(SystemCleanerFs),
        delete_fs: Arc::new(SystemCleanerDeleteFs),
        recycle_shell: Arc::new(WindowsRecycleShell::new(Arc::clone(&logger))),
        clock: Arc::new(SystemCleanerClock),
        id_generator: Arc::new(UuidGenerator),
        sink: Arc::new(app),
        logger: Arc::clone(&logger),
        config: CleanerManagerConfig::from_process_env(Some(crate::util::logger::log_file_path())),
    });
    Arc::new(tokio::sync::Mutex::new(manager))
}

fn map_cleaner_error(error: CleanerError) -> HandlerError {
    HandlerError::ipc(&error.code, error.message)
}

pub fn parse_preview_request(request: Option<Value>) -> Result<Vec<CleanupCategory>, HandlerError> {
    let Some(value) = request else {
        return Err(HandlerError::validation(INVALID_CATEGORIES_MESSAGE));
    };
    if !value.is_object() {
        return Err(HandlerError::validation(INVALID_CATEGORIES_MESSAGE));
    }
    let raw = value.get("categories").cloned().unwrap_or(Value::Null);
    let categories: Vec<CleanupCategory> = serde_json::from_value(raw)
        .map_err(|_| HandlerError::validation(INVALID_CATEGORIES_MESSAGE))?;
    if categories.is_empty() {
        return Err(HandlerError::validation(INVALID_CATEGORIES_MESSAGE));
    }
    let mut seen = HashSet::new();
    Ok(categories
        .into_iter()
        .filter(|category| seen.insert(*category))
        .collect())
}

pub fn parse_delete_request(request: Option<Value>) -> Result<(String, Vec<String>), HandlerError> {
    let Some(value) = request else {
        return Err(HandlerError::validation(INVALID_SESSION_MESSAGE));
    };
    if !value.is_object() {
        return Err(HandlerError::validation(INVALID_SESSION_MESSAGE));
    }
    let session_id = match value.get("sessionId").and_then(Value::as_str) {
        Some(session_id) if !session_id.is_empty() => session_id.to_owned(),
        _ => return Err(HandlerError::validation(INVALID_SESSION_MESSAGE)),
    };
    let Some(raw_ids) = value.get("candidateIds").and_then(Value::as_array) else {
        return Err(HandlerError::validation(INVALID_CANDIDATE_IDS_MESSAGE));
    };
    let mut candidate_ids = Vec::with_capacity(raw_ids.len());
    for raw in raw_ids {
        let Some(id) = raw.as_str() else {
            return Err(HandlerError::validation(INVALID_CANDIDATE_IDS_MESSAGE));
        };
        candidate_ids.push(id.to_owned());
    }
    Ok((session_id, candidate_ids))
}

pub fn parse_cancel_request(request: Option<Value>) -> Result<String, HandlerError> {
    let Some(value) = request else {
        return Err(HandlerError::validation(INVALID_OPERATION_ID_MESSAGE));
    };
    if !value.is_object() {
        return Err(HandlerError::validation(INVALID_OPERATION_ID_MESSAGE));
    }
    match value.get("operationId").and_then(Value::as_str) {
        Some(operation_id) if !operation_id.is_empty() => Ok(operation_id.to_owned()),
        _ => Err(HandlerError::validation(INVALID_OPERATION_ID_MESSAGE)),
    }
}

macro_rules! cleaner_command {
    ($name:ident, $response:ty, $handler:ident) => {
        #[tauri::command]
        pub async fn $name(
            state: State<'_, AppState>,
            runtime: State<'_, Arc<tokio::sync::Mutex<CleanerManager>>>,
            request: Option<Value>,
        ) -> Result<IpcResult<$response>, String> {
            let manager = Arc::clone(runtime.inner());
            Ok(
                with_safe_handler_async(stringify!($name), state.inner(), move || {
                    $handler(manager, request)
                })
                .await,
            )
        }
    };
}

cleaner_command!(cleaner_preview, CleanerPreviewResponse, handle_preview);
cleaner_command!(cleaner_delete, CleanerDeleteResponse, handle_delete);
cleaner_command!(cleaner_cancel, (), handle_cancel);

async fn handle_preview(
    manager: Arc<tokio::sync::Mutex<CleanerManager>>,
    request: Option<Value>,
) -> Result<CleanerPreviewResponse, HandlerError> {
    let categories = parse_preview_request(request)?;
    let job = {
        let mut guard = manager.lock().await;
        guard.begin_preview(categories).map_err(map_cleaner_error)?
    };
    let preview = match tauri::async_runtime::spawn_blocking(move || job.run()).await {
        Ok(preview) => preview,
        Err(error) => {
            return Err(HandlerError::internal(format!(
                "cleaner preview task failed: {error}"
            )));
        }
    };
    let mut guard = manager.lock().await;
    guard.finish_preview(preview).map_err(map_cleaner_error)
}

async fn handle_delete(
    manager: Arc<tokio::sync::Mutex<CleanerManager>>,
    request: Option<Value>,
) -> Result<CleanerDeleteResponse, HandlerError> {
    let (session_id, candidate_ids) = parse_delete_request(request)?;
    let reservation = {
        let mut guard = manager.lock().await;
        guard
            .begin_delete(&session_id, &candidate_ids)
            .map_err(map_cleaner_error)?
    };
    let prepared = match tauri::async_runtime::spawn_blocking(move || reservation.prepare()).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let mut guard = manager.lock().await;
            let _ = guard.complete_delete_reservation(Err(CleanerError::new(
                codes::INTERNAL,
                "cleaner delete preparation task failed",
            )));
            return Err(HandlerError::internal(format!(
                "cleaner delete preparation task failed: {error}"
            )));
        }
    };
    let (operation_id, job) = {
        let mut guard = manager.lock().await;
        guard
            .complete_delete_reservation(prepared)
            .map_err(map_cleaner_error)?
    };
    let task_operation_id = operation_id.clone();
    let background_manager = Arc::clone(&manager);
    tauri::async_runtime::spawn(async move {
        let outcome = match tauri::async_runtime::spawn_blocking(move || job.run()).await {
            Ok(outcome) => outcome,
            Err(error) => CleanerManager::failed_delete_outcome(format!(
                "cleaner delete task failed: {error}"
            )),
        };
        let mut guard = background_manager.lock().await;
        guard.finish_delete_operation(&task_operation_id, outcome);
    });
    Ok(CleanerDeleteResponse { operation_id })
}

async fn handle_cancel(
    manager: Arc<tokio::sync::Mutex<CleanerManager>>,
    request: Option<Value>,
) -> Result<(), HandlerError> {
    let operation_id = parse_cancel_request(request)?;
    let mut guard = manager.lock().await;
    guard.cancel(&operation_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::contracts::{
        CleanupCacheKind, CleanupItemResult, CleanupPhase, CleanupPreviewCandidate,
        CleanupPreviewSource, CleanupReport, CleanupTerminalStatus, PreviewSourceStatus,
    };
    use crate::cleaner::errors;
    use crate::ipc::wrapper::HandlerError;
    use serde_json::json;

    fn expect_validation(error: HandlerError, message: &str) {
        match error {
            HandlerError::Ipc(ipc_error) => {
                assert_eq!(ipc_error.code, codes::VALIDATION_FAILED);
                assert_eq!(ipc_error.message, message);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn preview_request_validation_dedupes_categories() {
        let parsed = parse_preview_request(Some(json!({
            "categories": ["user-temp", "log-files", "user-temp"]
        })))
        .unwrap();
        assert_eq!(
            parsed,
            vec![CleanupCategory::UserTemp, CleanupCategory::LogFiles]
        );
        for payload in [
            None,
            Some(json!(null)),
            Some(json!({})),
            Some(json!({ "categories": [] })),
            Some(json!({ "categories": "user-temp" })),
            Some(json!({ "categories": ["user-temp", "unknown"] })),
            Some(json!({ "categories": [1] })),
        ] {
            expect_validation(
                parse_preview_request(payload).unwrap_err(),
                INVALID_CATEGORIES_MESSAGE,
            );
        }
    }

    #[test]
    fn delete_and_cancel_requests_validate_exact_messages() {
        assert_eq!(
            parse_delete_request(Some(json!({
                "sessionId": "session",
                "candidateIds": ["a", "b"]
            })))
            .unwrap(),
            ("session".to_owned(), vec!["a".to_owned(), "b".to_owned()])
        );
        assert_eq!(
            parse_delete_request(Some(json!({
                "sessionId": "session",
                "candidateIds": []
            })))
            .unwrap(),
            ("session".to_owned(), Vec::<String>::new())
        );
        for payload in [
            None,
            Some(json!(null)),
            Some(json!([])),
            Some(json!({})),
            Some(json!({ "sessionId": "", "candidateIds": [] })),
            Some(json!({ "sessionId": 42, "candidateIds": [] })),
        ] {
            expect_validation(
                parse_delete_request(payload).unwrap_err(),
                INVALID_SESSION_MESSAGE,
            );
        }
        for payload in [
            Some(json!({ "sessionId": "s" })),
            Some(json!({ "sessionId": "s", "candidateIds": "a" })),
            Some(json!({ "sessionId": "s", "candidateIds": ["a", 1] })),
        ] {
            expect_validation(
                parse_delete_request(payload).unwrap_err(),
                INVALID_CANDIDATE_IDS_MESSAGE,
            );
        }

        assert_eq!(
            parse_cancel_request(Some(json!({ "operationId": "op" }))).unwrap(),
            "op"
        );
        for payload in [
            None,
            Some(json!(null)),
            Some(json!([])),
            Some(json!({})),
            Some(json!({ "operationId": "" })),
            Some(json!({ "operationId": 42 })),
        ] {
            expect_validation(
                parse_cancel_request(payload).unwrap_err(),
                INVALID_OPERATION_ID_MESSAGE,
            );
        }
    }

    #[test]
    fn maps_cleaner_error_to_ipc_code_and_safe_message() {
        let error = map_cleaner_error(errors::already_active());
        match error {
            HandlerError::Ipc(ipc_error) => {
                assert_eq!(ipc_error.code, codes::CLEAN_ALREADY_ACTIVE);
                assert_eq!(ipc_error.message, "Операция очистки уже выполняется");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn contracts_mirror_shared_cleaner_json_shapes() {
        assert_eq!(
            serde_json::to_value(CleanupCategory::BrowserCache).unwrap(),
            json!("browser-cache")
        );
        assert_eq!(
            serde_json::to_value(CleanupCacheKind::CodeCache).unwrap(),
            json!("Code Cache")
        );
        assert_eq!(
            serde_json::to_value(CleanupPhase::Validating).unwrap(),
            json!("validating")
        );

        let candidate = CleanupPreviewCandidate {
            id: "s:1".to_owned(),
            path: "C:\\Temp\\a.tmp".to_owned(),
            size_bytes: 10,
            category: CleanupCategory::UserTemp,
            mtime_ms: Some(500.0),
            browser: Some(crate::cleaner::contracts::CleanupBrowser::Chrome),
            profile: Some("Default".to_owned()),
            cache_kind: Some(CleanupCacheKind::Cache),
        };
        assert_eq!(
            serde_json::to_value(&candidate).unwrap(),
            json!({
                "id": "s:1",
                "path": "C:\\Temp\\a.tmp",
                "sizeBytes": 10,
                "category": "user-temp",
                "mtimeMs": 500.0,
                "browser": "chrome",
                "profile": "Default",
                "cacheKind": "Cache"
            })
        );

        let source = CleanupPreviewSource {
            category: CleanupCategory::UserTemp,
            status: PreviewSourceStatus::Ok,
            reason: None,
            min_age_hours: Some(24),
            candidate_count: 1,
            estimated_bytes: 10,
            inaccessible_directories: 0,
        };
        assert_eq!(
            serde_json::to_value(&source).unwrap(),
            json!({
                "category": "user-temp",
                "status": "ok",
                "minAgeHours": 24,
                "candidateCount": 1,
                "estimatedBytes": 10,
                "inaccessibleDirectories": 0
            })
        );

        let response = CleanerPreviewResponse {
            session_id: "session".to_owned(),
            candidates: vec![candidate],
            estimated_bytes: 10,
            sources: vec![source],
            expires_at: 300_500,
        };
        let response_json = serde_json::to_value(&response).unwrap();
        assert_eq!(response_json["sessionId"], "session");
        assert_eq!(response_json["estimatedBytes"], 10);
        assert_eq!(response_json["expiresAt"], 300_500);

        assert_eq!(
            serde_json::to_value(CleanerDeleteResponse {
                operation_id: "op".to_owned()
            })
            .unwrap(),
            json!({ "operationId": "op" })
        );

        let report = CleanupReport {
            items: vec![
                CleanupItemResult::Deleted {
                    path: "C:\\Temp\\a.tmp".to_owned(),
                    bytes_freed: 10,
                },
                CleanupItemResult::Skipped {
                    path: "C:\\Temp\\b.tmp".to_owned(),
                    bytes_freed: 0,
                    code: codes::CLEAN_FILE_IN_USE.to_owned(),
                },
                CleanupItemResult::Failed {
                    path: "C:\\Temp\\c.tmp".to_owned(),
                    bytes_freed: 0,
                    error: crate::ipc::result::IpcError::new(
                        codes::CLEAN_DELETE_FAILED,
                        "Не удалось удалить элемент",
                    ),
                },
            ],
            total: 3,
            deleted: 1,
            skipped: 1,
            failed: 1,
            freed_bytes: 10,
        };
        let report_json = serde_json::to_value(&report).unwrap();
        assert_eq!(report_json["total"], 3);
        assert_eq!(report_json["freedBytes"], 10);
        assert_eq!(report_json["items"][0]["outcome"], "deleted");
        assert_eq!(report_json["items"][0]["bytesFreed"], 10);
        assert_eq!(report_json["items"][1]["outcome"], "skipped");
        assert_eq!(report_json["items"][1]["code"], "CLEAN_FILE_IN_USE");
        assert_eq!(report_json["items"][2]["outcome"], "failed");
        assert_eq!(
            report_json["items"][2]["error"]["code"],
            "CLEAN_DELETE_FAILED"
        );

        let running = CleanupProgressEvent::Running {
            operation_id: "op".to_owned(),
            session_id: "session".to_owned(),
            phase: CleanupPhase::Validating,
            timestamp: 1000,
            processed: 0,
            total: 2,
            freed_bytes: 0,
        };
        assert_eq!(
            serde_json::to_value(&running).unwrap(),
            json!({
                "operationId": "op",
                "sessionId": "session",
                "status": "running",
                "phase": "validating",
                "timestamp": 1000,
                "processed": 0,
                "total": 2,
                "freedBytes": 0
            })
        );
        let cancelled = CleanupProgressEvent::Cancelled {
            operation_id: "op".to_owned(),
            session_id: "session".to_owned(),
            timestamp: 1001,
            report: report.clone(),
        };
        assert_eq!(
            serde_json::to_value(&cancelled).unwrap()["status"],
            "cancelled"
        );
        assert_eq!(
            serde_json::to_value(CleanupProgressEvent::Completed {
                operation_id: "op".to_owned(),
                session_id: "session".to_owned(),
                timestamp: 1002,
                report,
            })
            .unwrap()["status"],
            "completed"
        );
        assert_eq!(CleanupTerminalStatus::Failed.as_str(), "failed");
        assert_eq!(CLEANER_PROGRESS_CHANNEL, "systemdeck:push:cleaner:progress");
    }
}
