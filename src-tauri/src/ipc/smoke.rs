use std::path::PathBuf;
use std::time::Duration;

use tauri::State;

use crate::ipc::ping::SHARED_CONTRACT_VERSION;
use crate::ipc::result::{IpcResult, codes};
use crate::ipc::wrapper::{AppState, HandlerError, with_safe_handler};

const SMOKE_PROBE_TEMPLATE: &str = r#"
(() => {
  const finish = (result) => {
    try {
      const internals = window.__TAURI_INTERNALS__;
      const done = internals && typeof internals.invoke === 'function'
        ? internals.invoke('smoke_report', { result })
        : null;
      if (done && typeof done.catch === 'function') done.catch(() => {});
    } catch (_) {}
  };
  const hasStorageShape = (api) => {
    const storage = api && api.storage;
    return !!storage &&
      typeof storage.startScan === 'function' &&
      typeof storage.getScanResult === 'function' &&
      typeof storage.cancelScan === 'function' &&
      typeof storage.onScanProgress === 'function';
  };
  const startedAt = Date.now();
  const timer = setInterval(async () => {
    const api = window.api;
    if (!api) {
      if (Date.now() - startedAt > 15000) {
        clearInterval(timer);
        finish({ hasApi: false, pingOk: false, storageOk: false });
      }
      return;
    }
    clearInterval(timer);
    const storageOk = hasStorageShape(api);
    let pingOk = false;
    try {
      if (typeof api.ping === 'function') {
        const ping = await api.ping({ version: '__CONTRACT_VERSION__' });
        pingOk = !!(ping && ping.ok === true && ping.data && ping.data.matched === true);
      }
    } catch (_) {}
    finish({ hasApi: true, pingOk: pingOk, storageOk: storageOk });
  }, 50);
})();
"#;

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
        assert!(script.contains("'sd-026'"));
        assert!(script.contains("'smoke_report'"));
        assert!(script.contains("startScan"));
        assert!(script.contains("getScanResult"));
        assert!(script.contains("cancelScan"));
        assert!(script.contains("onScanProgress"));
        assert!(script.contains("matched === true"));
    }

    #[test]
    fn detects_smoke_mode_from_env_value() {
        assert!(smoke_enabled_from(Some("1")));
        assert!(!smoke_enabled_from(None));
        assert!(!smoke_enabled_from(Some("0")));
    }
}
