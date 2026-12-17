use tauri::State;

use crate::ipc::result::IpcResult;
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler, with_safe_handler_async};
use crate::monitoring::cpu_info::CpuInfoResponse;

pub fn handle_cpu_info(state: &AppState) -> IpcResult<CpuInfoResponse> {
    with_safe_handler("cpu_info", state, || {
        state
            .cpu_info_monitor()
            .get_info()
            .map_err(HandlerError::internal)
    })
}

#[tauri::command]
pub async fn cpu_info(state: State<'_, AppState>) -> Result<IpcResult<CpuInfoResponse>, String> {
    let monitor = state.cpu_info_monitor_arc();
    let state_ref = state.inner();
    Ok(
        with_safe_handler_async("cpu_info", state_ref, move || async move {
            let result = tauri::async_runtime::spawn_blocking(move || monitor.get_info())
                .await
                .map_err(|error| {
                    HandlerError::internal(format!("cpu_info task failed: {error}"))
                })?;
            result.map_err(HandlerError::internal)
        })
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::result::codes;
    use crate::monitoring::cpu_info::{CpuInfoMonitor, CpuInfoSource};
    use crate::monitoring::system_info::{SystemInfoMonitor, WindowsSystemInfoSource};
    use crate::monitoring::wmi_worker::WmiWorker;
    use crate::util::test_support;
    use std::fs;
    use std::sync::Arc;

    struct FakeCpuSource {
        result: Result<CpuInfoResponse, String>,
    }

    impl CpuInfoSource for FakeCpuSource {
        fn fetch(&self) -> Result<CpuInfoResponse, String> {
            self.result.clone()
        }
    }

    fn test_state(result: Result<CpuInfoResponse, String>) -> (AppState, std::path::PathBuf) {
        let (logger, path) = test_support::temp_logger("cpu-info-ipc-test");
        let system = Arc::new(SystemInfoMonitor::new(Arc::new(
            WindowsSystemInfoSource::new(Arc::new(WmiWorker::new()), Arc::clone(&logger)),
        )));
        let cpu = Arc::new(CpuInfoMonitor::new(Arc::new(FakeCpuSource { result })));
        (AppState::with_monitors(logger, system, cpu), path)
    }

    #[test]
    fn cpu_info_response_mirrors_shared_contract_json() {
        let (state, path) = test_state(Ok(CpuInfoResponse {
            model: "Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz".to_owned(),
            clock_mhz: 3600,
            logical_cores: 8,
            physical_cores: Some(8),
        }));
        let response = handle_cpu_info(&state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            r#"{"ok":true,"data":{"model":"Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz","clockMhz":3600,"logicalCores":8,"physicalCores":8}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn cpu_info_physical_cores_unavailable_serializes_as_null() {
        let (state, path) = test_state(Ok(CpuInfoResponse {
            model: "CPU".to_owned(),
            clock_mhz: 0,
            logical_cores: 4,
            physical_cores: None,
        }));
        let response = handle_cpu_info(&state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            r#"{"ok":true,"data":{"model":"CPU","clockMhz":0,"logicalCores":4,"physicalCores":null}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn cpu_info_error_is_safe_and_logs_full_detail() {
        let (state, path) = test_state(Err("registry read failed: denied".to_owned()));
        let response = handle_cpu_info(&state);
        let json = serde_json::to_string(&response).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"Internal error"}}}}"#,
                codes::INTERNAL
            )
        );
        assert!(!json.contains("registry"));
        assert!(!json.contains("stack"));
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("registry read failed: denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
