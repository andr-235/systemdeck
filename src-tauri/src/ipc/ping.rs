use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::State;

use crate::ipc::result::IpcResult;
use crate::ipc::wrapper::{AppState, with_safe_handler};

pub const SHARED_CONTRACT_VERSION: &str = "sd-026";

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

#[tauri::command]
pub fn ping(state: State<'_, AppState>, request: PingRequest) -> IpcResult<PingResponse> {
    let state = state.inner();
    with_safe_handler("ping", state, || Ok(handle_ping(request, state)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::result::ok;
    use crate::util::logger::{LogLevel, Logger};
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn test_state() -> (AppState, std::path::PathBuf) {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "systemdeck-ping-test-{}-{id}/systemdeck.log",
            std::process::id()
        ));
        let logger = Arc::new(Logger::new(&path, LogLevel::Debug));
        (AppState::new(logger), path)
    }

    #[test]
    fn ping_request_and_response_mirror_shared_contract_json() {
        let request: PingRequest = serde_json::from_str(r#"{"version":"sd-026"}"#).unwrap();
        assert_eq!(
            request,
            PingRequest {
                version: "sd-026".to_owned()
            }
        );
        let (state, path) = test_state();
        let response = handle_ping(request, &state);
        assert_eq!(
            serde_json::to_string(&ok(response)).unwrap(),
            r#"{"ok":true,"data":{"version":"sd-026","matched":true}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn mismatch_returns_matched_false_and_logs_contract_drift() {
        let (state, path) = test_state();
        let response = handle_ping(
            PingRequest {
                version: "sd-025".to_owned(),
            },
            &state,
        );
        assert!(!response.matched);
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("contract drift detected"));
        assert!(log.contains("sd-025"));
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
        assert_eq!(response.version, "sd-026");
        assert!(!response.matched);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
