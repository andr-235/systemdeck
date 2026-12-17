use serde::Deserialize;
use serde_json::{Value, json};
use tauri::State;

use crate::ipc::request::parse_request;
use crate::ipc::result::IpcResult;
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler};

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

fn parse_report(request: Option<Value>) -> Result<ReportRendererErrorRequest, HandlerError> {
    let value = request.ok_or_else(|| HandlerError::validation(INVALID_PAYLOAD_MESSAGE))?;
    let parsed: ReportRendererErrorRequest = parse_request(value, INVALID_PAYLOAD_MESSAGE)?;
    if parsed.scope != RENDERER_SCOPE || parsed.message.trim().is_empty() {
        return Err(HandlerError::validation(INVALID_PAYLOAD_MESSAGE));
    }
    Ok(parsed)
}

pub fn handle_report_renderer_error(
    request: Option<Value>,
    state: &AppState,
) -> Result<(), HandlerError> {
    let parsed = parse_report(request)?;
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
pub fn report_renderer_error(state: State<'_, AppState>, request: Option<Value>) -> IpcResult<()> {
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
    use crate::util::test_support;
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    fn test_state(log_path: &Path) -> AppState {
        AppState::new(Arc::new(Logger::new(log_path, LogLevel::Debug)))
    }

    fn call_command(state: &AppState, request: Option<Value>) -> IpcResult<()> {
        with_safe_handler("report_renderer_error", state, || {
            handle_report_renderer_error(request, state)
        })
    }

    fn renderer_log_entry(path: &Path) -> Value {
        let content = fs::read_to_string(path).unwrap();
        content
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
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
        let dir = test_support::temp_dir("report-test");
        let path = dir.join("systemdeck.log");
        let state = test_state(&path);

        let result = call_command(
            &state,
            Some(json!({
                "scope": "renderer",
                "message": "boom renderer",
                "stack": "Error: boom renderer\n    at Throwing",
                "componentStack": "\n    at ErrorBoundary",
            })),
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
    fn redacts_sensitive_pairs_in_message_and_stack() {
        let dir = test_support::temp_dir("report-redaction-test");
        let path = dir.join("systemdeck.log");
        let state = test_state(&path);

        let result = call_command(
            &state,
            Some(json!({
                "scope": "renderer",
                "message": "failed token=abc",
                "stack": r#"{"password":"visible-text"}"#,
            })),
        );
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":true,"data":null}"#
        );

        let entry = renderer_log_entry(&path);
        assert_eq!(
            entry["msg"],
            "renderer error [renderer]: failed token=[REDACTED]"
        );
        assert_eq!(entry["meta"]["stack"], r#"{"password":"[REDACTED]"}"#);
        assert!(entry["meta"]["componentStack"].is_null());

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_invalid_payloads_with_validation_failed_without_renderer_log() {
        let invalid_payloads = vec![
            None,
            Some(json!(null)),
            Some(json!("boom")),
            Some(json!(["renderer", "boom"])),
            Some(json!({})),
            Some(json!({ "scope": "preload", "message": "boom" })),
            Some(json!({ "scope": "other", "message": "boom" })),
            Some(json!({ "scope": 123, "message": "boom" })),
            Some(json!({ "scope": "renderer" })),
            Some(json!({ "scope": "renderer", "message": 123 })),
            Some(json!({ "scope": "renderer", "message": "" })),
            Some(json!({ "scope": "renderer", "message": "   " })),
            Some(json!({ "scope": "renderer", "message": "boom", "stack": 123 })),
            Some(json!({ "scope": "renderer", "message": "boom", "componentStack": 123 })),
        ];

        for payload in invalid_payloads {
            let dir = test_support::temp_dir("report-invalid-test");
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
        let dir = test_support::temp_dir("report-failure-test");
        let blocker = dir.join("blocker");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&blocker, "blocker").unwrap();
        let state = test_state(&blocker.join("systemdeck.log"));

        let result = call_command(
            &state,
            Some(json!({ "scope": "renderer", "message": "boom", "stack": "stack" })),
        );

        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":true,"data":null}"#
        );
        let _ = fs::remove_dir_all(dir);
    }
}
