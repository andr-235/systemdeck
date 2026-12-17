use serde::Deserialize;
use serde_json::json;
use tauri::State;

use crate::ipc::result::IpcResult;
use crate::ipc::wrapper::{AppState, HandlerError, with_safe_handler};

const RENDERER_SCOPE: &str = "renderer";
const INVALID_PAYLOAD_MESSAGE: &str = "Invalid reportRendererError payload";

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ReportRendererErrorRequest {
    pub scope: String,
    pub message: String,
    #[serde(rename = "componentStack")]
    pub component_stack: Option<String>,
    pub stack: Option<String>,
}

fn parse_request(request: serde_json::Value) -> Result<ReportRendererErrorRequest, HandlerError> {
    let parsed: ReportRendererErrorRequest = serde_json::from_value(request)
        .map_err(|_| HandlerError::validation(INVALID_PAYLOAD_MESSAGE))?;
    if parsed.scope != RENDERER_SCOPE || parsed.message.trim().is_empty() {
        return Err(HandlerError::validation(INVALID_PAYLOAD_MESSAGE));
    }
    Ok(parsed)
}

pub fn handle_report_renderer_error(
    request: serde_json::Value,
    state: &AppState,
) -> Result<(), HandlerError> {
    let parsed = parse_request(request)?;
    state.logger().error(
        RENDERER_SCOPE,
        &format!("renderer error [{}]: {}", parsed.scope, parsed.message),
        Some(&json!({
            "stack": parsed.stack,
            "componentStack": parsed.component_stack,
        })),
    );
    Ok(())
}

#[tauri::command]
pub fn report_renderer_error(
    state: State<'_, AppState>,
    request: serde_json::Value,
) -> IpcResult<()> {
    let state = state.inner();
    with_safe_handler("report_renderer_error", state, || {
        handle_report_renderer_error(request, state)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::result::{IpcResult, ok};
    use crate::util::logger::{LogLevel, Logger};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir() -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "systemdeck-report-test-{}-{id}",
            std::process::id()
        ))
    }

    fn test_state(log_path: &Path) -> AppState {
        AppState::new(Arc::new(Logger::new(log_path, LogLevel::Debug)))
    }

    fn call_command(state: &AppState, request: serde_json::Value) -> IpcResult<()> {
        with_safe_handler("report_renderer_error", state, || {
            handle_report_renderer_error(request, state)
        })
    }

    fn renderer_log_entry(path: &Path) -> serde_json::Value {
        let content = fs::read_to_string(path).unwrap();
        content
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
            .find(|entry| entry["scope"] == "renderer")
            .unwrap()
    }

    #[test]
    fn request_and_response_mirror_shared_contract_json() {
        let request: ReportRendererErrorRequest = serde_json::from_str(
            r#"{"scope":"renderer","message":"boom","stack":"Error: boom","componentStack":" at App"}"#,
        )
        .unwrap();
        assert_eq!(
            request,
            ReportRendererErrorRequest {
                scope: "renderer".to_owned(),
                message: "boom".to_owned(),
                stack: Some("Error: boom".to_owned()),
                component_stack: Some(" at App".to_owned()),
            }
        );
        assert_eq!(
            serde_json::from_str::<ReportRendererErrorRequest>(
                r#"{"scope":"renderer","message":"boom"}"#
            )
            .unwrap(),
            ReportRendererErrorRequest {
                scope: "renderer".to_owned(),
                message: "boom".to_owned(),
                stack: None,
                component_stack: None,
            }
        );
        assert_eq!(
            serde_json::to_string(&ok(())).unwrap(),
            r#"{"ok":true,"data":null}"#
        );
    }

    #[test]
    fn valid_payload_returns_ok_and_logs_full_error_without_leaking_stack() {
        let dir = temp_dir();
        let path = dir.join("systemdeck.log");
        let state = test_state(&path);

        let result = call_command(
            &state,
            json!({
                "scope": "renderer",
                "message": "boom renderer",
                "stack": "Error: boom renderer\n    at Throwing",
                "componentStack": "\n    at ErrorBoundary",
            }),
        );

        let serialized = serde_json::to_string(&result).unwrap();
        assert_eq!(serialized, r#"{"ok":true,"data":null}"#);
        assert!(!serialized.contains("boom renderer"));

        let entry = renderer_log_entry(&path);
        assert_eq!(entry["level"], "error");
        assert_eq!(entry["scope"], "renderer");
        assert_eq!(entry["msg"], "renderer error [renderer]: boom renderer");
        assert_eq!(
            entry["meta"]["stack"],
            "Error: boom renderer\n    at Throwing"
        );
        assert_eq!(entry["meta"]["componentStack"], "\n    at ErrorBoundary");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn omits_missing_optional_fields_and_keeps_stack_values_unscanned() {
        let dir = temp_dir();
        let path = dir.join("systemdeck.log");
        let state = test_state(&path);

        let result = call_command(
            &state,
            json!({
                "scope": "renderer",
                "message": "failed",
                "stack": r#"{"password":"visible-text"}"#,
            }),
        );
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":true,"data":null}"#
        );

        let entry = renderer_log_entry(&path);
        assert_eq!(entry["meta"]["stack"], r#"{"password":"visible-text"}"#);
        assert!(entry["meta"]["componentStack"].is_null());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_invalid_payloads_with_validation_failed_without_renderer_log() {
        let invalid_payloads = vec![
            json!(null),
            json!("boom"),
            json!({}),
            json!({ "scope": "preload", "message": "boom" }),
            json!({ "scope": "other", "message": "boom" }),
            json!({ "scope": 123, "message": "boom" }),
            json!({ "scope": "renderer" }),
            json!({ "scope": "renderer", "message": 123 }),
            json!({ "scope": "renderer", "message": "" }),
            json!({ "scope": "renderer", "message": "   " }),
            json!({ "scope": "renderer", "message": "boom", "stack": 123 }),
            json!({ "scope": "renderer", "message": "boom", "componentStack": 123 }),
        ];

        for payload in invalid_payloads {
            let dir = temp_dir();
            let path = dir.join("systemdeck.log");
            let state = test_state(&path);

            let result = call_command(&state, payload);
            assert_eq!(
                serde_json::to_string(&result).unwrap(),
                r#"{"ok":false,"error":{"code":"VALIDATION_FAILED","message":"Invalid reportRendererError payload"}}"#
            );
            let log = fs::read_to_string(&path).unwrap_or_default();
            assert!(!log.contains("renderer error"));
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn log_write_failure_does_not_break_ok_response() {
        let dir = temp_dir();
        fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("not-a-directory");
        fs::write(&blocker, "blocker").unwrap();
        let state = test_state(&blocker.join("systemdeck.log"));

        let result = call_command(
            &state,
            json!({ "scope": "renderer", "message": "boom", "stack": "stack" }),
        );

        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":true,"data":null}"#
        );
        let _ = fs::remove_dir_all(dir);
    }
}
