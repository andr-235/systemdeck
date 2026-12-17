use serde_json::Value;
use tauri::State;

use crate::ipc::result::{IpcResult, codes};
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler};
use crate::system::process_termination::TerminationError;

const INVALID_PID_MESSAGE: &str = "Некорректный PID процесса";
const NOT_FOUND_MESSAGE: &str = "Процесс не найден или уже завершён";
const PROTECTED_MESSAGE: &str = "Завершение защищённого процесса запрещено";

pub fn handle_process_terminate_request(request: Option<Value>, state: &AppState) -> IpcResult<()> {
    with_safe_handler("process_terminate", state, || {
        state
            .process_terminator()
            .terminate(request.as_ref())
            .map_err(map_termination_error)
    })
}

fn map_termination_error(error: TerminationError) -> HandlerError {
    match error {
        TerminationError::InvalidPid => {
            HandlerError::ipc(codes::VALIDATION_FAILED, INVALID_PID_MESSAGE)
        }
        TerminationError::NotFound => {
            HandlerError::ipc(codes::PROCESS_NOT_FOUND, NOT_FOUND_MESSAGE)
        }
        TerminationError::Protected => {
            HandlerError::ipc(codes::PROCESS_PROTECTED, PROTECTED_MESSAGE)
        }
        TerminationError::Backend(detail) => HandlerError::internal(detail),
    }
}

#[tauri::command]
pub fn process_terminate(state: State<'_, AppState>, request: Option<Value>) -> IpcResult<()> {
    let state = state.inner();
    handle_process_terminate_request(request, state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::process_termination::ProcessTerminator;
    use crate::util::test_support::{self, FakeProcessBackend};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn test_state(
        resolve: Result<Option<String>, String>,
        terminate: Result<(), String>,
    ) -> (AppState, Arc<FakeProcessBackend>, PathBuf) {
        let (logger, path) = test_support::temp_logger("process-terminate-ipc-test");
        let backend = Arc::new(FakeProcessBackend::new(resolve, terminate));
        let terminator = Arc::new(ProcessTerminator::new(backend.clone(), Arc::clone(&logger)));
        (
            AppState::new(logger).with_process_terminator(terminator),
            backend,
            path,
        )
    }

    #[test]
    fn success_returns_ok_envelope_with_null_data_and_logs_info() {
        let (state, backend, path) = test_state(Ok(Some("notepad.exe".to_owned())), Ok(()));
        let result = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":true,"data":null}"#
        );
        assert_eq!(backend.terminated_pids(), vec![4242]);
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("\"level\":\"info\""));
        assert!(log.contains("process terminated"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn invalid_pid_returns_validation_failed_without_stack() {
        let (state, backend, path) = test_state(Ok(Some("notepad.exe".to_owned())), Ok(()));
        for payload in [
            Some(json!({ "pid": 0 })),
            Some(json!({ "pid": -1 })),
            Some(json!({ "pid": 1.5 })),
            Some(json!({ "pid": "4242" })),
            Some(json!({})),
            Some(json!(null)),
            None,
        ] {
            let result = handle_process_terminate_request(payload, &state);
            let json = serde_json::to_string(&result).unwrap();
            assert_eq!(
                json,
                test_support::error_json(codes::VALIDATION_FAILED, INVALID_PID_MESSAGE)
            );
            assert!(!json.contains("stack"));
        }
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process termination aborted: invalid pid"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    fn assert_warn_rejection(
        resolve: Result<Option<String>, String>,
        expected_code: &str,
        expected_message: &str,
        expected_log: &str,
    ) {
        let (state, backend, path) = test_state(resolve, Ok(()));
        let result = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            test_support::error_json(expected_code, expected_message)
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("\"level\":\"warn\""));
        assert!(log.contains(expected_log));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_process_returns_process_not_found_and_logs_warn() {
        assert_warn_rejection(
            Ok(None),
            codes::PROCESS_NOT_FOUND,
            NOT_FOUND_MESSAGE,
            "process termination aborted: not found",
        );
    }

    #[test]
    fn protected_process_returns_process_protected_and_never_terminates() {
        assert_warn_rejection(
            Ok(Some("lsass.exe".to_owned())),
            codes::PROCESS_PROTECTED,
            PROTECTED_MESSAGE,
            "process termination aborted: protected",
        );
    }

    #[test]
    fn backend_error_is_safe_over_ipc_and_logged_with_full_detail() {
        let (state, _, path) = test_state(
            Ok(Some("notepad.exe".to_owned())),
            Err("OpenProcess failed: access denied (5)".to_owned()),
        );
        let result = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
        let json = serde_json::to_string(&result).unwrap();
        test_support::assert_safe_internal_error(&json);
        assert!(!json.contains("access denied"));
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("\"level\":\"error\""));
        assert!(log.contains("OpenProcess failed: access denied (5)"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn command_is_rate_limited_after_20_requests() {
        let (state, _, path) = test_state(Ok(Some("notepad.exe".to_owned())), Ok(()));
        for _ in 0..20 {
            let result = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
            assert!(matches!(result, IpcResult::Ok(())));
        }
        let limited = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
        assert_eq!(
            serde_json::to_string(&limited).unwrap(),
            test_support::rate_limited_json()
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
