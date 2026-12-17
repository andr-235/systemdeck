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
    use crate::system::process_termination::{ProcessBackend, ProcessTerminator};
    use crate::util::test_support;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    struct FakeBackend {
        resolve: Result<Option<String>, String>,
        terminate: Result<(), String>,
        terminated: Mutex<Vec<u32>>,
    }

    impl FakeBackend {
        fn new(
            resolve: Result<Option<String>, String>,
            terminate: Result<(), String>,
        ) -> Arc<Self> {
            Arc::new(Self {
                resolve,
                terminate,
                terminated: Mutex::new(Vec::new()),
            })
        }

        fn terminated_pids(&self) -> Vec<u32> {
            self.terminated
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    impl ProcessBackend for FakeBackend {
        fn resolve_name(&self, _pid: u32) -> Result<Option<String>, String> {
            self.resolve.clone()
        }

        fn terminate(&self, pid: u32) -> Result<(), String> {
            self.terminated
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(pid);
            self.terminate.clone()
        }
    }

    fn test_state(
        resolve: Result<Option<String>, String>,
        terminate: Result<(), String>,
    ) -> (AppState, Arc<FakeBackend>, PathBuf) {
        let (logger, path) = test_support::temp_logger("process-terminate-ipc-test");
        let backend = FakeBackend::new(resolve, terminate);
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
                format!(
                    r#"{{"ok":false,"error":{{"code":"{}","message":"{}"}}}}"#,
                    codes::VALIDATION_FAILED,
                    INVALID_PID_MESSAGE
                )
            );
            assert!(!json.contains("stack"));
        }
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("process termination aborted: invalid pid"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn missing_process_returns_process_not_found_and_logs_warn() {
        let (state, backend, path) = test_state(Ok(None), Ok(()));
        let result = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"{}"}}}}"#,
                codes::PROCESS_NOT_FOUND,
                NOT_FOUND_MESSAGE
            )
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("\"level\":\"warn\""));
        assert!(log.contains("process termination aborted: not found"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn protected_process_returns_process_protected_and_never_terminates() {
        let (state, backend, path) = test_state(Ok(Some("lsass.exe".to_owned())), Ok(()));
        let result = handle_process_terminate_request(Some(json!({ "pid": 600 })), &state);
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"{}"}}}}"#,
                codes::PROCESS_PROTECTED,
                PROTECTED_MESSAGE
            )
        );
        assert!(backend.terminated_pids().is_empty());
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("\"level\":\"warn\""));
        assert!(log.contains("process termination aborted: protected"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn backend_error_is_safe_over_ipc_and_logged_with_full_detail() {
        let (state, _, path) = test_state(
            Ok(Some("notepad.exe".to_owned())),
            Err("OpenProcess failed: access denied (5)".to_owned()),
        );
        let result = handle_process_terminate_request(Some(json!({ "pid": 4242 })), &state);
        let json = serde_json::to_string(&result).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"Internal error"}}}}"#,
                codes::INTERNAL
            )
        );
        assert!(!json.contains("access denied"));
        assert!(!json.contains("stack"));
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
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"Too many requests"}}}}"#,
                codes::RATE_LIMITED
            )
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
