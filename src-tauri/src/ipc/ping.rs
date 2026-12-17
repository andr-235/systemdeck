use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::State;

use crate::ipc::request::parse_request;
use crate::ipc::result::IpcResult;
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler};

pub const SHARED_CONTRACT_VERSION: &str = "sd-027";
const INVALID_PING_MESSAGE: &str = "Invalid ping payload";

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct PingRequest {
    pub version: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PingResponse {
    pub version: String,
    pub matched: bool,
}

pub fn handle_ping(request: PingRequest, state: &AppState) -> PingResponse {
    let matched = request.version == SHARED_CONTRACT_VERSION;
    if !matched {
        state.logger().warn(
            "ipc",
            "contract drift detected",
            Some(&json!({
                "expected": SHARED_CONTRACT_VERSION,
                "received": request.version,
            })),
        );
    }
    PingResponse {
        version: SHARED_CONTRACT_VERSION.to_owned(),
        matched,
    }
}

pub fn handle_ping_request(
    request: Option<Value>,
    state: &AppState,
) -> Result<PingResponse, HandlerError> {
    let value = request.ok_or_else(|| HandlerError::validation(INVALID_PING_MESSAGE))?;
    let parsed: PingRequest = parse_request(value, INVALID_PING_MESSAGE)?;
    Ok(handle_ping(parsed, state))
}

#[tauri::command]
pub fn ping(state: State<'_, AppState>, request: Option<Value>) -> IpcResult<PingResponse> {
    let state = state.inner();
    with_safe_handler("ping", state, || handle_ping_request(request, state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::result::{codes, ok};
    use crate::util::test_support;
    use std::fs;

    fn test_state() -> (AppState, std::path::PathBuf) {
        let (logger, path) = test_support::temp_logger("ping-test");
        (AppState::new(logger), path)
    }

    #[test]
    fn ping_request_and_response_mirror_shared_contract_json() {
        let request: PingRequest = serde_json::from_str(r#"{"version":"sd-027"}"#).unwrap();
        assert_eq!(
            request,
            PingRequest {
                version: "sd-027".to_owned()
            }
        );
        let (state, path) = test_state();
        let response = handle_ping(request, &state);
        assert_eq!(
            serde_json::to_string(&ok(response)).unwrap(),
            r#"{"ok":true,"data":{"version":"sd-027","matched":true}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn mismatch_returns_matched_false_and_logs_contract_drift() {
        let (state, path) = test_state();
        let response = handle_ping(
            PingRequest {
                version: "sd-026".to_owned(),
            },
            &state,
        );
        assert!(!response.matched);
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("contract drift detected"));
        assert!(log.contains("sd-026"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn empty_version_is_a_mismatch_not_a_validation_error() {
        let (state, path) = test_state();
        let response = handle_ping(
            PingRequest {
                version: String::new(),
            },
            &state,
        );
        assert_eq!(response.version, "sd-027");
        assert!(!response.matched);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn malformed_ping_returns_validation_failed() {
        let (state, path) = test_state();
        let payloads = [
            None,
            Some(json!("boom")),
            Some(json!(["sd-027"])),
            Some(json!({})),
            Some(json!({ "version": 42 })),
            Some(json!({ "version": null })),
        ];
        for payload in payloads {
            let result = with_safe_handler("ping", &state, || handle_ping_request(payload, &state));
            assert_eq!(
                serde_json::to_string(&result).unwrap(),
                format!(
                    r#"{{"ok":false,"error":{{"code":"{}","message":"Invalid ping payload"}}}}"#,
                    codes::VALIDATION_FAILED
                )
            );
        }
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
