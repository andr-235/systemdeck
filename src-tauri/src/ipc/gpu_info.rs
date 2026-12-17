use serde_json::Value;
use tauri::State;

use crate::ipc::request::assert_no_payload;
use crate::ipc::result::IpcResult;
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler, with_safe_handler_async};
use crate::monitoring::gpu_info::GpuInfoResponse;

const INVALID_GPU_INFO_MESSAGE: &str = "Invalid gpu_info payload";

pub fn handle_gpu_info_request(
    request: Option<Value>,
    state: &AppState,
) -> IpcResult<GpuInfoResponse> {
    with_safe_handler("gpu_info", state, || {
        assert_no_payload(request, INVALID_GPU_INFO_MESSAGE)?;
        state
            .gpu_info_monitor()
            .get_info()
            .map_err(HandlerError::internal)
    })
}

#[tauri::command]
pub async fn gpu_info(
    state: State<'_, AppState>,
    request: Option<Value>,
) -> Result<IpcResult<GpuInfoResponse>, String> {
    let monitor = state.gpu_info_monitor_arc();
    let state_ref = state.inner();
    Ok(
        with_safe_handler_async("gpu_info", state_ref, move || async move {
            assert_no_payload(request, INVALID_GPU_INFO_MESSAGE)?;
            let result = tauri::async_runtime::spawn_blocking(move || monitor.get_info())
                .await
                .map_err(|error| {
                    HandlerError::internal(format!("gpu_info task failed: {error}"))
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
    use crate::monitoring::gpu_info::{GpuInfoAdapter, GpuInfoMonitor, GpuInfoSource};
    use crate::monitoring::system_info::{SystemInfoMonitor, WindowsSystemInfoSource};
    use crate::monitoring::temperature::{TemperatureMonitor, WindowsTemperatureSource};
    use crate::monitoring::wmi_worker::WmiWorker;
    use crate::util::test_support;
    use serde_json::json;
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeGpuSource {
        calls: AtomicUsize,
        result: Result<Vec<GpuInfoAdapter>, String>,
    }

    impl GpuInfoSource for FakeGpuSource {
        fn fetch(&self) -> Result<Vec<GpuInfoAdapter>, String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.result.clone()
        }
    }

    fn test_state(
        result: Result<Vec<GpuInfoAdapter>, String>,
    ) -> (AppState, std::path::PathBuf, Arc<FakeGpuSource>) {
        let (logger, path) = test_support::temp_logger("gpu-info-ipc-test");
        let source = Arc::new(FakeGpuSource {
            calls: AtomicUsize::new(0),
            result,
        });
        let wmi_worker = Arc::new(WmiWorker::new());
        let system = Arc::new(SystemInfoMonitor::new(Arc::new(
            WindowsSystemInfoSource::new(Arc::clone(&wmi_worker), Arc::clone(&logger)),
        )));
        let cpu = Arc::new(CpuInfoMonitor::new(Arc::new(WindowsCpuInfoSource)));
        let gpu = Arc::new(GpuInfoMonitor::new(source.clone()));
        let temperature = Arc::new(TemperatureMonitor::new(Arc::new(
            WindowsTemperatureSource::new(wmi_worker, Arc::clone(&logger)),
        )));
        (
            AppState::with_all_monitors(logger, system, cpu, gpu, temperature),
            path,
            source,
        )
    }

    fn sample_adapter() -> GpuInfoAdapter {
        GpuInfoAdapter {
            name: "NVIDIA GeForce RTX 3060".to_owned(),
            vendor: Some("NVIDIA".to_owned()),
            dedicated_memory_bytes: Some(12_884_901_888),
            shared_memory_bytes: None,
            driver_version: Some("31.0.15.3699".to_owned()),
        }
    }

    #[test]
    fn gpu_info_response_mirrors_shared_contract_json_and_caches() {
        let (state, path, source) = test_state(Ok(vec![sample_adapter()]));
        let first = handle_gpu_info_request(None, &state);
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            r#"{"ok":true,"data":{"adapters":[{"name":"NVIDIA GeForce RTX 3060","vendor":"NVIDIA","dedicatedMemoryBytes":12884901888,"sharedMemoryBytes":null,"driverVersion":"31.0.15.3699"}]}}"#
        );
        let _ = handle_gpu_info_request(Some(Value::Null), &state);
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn gpu_info_error_is_safe_and_logs_full_detail() {
        let (state, path, _) = test_state(Err(
            "WMI Win32_VideoController failed: access denied".to_owned()
        ));
        let response = handle_gpu_info_request(None, &state);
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
        assert!(log.contains("WMI Win32_VideoController failed: access denied"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn gpu_info_rejects_non_null_payload_without_fetching() {
        let (state, path, source) = test_state(Ok(vec![sample_adapter()]));
        let response = handle_gpu_info_request(Some(json!({ "unexpected": true })), &state);
        assert_eq!(
            serde_json::to_string(&response).unwrap(),
            format!(
                r#"{{"ok":false,"error":{{"code":"{}","message":"{}"}}}}"#,
                codes::VALIDATION_FAILED,
                INVALID_GPU_INFO_MESSAGE
            )
        );
        assert_eq!(source.calls.load(Ordering::SeqCst), 0);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn gpu_info_is_rate_limited_after_20_requests() {
        let (state, path, _) = test_state(Ok(vec![sample_adapter()]));
        for _ in 0..20 {
            let response = handle_gpu_info_request(None, &state);
            assert!(matches!(response, IpcResult::Ok(_)));
        }
        let limited = handle_gpu_info_request(None, &state);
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
