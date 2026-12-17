use tauri::State;

use crate::ipc::result::IpcResult;
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler, with_safe_handler_async};
use crate::monitoring::system_info::SystemInfoResponse;

pub fn handle_system_info(state: &AppState) -> IpcResult<SystemInfoResponse> {
    with_safe_handler("system_info", state, || {
        state
            .system_info_monitor()
            .get_info()
            .map_err(HandlerError::internal)
    })
}

#[tauri::command]
pub async fn system_info(
    state: State<'_, AppState>,
) -> Result<IpcResult<SystemInfoResponse>, String> {
    let monitor = state.system_info_monitor_arc();
    let state_ref = state.inner();
    Ok(
        with_safe_handler_async("system_info", state_ref, move || async move {
            let result = tauri::async_runtime::spawn_blocking(move || monitor.get_info())
                .await
                .map_err(|error| {
                    HandlerError::internal(format!("system_info task failed: {error}"))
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
    use crate::monitoring::cpu_info::{CpuInfoMonitor, WindowsCpuInfoSource};
    use crate::monitoring::system_info::{SystemInfoMonitor, SystemInfoSource};
    use crate::util::test_support;
    use std::fs;
    use std::sync::Arc;

    struct FakeSystemSource {
        result: Result<SystemInfoResponse, String>,
    }

    impl SystemInfoSource for FakeSystemSource {
        fn fetch(&self) -> Result<SystemInfoResponse, String> {
            self.result.clone()
        }
    }

    fn test_state(result: Result<SystemInfoResponse, String>) -> (AppState, std::path::PathBuf) {
        let (logger, path) = test_support::temp_logger("system-info-ipc-test");
        let system = Arc::new(SystemInfoMonitor::new(Arc::new(FakeSystemSource {
            result,
        })));
        let cpu = Arc::new(CpuInfoMonitor::new(Arc::new(WindowsCpuInfoSource)));
        (AppState::with_monitors(logger, system, cpu), path)
    }

    fn sample_response() -> SystemInfoResponse {
        SystemInfoResponse {
            os_name: "Windows 11 Pro".to_owned(),
            os_version: "10.0.22631".to_owned(),
            os_build: "22631".to_owned(),
            hostname: "DESKTOP-1".to_owned(),
            uptime_seconds: 123456,
            arch: "x64".to_owned(),
            manufacturer: Some("Contoso".to_owned()),
            system_model: Some("Model X".to_owned()),
            motherboard_manufacturer: None,
            motherboard_product: None,
            installed_ram_bytes: Some(17_179_869_184),
        }
    }

    #[test]
    fn system_info_response_mirrors_shared_contract_json_with_nulls() {
        let (state, path) = test_state(Ok(sample_response()));
        let response = handle_system_info(&state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            r#"{"ok":true,"data":{"osName":"Windows 11 Pro","osVersion":"10.0.22631","osBuild":"22631","hostname":"DESKTOP-1","uptimeSeconds":123456,"arch":"x64","manufacturer":"Contoso","systemModel":"Model X","motherboardManufacturer":null,"motherboardProduct":null,"installedRamBytes":17179869184}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn system_info_error_is_safe_and_logs_full_detail() {
        let (state, path) = test_state(Err("WMI connection failed: access denied".to_owned()));
        let response = handle_system_info(&state);
        let json = serde_json::to_string(&response).unwrap();
        assert_eq!(
            json,
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"Internal error"}}}}"#,
                codes::INTERNAL
            )
        );
        assert!(!json.contains("WMI"));
        assert!(!json.contains("stack"));
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI connection failed: access denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
