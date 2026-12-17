use std::path::PathBuf;
use std::time::Duration;

use tauri::State;

use crate::ipc::ping::SHARED_CONTRACT_VERSION;
use crate::ipc::result::{IpcResult, codes};
use crate::ipc::state::AppState;
use crate::ipc::wrapper::{HandlerError, with_safe_handler};

const SMOKE_PROBE_TEMPLATE: &str = include_str!("smoke_probe.js.inc");

pub fn smoke_probe_script() -> String {
    SMOKE_PROBE_TEMPLATE.replace("__CONTRACT_VERSION__", SHARED_CONTRACT_VERSION)
}

pub fn smoke_enabled_from(value: Option<&str>) -> bool {
    value == Some("1")
}

pub fn smoke_enabled() -> bool {
    smoke_enabled_from(std::env::var("SYSTEMDECK_SMOKE").ok().as_deref())
}

fn schedule_exit(app: tauri::AppHandle, exit_code: i32) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        app.exit(exit_code);
    });
}

#[tauri::command]
pub fn smoke_report(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    result: serde_json::Value,
) -> IpcResult<()> {
    let state = state.inner();
    with_safe_handler("smoke_report", state, || {
        if !smoke_enabled() {
            return Err(HandlerError::ipc(codes::INTERNAL, "Smoke mode is disabled"));
        }
        let path = match std::env::var("SYSTEMDECK_SMOKE_RESULT") {
            Ok(value) if !value.is_empty() => PathBuf::from(value),
            _ => {
                schedule_exit(app.clone(), 1);
                return Err(HandlerError::internal("SYSTEMDECK_SMOKE_RESULT is not set"));
            }
        };
        if !result.is_object() {
            schedule_exit(app.clone(), 1);
            return Err(HandlerError::validation("Invalid smoke result payload"));
        }
        let text = match serde_json::to_string_pretty(&result) {
            Ok(text) => text,
            Err(error) => {
                schedule_exit(app.clone(), 1);
                return Err(HandlerError::internal(format!(
                    "serialize smoke result: {error}"
                )));
            }
        };
        if let Err(error) = std::fs::write(&path, text) {
            schedule_exit(app.clone(), 1);
            return Err(HandlerError::internal(format!(
                "write smoke result: {error}"
            )));
        }
        schedule_exit(app.clone(), 0);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_script_contains_contract_version_and_expected_checks() {
        let script = smoke_probe_script();
        assert!(script.contains("'sd-027'"));
        assert!(script.contains("'smoke_report'"));
        assert!(script.contains("startScan"));
        assert!(script.contains("getScanResult"));
        assert!(script.contains("cancelScan"));
        assert!(script.contains("onScanProgress"));
        assert!(script.contains("isValidScanResult"));
        assert!(script.contains("hasDirectoryNodeShape"));
        assert!(script.contains("storageGetOk"));
        assert!(script.contains("storageValidationOk"));
        assert!(script.contains("storageCancelOk"));
        assert!(script.contains("SCAN_NOT_ACTIVE"));
        assert!(script.contains("matched === true"));
        assert!(script.contains("system.getInfo"));
        assert!(script.contains("cpu.getInfo"));
        assert!(script.contains("gpu.getInfo"));
        assert!(script.contains("systemOk"));
        assert!(script.contains("cpuOk"));
        assert!(script.contains("gpuOk"));
        assert!(script.contains("hasGpuInfoShape"));
        assert!(script.contains("installedRamBytes"));
        assert!(script.contains("physicalCores"));
        assert!(script.contains("onLiveSnapshot"));
        assert!(script.contains("live.subscribe"));
        assert!(script.contains("live.unsubscribe"));
        assert!(script.contains("liveOk"));
        assert!(script.contains("perCore"));
        assert!(script.contains("temperatures"));
        assert!(script.contains("hasDiskShape"));
        assert!(script.contains("hasNetworkShape"));
        assert!(script.contains("hasGpuUtilShape"));
        assert!(script.contains("hasTemperatureShape"));
        assert!(script.contains("hasProcessEntryShape"));
        assert!(script.contains("isValidProcessSnapshot"));
        assert!(script.contains("onProcessSnapshot"));
        assert!(script.contains("terminateProcess"));
        assert!(script.contains("VALIDATION_FAILED"));
        assert!(script.contains("processOk"));
        assert!(script.contains("terminateOk"));
        assert!(script.contains("cleaner.preview"));
        assert!(script.contains("cleaner.delete"));
        assert!(script.contains("cleaner.cancel"));
        assert!(script.contains("CLEAN_SESSION_NOT_FOUND"));
        assert!(script.contains("cleanerOk"));
    }

    #[test]
    fn detects_smoke_mode_from_env_value() {
        assert!(smoke_enabled_from(Some("1")));
        assert!(!smoke_enabled_from(None));
        assert!(!smoke_enabled_from(Some("0")));
    }
}
