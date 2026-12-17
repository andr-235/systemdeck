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
  const nullableString = (value) => value === null || typeof value === 'string';
  const nullableNumber = (value) => value === null || typeof value === 'number';
  const hasSystemInfoShape = (info) => !!info && typeof info === 'object' &&
    typeof info.osName === 'string' &&
    typeof info.osVersion === 'string' &&
    typeof info.osBuild === 'string' &&
    typeof info.hostname === 'string' &&
    typeof info.uptimeSeconds === 'number' &&
    typeof info.arch === 'string' &&
    nullableString(info.manufacturer) &&
    nullableString(info.systemModel) &&
    nullableString(info.motherboardManufacturer) &&
    nullableString(info.motherboardProduct) &&
    nullableNumber(info.installedRamBytes);
  const hasCpuInfoShape = (info) => !!info && typeof info === 'object' &&
    typeof info.model === 'string' &&
    typeof info.clockMhz === 'number' &&
    typeof info.logicalCores === 'number' &&
    nullableNumber(info.physicalCores);
  const isFiniteNumber = (value) => typeof value === 'number' && Number.isFinite(value);
  const isNullableNumber = (value) => value === null || isFiniteNumber(value);
  const isValidLiveSnapshot = (snapshot) => {
    if (!snapshot || typeof snapshot !== 'object') return false;
    if (!isFiniteNumber(snapshot.timestamp)) return false;
    const cpu = snapshot.cpu;
    if (!cpu || typeof cpu !== 'object') return false;
    if (!isNullableNumber(cpu.overall)) return false;
    if (!Array.isArray(cpu.perCore) || !cpu.perCore.every(isNullableNumber)) return false;
    const memory = snapshot.memory;
    if (!memory || typeof memory !== 'object') return false;
    if (!isNullableNumber(memory.total) ||
        !isNullableNumber(memory.used) ||
        !isNullableNumber(memory.available) ||
        !isNullableNumber(memory.percent)) return false;
    const swap = memory.swap;
    if (swap !== null) {
      if (!swap || typeof swap !== 'object') return false;
      if (!isFiniteNumber(swap.total) ||
          !isFiniteNumber(swap.used) ||
          !isFiniteNumber(swap.percent)) return false;
    }
    return Array.isArray(snapshot.disks) &&
      Array.isArray(snapshot.network) &&
      Array.isArray(snapshot.gpu) &&
      Array.isArray(snapshot.temperatures);
  };
  const checkLive = async (api) => {
    if (!api ||
        !api.live ||
        typeof api.live.subscribe !== 'function' ||
        typeof api.live.unsubscribe !== 'function' ||
        typeof api.onLiveSnapshot !== 'function') {
      return false;
    }
    let resolveSnapshot = null;
    const snapshotPromise = new Promise((resolve) => {
      resolveSnapshot = resolve;
    });
    let listenerUnsubscribe = null;
    let timeoutId = null;
    try {
      listenerUnsubscribe = api.onLiveSnapshot((snapshot) => {
        if (resolveSnapshot) {
          const resolve = resolveSnapshot;
          resolveSnapshot = null;
          resolve(snapshot);
        }
      });
      await new Promise((resolve) => setTimeout(resolve, 100));
      const result = await api.live.subscribe({ intervalMs: 500 });
      if (!result || result.ok !== true || !result.data || result.data.intervalMs !== 500) {
        return false;
      }
      const snapshot = await Promise.race([
        snapshotPromise,
        new Promise((resolve) => {
          timeoutId = setTimeout(() => resolve(null), 5000);
        }),
      ]);
      return isValidLiveSnapshot(snapshot);
    } catch (_) {
      return false;
    } finally {
      if (timeoutId !== null) clearTimeout(timeoutId);
      if (typeof listenerUnsubscribe === 'function') {
        try { listenerUnsubscribe(); } catch (_) {}
      }
      try {
        await api.live.unsubscribe();
      } catch (_) {}
    }
  };
  const startedAt = Date.now();
  const timer = setInterval(async () => {
    const api = window.api;
    if (!api) {
      if (Date.now() - startedAt > 15000) {
        clearInterval(timer);
        finish({
          hasApi: false,
          pingOk: false,
          storageOk: false,
          systemOk: false,
          cpuOk: false,
          liveOk: false
        });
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
    let systemOk = false;
    try {
      if (api.system && typeof api.system.getInfo === 'function') {
        const system = await api.system.getInfo();
        systemOk = !!(system && system.ok === true && hasSystemInfoShape(system.data));
      }
    } catch (_) {}
    let cpuOk = false;
    try {
      if (api.cpu && typeof api.cpu.getInfo === 'function') {
        const cpu = await api.cpu.getInfo();
        cpuOk = !!(cpu && cpu.ok === true && hasCpuInfoShape(cpu.data));
      }
    } catch (_) {}
    const liveOk = await checkLive(api);
    finish({
      hasApi: true,
      pingOk: pingOk,
      storageOk: storageOk,
      systemOk: systemOk,
      cpuOk: cpuOk,
      liveOk: liveOk
    });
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
        assert!(script.contains("system.getInfo"));
        assert!(script.contains("cpu.getInfo"));
        assert!(script.contains("systemOk"));
        assert!(script.contains("cpuOk"));
        assert!(script.contains("installedRamBytes"));
        assert!(script.contains("physicalCores"));
        assert!(script.contains("onLiveSnapshot"));
        assert!(script.contains("live.subscribe"));
        assert!(script.contains("live.unsubscribe"));
        assert!(script.contains("liveOk"));
        assert!(script.contains("perCore"));
        assert!(script.contains("temperatures"));
    }

    #[test]
    fn detects_smoke_mode_from_env_value() {
        assert!(smoke_enabled_from(Some("1")));
        assert!(!smoke_enabled_from(None));
        assert!(!smoke_enabled_from(Some("0")));
    }
}
